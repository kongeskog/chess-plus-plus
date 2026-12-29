#!/usr/bin/env python3
"""24/7 Chess++ Pawn 0.94M standby pool supervisor + shared inference server.

Designed to run continuously on a Raspberry Pi (or any Linux host):
- Loads d3xvn/pawn (0.94M-parameter searchless transformer) ONCE into RAM (~45 MB)
  and serves move requests over a local Unix domain socket to all active matches.
- Keeps strictly ONE standby bot searching in Quick Match at any moment so bots
  NEVER match each other, while still anchoring the serverless iroh-gossip presence
  mesh (so players see 2 online / 1 searching immediately).
- When a human pairs with the standby bot, promotes that process to active_games
  and spawns a fresh standby bot for the next player (up to --max-games concurrent).
- Guards against offline/Wi-Fi drops with internet reachability checks & backoff,
  recycles idle standbys cleanly, enforces per-game idle & post-game rematch timeouts,
  and cleans up all child processes and temporary directories on SIGTERM/SIGINT.
"""

from __future__ import annotations

import argparse
import glob
import json
import os
import shutil
import signal
import socket
import subprocess
import sys
import threading
import time
from dataclasses import dataclass, field
from pathlib import Path

# Allow importing PawnNumpyModel from sibling pawn_engine.py
SCRIPT_DIR = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPT_DIR))
import chess  # noqa: E402
from pawn_engine import PawnNumpyModel  # noqa: E402


def choose_move(
    model: PawnNumpyModel, moves: list[str], temp: float
) -> tuple[str | None, float]:
    board = chess.Board()
    for uci in moves:
        try:
            board.push_uci(uci)
        except ValueError:
            return None, 0.5
    mv, wp = model.best_move(board, temperature=temp, avoid_repetition=True)
    return (mv.uci() if mv is not None else None), wp


def log(msg: str) -> None:
    ts = time.strftime("%Y-%m-%d %H:%M:%S")
    print(f"[{ts}] {msg}", flush=True)


def check_internet(timeout: float = 4.0) -> bool:
    for host, port in (("dns.iroh.link", 443), ("1.1.1.1", 443)):
        try:
            with socket.create_connection((host, port), timeout=timeout):
                return True
        except OSError:
            continue
    return False


class SharedPawnServer:
    """Serves `moves <lan1> <lan2> ...` queries over a Unix domain socket."""

    def __init__(self, sock_path: Path, model: PawnNumpyModel, temp: float):
        self.sock_path = sock_path
        self.model = model
        self.temp = temp
        self._infer_lock = threading.Lock()
        self._stop_event = threading.Event()
        self._server: socket.socket | None = None
        self._thread: threading.Thread | None = None

    def start(self) -> None:
        try:
            self.sock_path.unlink(missing_ok=True)
        except OSError:
            pass
        srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        srv.bind(str(self.sock_path))
        os.chmod(self.sock_path, 0o600)
        srv.listen(16)
        srv.settimeout(1.0)
        self._server = srv
        self._thread = threading.Thread(target=self._accept_loop, name="pawn-sock", daemon=True)
        self._thread.start()

    def _accept_loop(self) -> None:
        assert self._server is not None
        while not self._stop_event.is_set():
            try:
                conn, _ = self._server.accept()
            except socket.timeout:
                continue
            except OSError:
                break
            threading.Thread(
                target=self._handle_client,
                args=(conn,),
                name="pawn-req",
                daemon=True,
            ).start()

    def _handle_client(self, conn: socket.socket) -> None:
        with conn:
            conn.settimeout(15.0)
            try:
                data = b""
                while not data.endswith(b"\n") and len(data) < 65536:
                    chunk = conn.recv(4096)
                    if not chunk:
                        break
                    data += chunk
                line = data.decode("utf-8", errors="replace").strip()
                if not line:
                    return
                parts = line.split()
                if parts[0] != "moves":
                    conn.sendall(b"none 0.5000\n")
                    return
                moves = parts[1:]
                t0 = time.monotonic()
                with self._infer_lock:
                    mv, wp = choose_move(self.model, moves, temp=self.temp)
                dt_ms = int((time.monotonic() - t0) * 1000)
                if mv is None:
                    resp = f"none {wp:.4f}\n"
                else:
                    resp = f"{mv} {wp:.4f}\n"
                conn.sendall(resp.encode("utf-8"))
                if dt_ms > 2000:
                    log(f"[PAWN] Slow move ply={len(moves) + 1} -> {mv} ({dt_ms}ms)")
            except Exception as exc:
                log(f"[PAWN] Socket client error: {exc}")
                try:
                    conn.sendall(b"none 0.5000\n")
                except OSError:
                    pass

    def stop(self) -> None:
        self._stop_event.set()
        if self._server is not None:
            try:
                self._server.close()
            except OSError:
                pass
        try:
            self.sock_path.unlink(missing_ok=True)
        except OSError:
            pass


@dataclass
class PeerSlot:
    slot_id: int
    proc: subprocess.Popen[str]
    started_at: float = field(default_factory=time.monotonic)
    matched: bool = False
    opponent: str = ""
    side: str = ""


class PawnPoolSupervisor:
    def __init__(self, args: argparse.Namespace, sock_path: Path):
        self.args = args
        self.sock_path = sock_path
        self._lock = threading.Lock()
        self._wake = threading.Event()
        self._shutdown = threading.Event()
        self._next_id = 1
        self._standby: PeerSlot | None = None
        self._active: dict[int, PeerSlot] = {}
        self._fast_failures = 0

    def request_shutdown(self, signum: int, _frame: object) -> None:
        log(f"[POOL] Received signal {signum}, shutting down gracefully...")
        self._shutdown.set()
        self._wake.set()

    def _spawn_standby(self) -> PeerSlot:
        slot_id = self._next_id
        self._next_id += 1
        cmd = [
            str(self.args.peer_bin),
            "quickmatch",
            self.args.name,
            "--clock",
            self.args.clock,
            "--pawn-socket",
            str(self.sock_path),
            "--idle-timeout",
            str(self.args.idle_timeout),
            "--rematch-wait",
            str(self.args.rematch_wait),
            "--search-timeout",
            str(self.args.search_timeout),
        ]
        proc = subprocess.Popen(
            cmd,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            bufsize=1,
            start_new_session=True,
        )
        slot = PeerSlot(slot_id=slot_id, proc=proc)
        t = threading.Thread(
            target=self._watch_peer,
            args=(slot,),
            name=f"peer-{slot_id}",
            daemon=True,
        )
        t.start()
        log(
            f"[STANDBY #{slot_id}] Spawned pid={proc.pid} "
            f"(active_games={len(self._active)}/{self.args.max_games})"
        )
        return slot

    def _watch_peer(self, slot: PeerSlot) -> None:
        assert slot.proc.stdout is not None
        try:
            for raw_line in slot.proc.stdout:
                line = raw_line.strip()
                if not line:
                    continue
                if line.startswith("EVENT="):
                    try:
                        ev = json.loads(line[6:])
                    except json.JSONDecodeError:
                        continue
                    etype = ev.get("event")
                    if etype == "matched":
                        opp = ev.get("opponent_name", "Opponent")
                        side = ev.get("local_side", "?")
                        with self._lock:
                            slot.matched = True
                            slot.opponent = opp
                            slot.side = side
                            self._fast_failures = 0
                            if self._standby is slot:
                                self._standby = None
                            self._active[slot.slot_id] = slot
                            active_cnt = len(self._active)
                        log(
                            f"[MATCH #{slot.slot_id}] Paired vs '{opp}' as {side} "
                            f"(active_games={active_cnt}/{self.args.max_games})"
                        )
                        self._wake.set()
                    elif etype == "presence":
                        online = ev.get("online", 0)
                        searching = ev.get("searching", 0)
                        if online > 1:
                            log(
                                f"[PRESENCE #{slot.slot_id}] "
                                f"{online} online, {searching} searching"
                            )
                    elif etype == "error":
                        log(f"[ERR #{slot.slot_id}] {ev.get('message', '')}")
                    elif etype == "opponent_resigned":
                        log(f"[GAME #{slot.slot_id}] Opponent '{slot.opponent}' resigned")
                    elif etype == "disconnected":
                        log(f"[GAME #{slot.slot_id}] Disconnected ({ev.get('reason', '')})")
                elif line.startswith(("TIMEOUT=", "SENT_MOVE=", ">>> ")):
                    if line.startswith("TIMEOUT="):
                        log(f"[SLOT #{slot.slot_id}] {line}")
                    elif line.startswith(">>> Accepting rematch"):
                        log(f"[GAME #{slot.slot_id}] Rematch vs '{slot.opponent}'")
        except Exception as exc:
            log(f"[SLOT #{slot.slot_id}] Reader exception: {exc}")
        finally:
            rc = slot.proc.wait()
            lifetime = time.monotonic() - slot.started_at
            with self._lock:
                was_standby = self._standby is slot
                if was_standby:
                    self._standby = None
                self._active.pop(slot.slot_id, None)
                if was_standby and not slot.matched and lifetime < 10.0:
                    self._fast_failures += 1
                elif slot.matched or lifetime >= 30.0:
                    self._fast_failures = 0
                active_cnt = len(self._active)
            role = f"MATCH vs '{slot.opponent}'" if slot.matched else "STANDBY"
            log(
                f"[EXIT #{slot.slot_id}] {role} exited rc={rc} after {lifetime:.1f}s "
                f"(active_games={active_cnt}/{self.args.max_games})"
            )
            self._wake.set()

    def run(self) -> None:
        offline_backoff = 5.0
        while not self._shutdown.is_set():
            need_standby = False
            with self._lock:
                if self._standby is None and len(self._active) < self.args.max_games:
                    need_standby = True
                    fast_fails = self._fast_failures
                else:
                    fast_fails = 0

            if need_standby:
                if not check_internet():
                    log(f"[NET] Internet unreachable; retrying in {int(offline_backoff)}s...")
                    self._wake.wait(offline_backoff)
                    self._wake.clear()
                    offline_backoff = min(offline_backoff * 2.0, 30.0)
                    continue
                offline_backoff = 5.0

                if fast_fails > 0:
                    delay = min(5.0 * (2 ** (fast_fails - 1)), 30.0)
                    log(f"[POOL] Backing off {int(delay)}s after {fast_fails} fast standby exit(s)")
                    self._wake.wait(delay)
                    self._wake.clear()
                    if self._shutdown.is_set():
                        break

                with self._lock:
                    if self._standby is None and len(self._active) < self.args.max_games:
                        self._standby = self._spawn_standby()

            self._wake.wait(5.0)
            self._wake.clear()

        self._terminate_all()

    def _terminate_all(self) -> None:
        with self._lock:
            slots: list[PeerSlot] = list(self._active.values())
            if self._standby is not None:
                slots.append(self._standby)
                self._standby = None
            self._active.clear()

        for slot in slots:
            try:
                os.killpg(slot.proc.pid, signal.SIGTERM)
            except OSError:
                pass

        deadline = time.monotonic() + 3.5
        for slot in slots:
            rem = max(0.1, deadline - time.monotonic())
            try:
                slot.proc.wait(timeout=rem)
            except subprocess.TimeoutExpired:
                try:
                    os.killpg(slot.proc.pid, signal.SIGKILL)
                except OSError:
                    pass
                try:
                    slot.proc.wait(timeout=1.0)
                except subprocess.TimeoutExpired:
                    pass
        log("[POOL] All peer processes stopped.")


def cleanup_stale_temp_dirs() -> None:
    """Clean leftover /tmp/chesspp-peer-* dirs from prior power loss."""
    for path in glob.glob("/tmp/chesspp-peer-*"):
        try:
            pid = int(path.rsplit("-", 1)[-1])
            os.kill(pid, 0)
        except (ValueError, ProcessLookupError):
            shutil.rmtree(path, ignore_errors=True)
        except PermissionError:
            pass


def main() -> int:
    parser = argparse.ArgumentParser(description="Chess++ Pawn 0.94M 24/7 standby pool")
    parser.add_argument(
        "--peer-bin",
        type=Path,
        default=SCRIPT_DIR / "target/release/examples/peer",
        help="Path to compiled Chess++ peer binary",
    )
    parser.add_argument(
        "--weights",
        type=Path,
        default=SCRIPT_DIR / "pawn-repo/weights/pawn-1m",
        help="Weights prefix (without .safetensors/.json)",
    )
    parser.add_argument("--name", default="Pawn 0.94M", help="Bot display name")
    parser.add_argument("--clock", default="3+0", help="Clock spec (default 3+0)")
    parser.add_argument("--temp", type=float, default=0.25, help="Sampling temperature")
    parser.add_argument("--max-games", type=int, default=4, help="Max concurrent human matches")
    parser.add_argument(
        "--idle-timeout",
        type=int,
        default=240,
        help="Disconnect active game after N seconds without opponent activity",
    )
    parser.add_argument(
        "--rematch-wait",
        type=int,
        default=60,
        help="Disconnect finished game after N seconds without rematch",
    )
    parser.add_argument(
        "--search-timeout",
        type=int,
        default=1500,
        help="Recycle idle standby bot after N seconds (default 25 min)",
    )
    args = parser.parse_args()

    if not args.peer_bin.is_file():
        log(f"[FATAL] peer binary not found at {args.peer_bin}")
        return 1
    if not Path(f"{args.weights}.safetensors").is_file():
        log(f"[FATAL] weights not found at {args.weights}.safetensors")
        return 1

    cleanup_stale_temp_dirs()

    t0 = time.monotonic()
    log(f"[PAWN] Loading {args.weights}.safetensors (temp={args.temp})...")
    model = PawnNumpyModel(args.weights)
    # Warm-up inference to verify model + NumPy BLAS works before going online
    warm_mv, warm_wp = choose_move(model, [], temp=0.0)
    log(
        f"[PAWN] Model ready in {time.monotonic() - t0:.2f}s "
        f"(warmup opening move={warm_mv}, wp={warm_wp * 100:.1f}%)"
    )

    sock_path = Path(f"/tmp/chesspp-pawn-pool-{os.getpid()}.sock")
    server = SharedPawnServer(sock_path, model, args.temp)
    server.start()

    supervisor = PawnPoolSupervisor(args, sock_path)
    signal.signal(signal.SIGTERM, supervisor.request_shutdown)
    signal.signal(signal.SIGINT, supervisor.request_shutdown)

    try:
        supervisor.run()
    finally:
        server.stop()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
