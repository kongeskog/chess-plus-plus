use anyhow::{anyhow, Context, Result};
use iroh::{EndpointId, SecretKey};
use rand::Rng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const ALPN: &[u8] = b"chesspp/p2p/1";
pub const PROTOCOL_VERSION: u32 = 1;
pub const MAX_FRAME_BYTES: usize = 64 * 1024;
pub const QUICKMATCH_SLOTS: u32 = 4;
pub const QUICKMATCH_WINDOW_SECS: u64 = 600;

/// Unambiguous 32-character alphabet (no 0/O, 1/I/L) for easy reading & typing on E-Ink.
const CODE_ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ0";
// Wait: exclude '0' as well — use 30 unambiguous chars (2-9 + A-Z minus I, L, O)
const ROOM_ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";

pub fn generate_room_code() -> String {
    let mut rng = rand::thread_rng();
    let mut out = String::with_capacity(6);
    for _ in 0..6 {
        let idx = rng.gen_range(0..ROOM_ALPHABET.len());
        out.push(ROOM_ALPHABET[idx] as char);
    }
    out
}

pub fn normalize_room_code(input: &str) -> String {
    input
        .trim()
        .to_ascii_uppercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| match c {
            'O' | '0' => '0',
            'I' | 'L' | '1' => '1',
            other => other,
        })
        .collect()
}

pub fn is_valid_room_code(input: &str) -> bool {
    let clean = normalize_room_code(input);
    clean.len() == 6 && clean.bytes().all(|b| ROOM_ALPHABET.contains(&b))
}

pub fn format_room_code(code: &str) -> String {
    let clean = normalize_room_code(code);
    if clean.len() == 6 {
        format!("{}-{}", &clean[..3], &clean[3..])
    } else {
        clean
    }
}

/// Derives a deterministic Ed25519 SecretKey for a private room code.
pub fn derive_room_secret_key(code: &str) -> Result<SecretKey> {
    let clean = normalize_room_code(code);
    if !is_valid_room_code(&clean) {
        return Err(anyhow!("invalid room code"));
    }
    let mut hasher = Sha256::new();
    hasher.update(b"chesspp-room-v1:");
    hasher.update(clean.as_bytes());
    let digest: [u8; 32] = hasher.finalize().into();
    Ok(SecretKey::from_bytes(&digest))
}

pub fn derive_room_endpoint_id(code: &str) -> Result<EndpointId> {
    Ok(derive_room_secret_key(code)?.public())
}

/// Parses either a 6-character room code or a full 64-char hex Iroh EndpointId.
pub fn resolve_target_endpoint_id(target: &str) -> Result<EndpointId> {
    let trimmed = target.trim().trim_start_matches("iroh://");
    if let Ok(id) = trimmed.parse::<EndpointId>() {
        return Ok(id);
    }
    if is_valid_room_code(trimmed) {
        return derive_room_endpoint_id(trimmed);
    }
    Err(anyhow!("enter a 6-character room code or valid Iroh peer ID"))
}

pub fn current_quickmatch_bucket(unix_secs: u64) -> u64 {
    unix_secs / QUICKMATCH_WINDOW_SECS
}

pub fn derive_quickmatch_secret_key(bucket: u64, slot: u32) -> SecretKey {
    let mut hasher = Sha256::new();
    hasher.update(b"chesspp-quickmatch-v1:");
    hasher.update(bucket.to_be_bytes());
    hasher.update(slot.to_be_bytes());
    let digest: [u8; 32] = hasher.finalize().into();
    SecretKey::from_bytes(&digest)
}

pub fn derive_quickmatch_endpoint_id(bucket: u64, slot: u32) -> EndpointId {
    derive_quickmatch_secret_key(bucket, slot).public()
}

pub fn sanitize_name(name: &str) -> String {
    let trimmed: String = name.trim().chars().take(20).collect();
    if trimmed.is_empty() {
        "Player".to_string()
    } else {
        trimmed
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WireMessage {
    MatchRequest {
        protocol: u32,
        peer_id: String,
        name: String,
        clock_on: bool,
        clock_minutes: u32,
        clock_increment_sec: u32,
    },
    Hello {
        protocol: u32,
        game_id: String,
        peer_id: String,
        name: String,
        /// `"white"` or `"black"` — the host's side.
        host_side: String,
        clock_on: bool,
        clock_minutes: u32,
        clock_increment_sec: u32,
    },
    HelloAck {
        protocol: u32,
        game_id: String,
        peer_id: String,
        name: String,
    },
    SlotBusy,
    Move {
        seq: u32,
        lan: String,
        white_ms: Option<u64>,
        black_ms: Option<u64>,
    },
    MoveAck {
        seq: u32,
    },
    DrawOffer,
    DrawAccept,
    DrawDecline,
    Resign,
    RematchOffer,
    RematchAccept {
        game_id: String,
        /// `"white"` or `"black"` — the accepter's side for the new game.
        accepter_side: String,
    },
    SyncState {
        game_id: String,
        moves: Vec<String>,
        white_ms: Option<u64>,
        black_ms: Option<u64>,
    },
    Ping {
        ts: u64,
    },
    Pong {
        ts: u64,
    },
    Leave,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum NativeEvent {
    Status {
        state: String,
        message: String,
    },
    RoomReady {
        code: String,
        endpoint_id: String,
    },
    Matched {
        game_id: String,
        local_side: String,
        opponent_id: String,
        opponent_name: String,
        is_host: bool,
        clock_on: bool,
        clock_minutes: u32,
        clock_increment_sec: u32,
    },
    MoveReceived {
        seq: u32,
        lan: String,
        white_ms: Option<u64>,
        black_ms: Option<u64>,
    },
    MoveAck {
        seq: u32,
    },
    DrawOffered,
    DrawAccepted,
    DrawDeclined,
    OpponentResigned,
    RematchOffered,
    RematchAccepted {
        game_id: String,
        local_side: String,
    },
    SyncState {
        game_id: String,
        moves: Vec<String>,
        white_ms: Option<u64>,
        black_ms: Option<u64>,
    },
    Disconnected {
        reason: String,
    },
    Presence {
        online: u32,
        searching: u32,
    },
    Error {
        message: String,
    },
}

pub async fn write_frame<W: AsyncWrite + Unpin>(w: &mut W, msg: &WireMessage) -> Result<()> {
    let body = serde_json::to_vec(msg)?;
    if body.len() > MAX_FRAME_BYTES {
        return Err(anyhow!("frame too large: {} bytes", body.len()));
    }
    let len = (body.len() as u32).to_be_bytes();
    w.write_all(&len).await.context("write frame length")?;
    w.write_all(&body).await.context("write frame body")?;
    w.flush().await.context("flush frame")?;
    Ok(())
}

pub async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> Result<WireMessage> {
    let mut len_buf = [0u8; 4];
    r.read_exact(&mut len_buf)
        .await
        .context("read frame length")?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(anyhow!("invalid frame length: {len}"));
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).await.context("read frame body")?;
    let msg: WireMessage = serde_json::from_slice(&buf).context("parse frame json")?;
    Ok(msg)
}

#[allow(dead_code)]
fn _unused_alphabet_guard() -> usize {
    CODE_ALPHABET.len()
}
