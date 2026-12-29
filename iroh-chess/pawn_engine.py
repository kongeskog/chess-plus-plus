#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.12"
# dependencies = [
#   "numpy>=2.0",
#   "python-chess>=1.999",
# ]
# ///
"""Pure-NumPy CPU inference runner for d3xvn/pawn (0.94M-parameter chess transformer).

Loads weights/pawn-1m.safetensors + weights/pawn-1m.json directly without requiring
Apple Silicon MLX. Reads line commands on stdin:
  moves <lan1> <lan2> ...   -> responds: <best_uci> <win_prob_float>  (or "none 0.50")
  quit                      -> exits cleanly
"""

from __future__ import annotations

import json
import math
import struct
import sys
from pathlib import Path

import chess
import numpy as np

PIECES = "PNBRQK"
OWN = {c: i + 1 for i, c in enumerate(PIECES)}
OPP = {c: i + 7 for i, c in enumerate(PIECES)}


def load_safetensors(path: Path) -> dict[str, np.ndarray]:
    with path.open("rb") as f:
        header_len = struct.unpack("<Q", f.read(8))[0]
        header = json.loads(f.read(header_len))
        data_offset = 8 + header_len
        raw = f.read()

    tensors: dict[str, np.ndarray] = {}
    for name, info in header.items():
        if name == "__metadata__":
            continue
        dtype = info["dtype"]
        shape = tuple(info["shape"])
        start, end = info["data_offsets"]
        buf = memoryview(raw)[start:end]
        if dtype == "F32":
            arr = np.frombuffer(buf, dtype=np.float32).reshape(shape).copy()
        elif dtype == "BF16":
            u16 = np.frombuffer(buf, dtype=np.uint16)
            arr = (u16.astype(np.uint32) << 16).view(np.float32).reshape(shape)
        elif dtype == "F16":
            arr = np.frombuffer(buf, dtype=np.float16).astype(np.float32).reshape(shape)
        else:
            raise ValueError(f"Unsupported safetensors dtype {dtype} for {name}")
        tensors[name] = arr
    return tensors


def encode_fen(fen: str) -> tuple[np.ndarray, int, int, bool]:
    parts = fen.split()
    placement, stm, castling, ep = parts[0], parts[1], parts[2], parts[3]
    flip = stm == "b"
    board = np.zeros(64, dtype=np.int32)
    rank = 7
    file = 0
    for ch in placement:
        if ch == "/":
            rank -= 1
            file = 0
        elif ch.isdigit():
            file += int(ch)
        else:
            white = ch.isupper()
            mine = white != flip
            sq = rank * 8 + file
            if flip:
                sq ^= 56
            board[sq] = OWN[ch.upper()] if mine else OPP[ch.upper()]
            file += 1
    c = 0
    if castling != "-":
        own_k, own_q, opp_k, opp_q = ("k", "q", "K", "Q") if flip else ("K", "Q", "k", "q")
        c = (
            (own_k in castling)
            | ((own_q in castling) << 1)
            | ((opp_k in castling) << 2)
            | ((opp_q in castling) << 3)
        )
    e = 0 if ep == "-" else ord(ep[0]) - ord("a") + 1
    return board, c, e, flip


def uci_to_idx(uci: str, flip: bool) -> int:
    f = (ord(uci[0]) - 97) + 8 * (ord(uci[1]) - 49)
    t = (ord(uci[2]) - 97) + 8 * (ord(uci[3]) - 49)
    if flip:
        f ^= 56
        t ^= 56
    return f * 64 + t


def rms_norm(x: np.ndarray, w: np.ndarray, eps: float = 1e-5) -> np.ndarray:
    inv = 1.0 / np.sqrt(np.mean(x * x, axis=-1, keepdims=True) + eps)
    return x * inv * w


def layer_norm(x: np.ndarray, w: np.ndarray, b: np.ndarray, eps: float = 1e-5) -> np.ndarray:
    mean = np.mean(x, axis=-1, keepdims=True)
    var = np.var(x, axis=-1, keepdims=True)
    return (x - mean) / np.sqrt(var + eps) * w + b


_INV_SQRT2 = 1.0 / math.sqrt(2.0)
_ERF_VEC = np.vectorize(math.erf, otypes=[np.float32])


def gelu(x: np.ndarray) -> np.ndarray:
    return 0.5 * x * (1.0 + _ERF_VEC(x * _INV_SQRT2))


def silu(x: np.ndarray) -> np.ndarray:
    return x / (1.0 + np.exp(np.clip(-x, -80.0, 80.0)))


def softmax(x: np.ndarray, axis: int = -1) -> np.ndarray:
    m = np.max(x, axis=axis, keepdims=True)
    e = np.exp(x - m)
    return e / np.sum(e, axis=axis, keepdims=True)


class PawnNumpyModel:
    def __init__(self, checkpoint_prefix: Path):
        with Path(f"{checkpoint_prefix}.json").open("r") as f:
            self.cfg = json.load(f)
        self.w = load_safetensors(Path(f"{checkpoint_prefix}.safetensors"))
        self.dim = int(self.cfg["dim"])
        self.layers = int(self.cfg["layers"])
        self.heads = int(self.cfg["heads"])
        self.head_dim = self.dim // self.heads
        self.gab = bool(self.cfg.get("gab", True))
        self.gab_pool = int(self.cfg.get("gab_pool", 4))
        self.gab_templates = int(self.cfg.get("gab_templates", 16))
        self.policy_dim = int(self.cfg.get("policy_dim", 32))

    def _linear(self, x: np.ndarray, key: str) -> np.ndarray:
        y = x @ self.w[f"{key}.weight"].T
        b = self.w.get(f"{key}.bias")
        if b is not None:
            y = y + b
        return y

    def forward(self, pieces: np.ndarray, castle: int, ep: int) -> tuple[np.ndarray, float]:
        # pieces: (64,) int -> x: (64, dim)
        x = (
            self.w["piece.weight"][pieces]
            + self.w["square"]
            + self.w["castle.weight"][castle]
            + self.w["ep.weight"][ep]
        ).astype(np.float32)

        scale = self.head_dim ** -0.5
        for i in range(self.layers):
            p = f"blocks.{i}"
            y = rms_norm(x, self.w[f"{p}.n1.weight"])
            qkv = self._linear(y, f"{p}.qkv").reshape(64, 3, self.heads, self.head_dim)
            q = rms_norm(qkv[:, 0].transpose(1, 0, 2), self.w[f"{p}.qn.weight"])  # (H, 64, Dh)
            k = rms_norm(qkv[:, 1].transpose(1, 0, 2), self.w[f"{p}.kn.weight"])  # (H, 64, Dh)
            v = qkv[:, 2].transpose(1, 0, 2)  # (H, 64, Dh)

            scores = (q @ k.transpose(0, 2, 1)) * scale  # (H, 64, 64)
            if self.gab:
                z = y.reshape(64, self.gab_pool, -1).mean(axis=-1).reshape(-1)
                z = layer_norm(
                    gelu(self._linear(z, f"{p}.gab.compress")),
                    self.w[f"{p}.gab.norm1.weight"],
                    self.w[f"{p}.gab.norm1.bias"],
                )
                z = gelu(self._linear(z, f"{p}.gab.mix")).reshape(self.heads, self.gab_templates)
                z = layer_norm(
                    z,
                    self.w[f"{p}.gab.norm2.weight"],
                    self.w[f"{p}.gab.norm2.bias"],
                )
                bias = self._linear(z, "templates").reshape(self.heads, 64, 64)
                scores = scores + bias

            attn = softmax(scores, axis=-1) @ v  # (H, 64, Dh)
            x = x + self._linear(attn.transpose(1, 0, 2).reshape(64, self.dim), f"{p}.proj")

            up = self._linear(rms_norm(x, self.w[f"{p}.n2.weight"]), f"{p}.up")
            g, u = np.split(up, 2, axis=-1)
            x = x + self._linear(silu(g) * u, f"{p}.down")

        x = rms_norm(x, self.w["norm.weight"])
        pq = self._linear(x, "pq")  # (64, policy_dim)
        pk = self._linear(x, "pk")  # (64, policy_dim)
        policy_logits = (pq @ pk.T * (self.policy_dim ** -0.5)).reshape(-1)  # (4096,)

        v = gelu(self._linear(x, "v1")).reshape(-1)
        v = gelu(self._linear(v, "v2"))
        val_logit = float(self._linear(v, "v3")[0])
        win_prob = 1.0 / (1.0 + math.exp(-val_logit))
        return policy_logits, win_prob

    def best_move(
        self,
        board: chess.Board,
        temperature: float = 0.0,
        avoid_repetition: bool = True,
    ) -> tuple[chess.Move | None, float]:
        if board.is_game_over(claim_draw=True):
            return None, 0.5
        pieces, castle, ep, flip = encode_fen(board.fen())
        logits, win_prob = self.forward(pieces, castle, ep)

        legal = []
        for mv in board.legal_moves:
            if mv.promotion and mv.promotion != chess.QUEEN:
                continue
            legal.append((uci_to_idx(mv.uci(), flip), mv))
        if not legal:
            return None, win_prob

        if avoid_repetition and win_prob > 0.6:
            fresh = []
            for idx, mv in legal:
                board.push(mv)
                if not board.is_repetition(2):
                    fresh.append((idx, mv))
                board.pop()
            if fresh:
                legal = fresh

        scores = np.array([logits[idx] for idx, _ in legal], dtype=np.float64)
        if temperature > 0.0:
            probs = np.exp((scores - scores.max()) / temperature)
            probs /= probs.sum()
            chosen = int(np.random.choice(len(legal), p=probs))
        else:
            chosen = int(np.argmax(scores))
        return legal[chosen][1], win_prob


def main() -> None:
    default_prefix = Path(__file__).resolve().parent / "pawn-repo" / "weights" / "pawn-1m"
    prefix = Path(sys.argv[1]) if len(sys.argv) > 1 else default_prefix
    temp = float(sys.argv[2]) if len(sys.argv) > 2 else 0.0

    model = PawnNumpyModel(prefix)
    print("READY", flush=True)

    for raw_line in sys.stdin:
        line = raw_line.strip()
        if not line:
            continue
        if line == "quit":
            break
        if line.startswith("moves"):
            parts = line.split()[1:]
            board = chess.Board()
            valid = True
            for uci in parts:
                try:
                    board.push_uci(uci)
                except ValueError:
                    valid = False
                    break
            if not valid:
                print("none 0.500", flush=True)
                continue
            mv, wp = model.best_move(board, temperature=temp, avoid_repetition=True)
            if mv is None:
                print(f"none {wp:.3f}", flush=True)
            else:
                print(f"{mv.uci()} {wp:.3f}", flush=True)


if __name__ == "__main__":
    main()
