//! Pure-Rust 24/7 Chess++ Pawn 0.94M standby pool daemon.
//!
//! Zero Python, zero NumPy, zero child processes, zero IPC sockets:
//! - Loads `pawn-core` (`TractRunner`) once into RAM and shares it across all
//!   concurrent games via `tokio::task::spawn_blocking`.
//! - Keeps strictly ONE standby Quick Match slot searching at any moment (zero
//!   bot-vs-bot matches) while anchoring the serverless `iroh-gossip` presence mesh.
//! - On match, immediately spawns the next standby slot (up to `--max-games`).
//! - Handles internet outages with exponential backoff, 30-min presence rollover,
//!   idle/abandoned game timeouts, post-game rematch grace periods, and clean
//!   `SIGTERM`/`SIGINT` offline broadcasts + temp-dir cleanup.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use chesspp_iroh::presence::{PeerPresenceUpdate, start_presence_observer};
use chesspp_iroh::protocol::{NativeEvent, WireMessage};
use chesspp_iroh::session::{ChessP2pManager, PeerFilter};
use pawn_core::{
    Engine, ExportOptions, GameState, PawnWeights, TractRunner, export_onnx, move_to_uci,
    set_intra_threads,
};
use shakmaty::Position;
use tokio::net::TcpStream;
use tokio::sync::{Notify, mpsc, watch};

const YIELD_TTL: Duration = Duration::from_secs(45);

#[derive(Clone, Copy, PartialEq, Eq)]
enum YieldMode {
    /// Pause standby whenever a yield peer is online (`lobby`, `searching`, or `playing`).
    Any,
    /// Pause standby only while a yield peer is actively `searching`.
    Searching,
}

#[derive(Clone)]
struct Config {
    weights: PathBuf,
    name: String,
    clock_on: bool,
    clock_minutes: u32,
    clock_increment_sec: u32,
    temp: f32,
    max_games: usize,
    idle_timeout_secs: u64,
    rematch_wait_secs: u64,
    search_timeout_secs: u64,
    threads: usize,
    yield_peers: HashSet<String>,
    yield_mode: YieldMode,
    yield_resume_delay_secs: u64,
    print_peers: bool,
}

impl Config {
    fn parse_args() -> Result<Self> {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let mut yield_peers: HashSet<String> = std::env::var("CHESSPP_YIELD_PEERS")
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        let mut cfg = Self {
            weights: PathBuf::from("weights/pawn-1m"),
            name: String::from("Pawn 0.94M"),
            clock_on: true,
            clock_minutes: 3,
            clock_increment_sec: 0,
            temp: 0.25,
            max_games: 10,
            idle_timeout_secs: 240,
            rematch_wait_secs: 60,
            search_timeout_secs: 1500,
            threads: 2,
            yield_peers: HashSet::new(),
            yield_mode: YieldMode::Any,
            yield_resume_delay_secs: 3,
            print_peers: false,
        };

        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--weights" => {
                    i += 1;
                    if let Some(v) = args.get(i) {
                        cfg.weights = PathBuf::from(v);
                    }
                }
                "--name" => {
                    i += 1;
                    if let Some(v) = args.get(i) {
                        cfg.name = v.clone();
                    }
                }
                "--clock" => {
                    i += 1;
                    if let Some(spec) = args.get(i) {
                        if spec.eq_ignore_ascii_case("off") || spec == "0" {
                            cfg.clock_on = false;
                        } else if let Some((m, inc)) = spec.split_once('+') {
                            cfg.clock_on = true;
                            cfg.clock_minutes = m.parse().unwrap_or(3);
                            cfg.clock_increment_sec = inc.parse().unwrap_or(0);
                        } else if let Ok(m) = spec.parse::<u32>() {
                            cfg.clock_on = m > 0;
                            cfg.clock_minutes = m.max(1);
                            cfg.clock_increment_sec = 0;
                        }
                    }
                }
                "--temp" => {
                    i += 1;
                    if let Some(v) = args.get(i) {
                        cfg.temp = v.parse().unwrap_or(0.25);
                    }
                }
                "--max-games" => {
                    i += 1;
                    if let Some(v) = args.get(i) {
                        cfg.max_games = v.parse().unwrap_or(10).max(1);
                    }
                }
                "--idle-timeout" => {
                    i += 1;
                    if let Some(v) = args.get(i) {
                        cfg.idle_timeout_secs = v.parse().unwrap_or(240);
                    }
                }
                "--rematch-wait" => {
                    i += 1;
                    if let Some(v) = args.get(i) {
                        cfg.rematch_wait_secs = v.parse().unwrap_or(60);
                    }
                }
                "--search-timeout" => {
                    i += 1;
                    if let Some(v) = args.get(i) {
                        cfg.search_timeout_secs = v.parse().unwrap_or(1500);
                    }
                }
                "--threads" => {
                    i += 1;
                    if let Some(v) = args.get(i) {
                        cfg.threads = v.parse().unwrap_or(2).max(1);
                    }
                }
                "--yield-peer" => {
                    i += 1;
                    if let Some(v) = args.get(i) {
                        for item in v.split(',') {
                            let clean = item.trim().to_ascii_lowercase();
                            if !clean.is_empty() {
                                yield_peers.insert(clean);
                            }
                        }
                    }
                }
                "--yield-mode" => {
                    i += 1;
                    if let Some(v) = args.get(i) {
                        cfg.yield_mode = match v.trim().to_ascii_lowercase().as_str() {
                            "any" | "online" => YieldMode::Any,
                            "searching" | "search" => YieldMode::Searching,
                            other => anyhow::bail!(
                                "invalid --yield-mode '{other}' (expected 'any' or 'searching')"
                            ),
                        };
                    }
                }
                "--yield-resume-delay" => {
                    i += 1;
                    if let Some(v) = args.get(i) {
                        cfg.yield_resume_delay_secs = v.parse().unwrap_or(3);
                    }
                }
                "--print-peers" => {
                    cfg.print_peers = true;
                }
                "-h" | "--help" => {
                    println!(
                        "chesspp-pawn-bot — pure-Rust 24/7 Chess++ Pawn 0.94M standby pool\n\
                         Options:\n\
                           --weights <prefix>        Weights prefix without .json/.safetensors (default: weights/pawn-1m)\n\
                           --name <name>             Bot display name (default: Pawn 0.94M)\n\
                           --clock <3+0|off>         Clock preset (default: 3+0)\n\
                           --temp <float>            Move sampling temperature (default: 0.25)\n\
                           --max-games <N>           Max concurrent human matches (default: 10)\n\
                           --idle-timeout <sec>      Disconnect abandoned game after N sec (default: 240)\n\
                           --rematch-wait <sec>      Wait N sec for rematch after game end (default: 60)\n\
                           --search-timeout <sec>    Recycle idle standby after N sec (default: 1500)\n\
                           --threads <N>             tract MatMul threads (default: 2)\n\
                           --yield-peer <peer_id>    Pause bot standby while this peer is online (repeatable; or CHESSPP_YIELD_PEERS)\n\
                           --yield-mode <any|searching>  When to pause for yield peers (default: any)\n\
                           --yield-resume-delay <sec>    Wait N sec after yield peer goes offline before resuming (default: 3)\n\
                           --print-peers             Silently watch gossip presence and log peer IDs + statuses"
                    );
                    std::process::exit(0);
                }
                other => anyhow::bail!("unknown argument: {other}"),
            }
            i += 1;
        }
        cfg.yield_peers = yield_peers;
        Ok(cfg)
    }
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct SharedState {
    cfg: Config,
    engine: Mutex<Engine<TractRunner>>,
    peer_filter: PeerFilter,
    active_games: AtomicUsize,
    standby_running: AtomicBool,
    fast_failures: AtomicUsize,
    wake: Notify,
}

fn short_peer_id(id: &str) -> String {
    if id.len() > 16 {
        format!("{}…{}", &id[..10], &id[id.len() - 6..])
    } else {
        id.to_string()
    }
}

fn yield_status_active(mode: YieldMode, status: &str) -> bool {
    match mode {
        YieldMode::Any => status != "offline",
        YieldMode::Searching => status == "searching",
    }
}

fn log_line(msg: &str) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    println!("[{secs}] {msg}");
}

async fn check_internet() -> bool {
    for addr in ["dns.iroh.link:443", "1.1.1.1:443"] {
        if tokio::time::timeout(Duration::from_secs(4), TcpStream::connect(addr))
            .await
            .is_ok_and(|res| res.is_ok())
        {
            return true;
        }
    }
    false
}

fn cleanup_stale_temp_dirs() {
    let tmp = std::env::temp_dir();
    let Ok(entries) = fs::read_dir(tmp) else {
        return;
    };
    let my_pid = std::process::id();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if let Some(rest) = name_str.strip_prefix("chesspp-peer-") {
            let pid_str = rest.split('-').next().unwrap_or("");
            if let Ok(pid) = pid_str.parse::<u32>() {
                if pid != my_pid && !Path::new(&format!("/proc/{pid}")).exists() {
                    let _ = fs::remove_dir_all(entry.path());
                }
            }
        }
    }
}

fn load_engine(weights_prefix: &Path, threads: usize) -> Result<Engine<TractRunner>> {
    set_intra_threads(threads);
    let json_path = format!("{}.json", weights_prefix.display());
    let st_path = format!("{}.safetensors", weights_prefix.display());
    let cfg_json =
        fs::read_to_string(&json_path).with_context(|| format!("failed to read {json_path}"))?;
    let st_bytes = fs::read(&st_path).with_context(|| format!("failed to read {st_path}"))?;
    let weights = PawnWeights::from_bytes(&cfg_json, &st_bytes)
        .map_err(|e| anyhow::anyhow!("failed to parse Pawn weights: {e}"))?;

    let opts = ExportOptions::default();
    let onnx_bytes = export_onnx(&weights, opts);
    let runner = TractRunner::from_onnx_bytes(&onnx_bytes, opts.batch_size, opts.value_sigmoid)
        .map_err(|e| anyhow::anyhow!("failed to initialize tract-onnx runner: {e}"))?;
    Ok(Engine::new(runner, 1))
}

async fn wait_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

async fn compute_pawn_move(
    state: Arc<SharedState>,
    game: GameState,
    temp: f32,
) -> Result<Option<(String, f32, u128)>> {
    tokio::task::spawn_blocking(move || -> Result<Option<(String, f32, u128)>> {
        if game.pos.is_game_over() || game.is_repetition(3) || game.pos.halfmoves() >= 100 {
            return Ok(None);
        }
        let t0 = Instant::now();
        let mut eng = state.engine.lock().unwrap();
        let res = eng
            .best_move(&game, temp, true)
            .map_err(|e| anyhow::anyhow!("pawn inference failed: {e}"))?;
        let ms = t0.elapsed().as_millis();
        Ok(res.map(|(mv, wp)| (move_to_uci(&mv), wp, ms)))
    })
    .await?
}

async fn run_peer_slot(
    slot_id: usize,
    state: Arc<SharedState>,
    mut shutdown_rx: watch::Receiver<bool>,
    mut standby_pause_rx: watch::Receiver<bool>,
) {
    let started_at = Instant::now();
    let dir = std::env::temp_dir().join(format!("chesspp-peer-{}-{slot_id}", std::process::id()));
    let _dir_guard = TempDirGuard(dir.clone());

    let mgr = ChessP2pManager::new();
    mgr.set_peer_filter(state.peer_filter.clone());
    let slot_peer_id = match mgr.init(dir.to_str().unwrap_or("/tmp")) {
        Ok(id) => id,
        Err(e) => {
            log_line(&format!("[ERR #{slot_id}] init failed: {e:#}"));
            state.fast_failures.fetch_add(1, Ordering::SeqCst);
            state.standby_running.store(false, Ordering::SeqCst);
            state.wake.notify_one();
            return;
        }
    };
    state.peer_filter.add_ignored(slot_peer_id.clone());

    if *shutdown_rx.borrow() || *standby_pause_rx.borrow() {
        state.peer_filter.remove_ignored(&slot_peer_id);
        state.standby_running.store(false, Ordering::SeqCst);
        state.wake.notify_one();
        return;
    }

    let handle = tokio::runtime::Handle::current();
    let _ = mgr.start_presence(&handle, "searching");
    if let Err(e) = mgr.start_quick_match(
        &handle,
        state.cfg.name.clone(),
        state.cfg.clock_on,
        state.cfg.clock_minutes,
        state.cfg.clock_increment_sec,
    ) {
        log_line(&format!("[ERR #{slot_id}] start_quick_match failed: {e:#}"));
        mgr.stop_presence();
        state.peer_filter.remove_ignored(&slot_peer_id);
        state.fast_failures.fetch_add(1, Ordering::SeqCst);
        state.standby_running.store(false, Ordering::SeqCst);
        state.wake.notify_one();
        return;
    }

    let active_now = state.active_games.load(Ordering::SeqCst);
    log_line(&format!(
        "[STANDBY #{slot_id}] Ready (active_games={active_now}/{})",
        state.cfg.max_games
    ));

    let mut is_matched = false;
    let mut opponent_name = String::new();
    let mut game = GameState::new();
    let mut local_is_white = false;
    let mut last_win_prob: f32 = 0.5;
    let mut match_clock_on = state.cfg.clock_on;
    let mut match_inc_ms: u64 = (state.cfg.clock_increment_sec as u64) * 1000;
    let mut match_initial_ms: u64 = (state.cfg.clock_minutes as u64) * 60_000;
    let mut white_ms_rem: u64 = match_initial_ms;
    let mut black_ms_rem: u64 = match_initial_ms;
    #[allow(unused_assignments)]
    let mut turn_started = Instant::now();
    let mut last_activity = Instant::now();
    let mut game_ended_at: Option<Instant> = None;

    let idle_limit = Duration::from_secs(state.cfg.idle_timeout_secs);
    let rematch_limit = Duration::from_secs(state.cfg.rematch_wait_secs);
    let search_limit = Duration::from_secs(state.cfg.search_timeout_secs);

    loop {
        if *shutdown_rx.borrow() {
            break;
        }
        if !is_matched && *standby_pause_rx.borrow() {
            log_line(&format!(
                "[STANDBY #{slot_id}] Pausing standby while yield peer is online"
            ));
            break;
        }
        if !is_matched && state.cfg.search_timeout_secs > 0 && started_at.elapsed() >= search_limit
        {
            log_line(&format!("[STANDBY #{slot_id}] Recycling idle standby"));
            break;
        }
        if is_matched {
            if let Some(ended) = game_ended_at {
                if state.cfg.rematch_wait_secs > 0 && ended.elapsed() >= rematch_limit {
                    log_line(&format!(
                        "[GAME #{slot_id}] Rematch grace expired vs '{opponent_name}'"
                    ));
                    break;
                }
            } else if state.cfg.idle_timeout_secs > 0 && last_activity.elapsed() >= idle_limit {
                log_line(&format!(
                    "[GAME #{slot_id}] Idle timeout vs '{opponent_name}'"
                ));
                break;
            }
        }

        let ev = tokio::select! {
            _ = shutdown_rx.changed() => {
                break;
            }
            _ = standby_pause_rx.changed(), if !is_matched => {
                if *standby_pause_rx.borrow() {
                    log_line(&format!(
                        "[STANDBY #{slot_id}] Pausing standby while yield peer is online"
                    ));
                    break;
                }
                continue;
            }
            polled = mgr.events.poll(Duration::from_millis(500)) => {
                match polled {
                    Some(ev) => ev,
                    None => continue,
                }
            }
        };

        match ev {
            NativeEvent::Presence { online, searching } => {
                if online > 1 {
                    log_line(&format!(
                        "[PRESENCE #{slot_id}] {online} online, {searching} searching"
                    ));
                }
            }
            NativeEvent::Matched {
                local_side,
                opponent_name: opp,
                clock_on,
                clock_minutes,
                clock_increment_sec,
                ..
            } => {
                if !is_matched {
                    is_matched = true;
                    state.fast_failures.store(0, Ordering::SeqCst);
                    let cnt = state.active_games.fetch_add(1, Ordering::SeqCst) + 1;
                    state.standby_running.store(false, Ordering::SeqCst);
                    state.wake.notify_one();
                    opponent_name = opp;
                    log_line(&format!(
                        "[MATCH #{slot_id}] Paired vs '{opponent_name}' as {local_side} (active_games={cnt}/{})",
                        state.cfg.max_games
                    ));
                }
                mgr.set_presence_status("playing");
                game = GameState::new();
                game_ended_at = None;
                local_is_white = local_side.eq_ignore_ascii_case("white");
                match_clock_on = clock_on;
                match_inc_ms = (clock_increment_sec as u64) * 1000;
                match_initial_ms = (clock_minutes as u64) * 60_000;
                white_ms_rem = match_initial_ms;
                black_ms_rem = match_initial_ms;
                turn_started = Instant::now();

                if local_is_white {
                    tokio::time::sleep(Duration::from_millis(450)).await;
                    if play_if_my_turn(
                        slot_id,
                        &state,
                        &mgr,
                        &mut game,
                        local_is_white,
                        &mut last_win_prob,
                        match_clock_on,
                        match_inc_ms,
                        &mut white_ms_rem,
                        &mut black_ms_rem,
                        &mut turn_started,
                    )
                    .await
                    {
                        game_ended_at = Some(Instant::now());
                    }
                }
                last_activity = Instant::now();
            }
            NativeEvent::MoveReceived {
                seq,
                lan,
                white_ms,
                black_ms,
            } => {
                if (seq as usize) == game.moves.len() + 1 {
                    if let Some(w) = white_ms {
                        white_ms_rem = w;
                    }
                    if let Some(b) = black_ms {
                        black_ms_rem = b;
                    }
                    if let Err(e) = game.push_uci(&lan) {
                        log_line(&format!(
                            "[GAME #{slot_id}] Invalid opponent move '{lan}': {e}"
                        ));
                        continue;
                    }
                    turn_started = Instant::now();
                    if game.pos.is_game_over() || game.is_repetition(3) {
                        game_ended_at = Some(Instant::now());
                    } else {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        if play_if_my_turn(
                            slot_id,
                            &state,
                            &mgr,
                            &mut game,
                            local_is_white,
                            &mut last_win_prob,
                            match_clock_on,
                            match_inc_ms,
                            &mut white_ms_rem,
                            &mut black_ms_rem,
                            &mut turn_started,
                        )
                        .await
                        {
                            game_ended_at = Some(Instant::now());
                        }
                    }
                    last_activity = Instant::now();
                }
            }
            NativeEvent::DrawOffered => {
                last_activity = Instant::now();
                if last_win_prob <= 0.50 {
                    log_line(&format!(
                        "[GAME #{slot_id}] Accepting draw vs '{opponent_name}' (wp={:.1}%)",
                        last_win_prob * 100.0
                    ));
                    let _ = mgr.send(WireMessage::DrawAccept);
                    game_ended_at = Some(Instant::now());
                } else {
                    log_line(&format!(
                        "[GAME #{slot_id}] Declining draw vs '{opponent_name}' (wp={:.1}%)",
                        last_win_prob * 100.0
                    ));
                    let _ = mgr.send(WireMessage::DrawDecline);
                }
            }
            NativeEvent::DrawAccepted => {
                last_activity = Instant::now();
                game_ended_at = Some(Instant::now());
            }
            NativeEvent::OpponentResigned => {
                log_line(&format!(
                    "[GAME #{slot_id}] Opponent '{opponent_name}' resigned"
                ));
                last_activity = Instant::now();
                game_ended_at = Some(Instant::now());
            }
            NativeEvent::RematchOffered => {
                game_ended_at = None;
                let new_side = if local_is_white { "black" } else { "white" };
                let new_game_id = format!("rematch-{}-{slot_id}", std::process::id());
                log_line(&format!(
                    "[GAME #{slot_id}] Accepting rematch vs '{opponent_name}' as {new_side}"
                ));
                let _ = mgr.send(WireMessage::RematchAccept {
                    game_id: new_game_id,
                    accepter_side: new_side.into(),
                });
                game = GameState::new();
                local_is_white = !local_is_white;
                white_ms_rem = match_initial_ms;
                black_ms_rem = match_initial_ms;
                turn_started = Instant::now();
                if local_is_white {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    if play_if_my_turn(
                        slot_id,
                        &state,
                        &mgr,
                        &mut game,
                        local_is_white,
                        &mut last_win_prob,
                        match_clock_on,
                        match_inc_ms,
                        &mut white_ms_rem,
                        &mut black_ms_rem,
                        &mut turn_started,
                    )
                    .await
                    {
                        game_ended_at = Some(Instant::now());
                    }
                }
                last_activity = Instant::now();
            }
            NativeEvent::RematchAccepted { local_side, .. } => {
                game_ended_at = None;
                mgr.set_presence_status("playing");
                game = GameState::new();
                local_is_white = local_side.eq_ignore_ascii_case("white");
                white_ms_rem = match_initial_ms;
                black_ms_rem = match_initial_ms;
                turn_started = Instant::now();
                if local_is_white {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    if play_if_my_turn(
                        slot_id,
                        &state,
                        &mgr,
                        &mut game,
                        local_is_white,
                        &mut last_win_prob,
                        match_clock_on,
                        match_inc_ms,
                        &mut white_ms_rem,
                        &mut black_ms_rem,
                        &mut turn_started,
                    )
                    .await
                    {
                        game_ended_at = Some(Instant::now());
                    }
                }
                last_activity = Instant::now();
            }
            NativeEvent::Disconnected { reason } => {
                log_line(&format!("[GAME #{slot_id}] Disconnected ({reason})"));
                break;
            }
            NativeEvent::Error { message } => {
                log_line(&format!("[ERR #{slot_id}] {message}"));
                break;
            }
            _ => {}
        }
    }

    mgr.stop_presence();
    mgr.disconnect();
    state.peer_filter.remove_ignored(&slot_peer_id);

    let lifetime = started_at.elapsed().as_secs_f32();
    if is_matched {
        let remaining = state.active_games.fetch_sub(1, Ordering::SeqCst) - 1;
        log_line(&format!(
            "[EXIT #{slot_id}] MATCH vs '{opponent_name}' finished after {lifetime:.1}s (active_games={remaining}/{})",
            state.cfg.max_games
        ));
    } else {
        if lifetime < 10.0 && !*shutdown_rx.borrow() && !*standby_pause_rx.borrow() {
            state.fast_failures.fetch_add(1, Ordering::SeqCst);
        } else {
            state.fast_failures.store(0, Ordering::SeqCst);
        }
        state.standby_running.store(false, Ordering::SeqCst);
        log_line(&format!(
            "[EXIT #{slot_id}] STANDBY closed after {lifetime:.1}s"
        ));
    }
    state.wake.notify_one();
}

#[allow(clippy::too_many_arguments)]
async fn play_if_my_turn(
    slot_id: usize,
    state: &Arc<SharedState>,
    mgr: &ChessP2pManager,
    game: &mut GameState,
    local_is_white: bool,
    last_win_prob: &mut f32,
    match_clock_on: bool,
    match_inc_ms: u64,
    white_ms_rem: &mut u64,
    black_ms_rem: &mut u64,
    turn_started: &mut Instant,
) -> bool {
    let my_turn = (game.moves.len() % 2 == 0) == local_is_white;
    if !my_turn {
        return false;
    }
    match compute_pawn_move(state.clone(), game.clone(), state.cfg.temp).await {
        Ok(Some((lan, wp, ms))) => {
            *last_win_prob = wp;
            if match_clock_on && !game.moves.is_empty() {
                let elapsed = turn_started.elapsed().as_millis() as u64;
                if local_is_white {
                    *white_ms_rem = white_ms_rem.saturating_sub(elapsed) + match_inc_ms;
                } else {
                    *black_ms_rem = black_ms_rem.saturating_sub(elapsed) + match_inc_ms;
                }
            }
            if let Err(e) = game.push_uci(&lan) {
                log_line(&format!("[ERR #{slot_id}] engine produced illegal '{lan}': {e}"));
                return true;
            }
            let seq = game.moves.len() as u32;
            *turn_started = Instant::now();
            let _ = mgr.send(WireMessage::Move {
                seq,
                lan: lan.clone(),
                white_ms: match_clock_on.then_some(*white_ms_rem),
                black_ms: match_clock_on.then_some(*black_ms_rem),
            });
            if ms > 1000 {
                log_line(&format!(
                    "[GAME #{slot_id}] Slow move {seq}:{lan} ({ms}ms, wp={:.1}%)",
                    wp * 100.0
                ));
            }
            game.pos.is_game_over() || game.is_repetition(3)
        }
        Ok(None) => true,
        Err(e) => {
            log_line(&format!("[ERR #{slot_id}] inference error: {e:#}"));
            true
        }
    }
}

async fn run_print_peers() -> Result<()> {
    let (tx, mut rx) = mpsc::unbounded_channel::<PeerPresenceUpdate>();
    let mut observer = start_presence_observer(&tokio::runtime::Handle::current(), tx);
    log_line("[OBSERVER] Silently listening for Chess++ presence beats (Ctrl-C to stop)...");
    let shutdown_fut = wait_shutdown_signal();
    tokio::pin!(shutdown_fut);
    let mut seen: HashMap<String, String> = HashMap::new();
    loop {
        tokio::select! {
            _ = &mut shutdown_fut => break,
            Some(upd) = rx.recv() => {
                let changed = seen.get(&upd.peer_id).map(|s| s.as_str()) != Some(upd.status.as_str());
                seen.insert(upd.peer_id.clone(), upd.status.clone());
                if changed {
                    log_line(&format!("[PEER] id={} status={}", upd.peer_id, upd.status));
                }
            }
        }
    }
    observer.stop();
    Ok(())
}

async fn run_yield_watcher(
    yield_peers: HashSet<String>,
    yield_mode: YieldMode,
    resume_delay: Duration,
    mut presence_rx: mpsc::UnboundedReceiver<PeerPresenceUpdate>,
    mut handshake_hit_rx: mpsc::UnboundedReceiver<String>,
    standby_pause_tx: watch::Sender<bool>,
    wake: Arc<SharedState>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut active: HashMap<String, (String, Instant)> = HashMap::new();
    let mut paused = false;
    let mut resume_at: Option<Instant> = None;
    let mut tick = tokio::time::interval(Duration::from_secs(2));
    tick.tick().await;

    let recompute = |active: &mut HashMap<String, (String, Instant)>,
                     paused: &mut bool,
                     resume_at: &mut Option<Instant>,
                     now: Instant| {
        let mut expired = Vec::new();
        active.retain(|id, (_, seen)| {
            let keep = now.saturating_duration_since(*seen) <= YIELD_TTL;
            if !keep {
                expired.push(id.clone());
            }
            keep
        });
        for id in expired {
            log_line(&format!(
                "[YIELD] Peer {} timed out ({}s without heartbeat)",
                short_peer_id(&id),
                YIELD_TTL.as_secs()
            ));
        }

        let want_pause = active
            .values()
            .any(|(st, _)| yield_status_active(yield_mode, st));

        if want_pause {
            *resume_at = None;
            if !*paused {
                *paused = true;
                let _ = standby_pause_tx.send(true);
                wake.wake.notify_one();
                log_line("[YIELD] Pausing Pawn bot standby (yield peer active)");
            }
        } else if *paused {
            match *resume_at {
                None => {
                    if resume_delay.is_zero() {
                        *paused = false;
                        let _ = standby_pause_tx.send(false);
                        wake.wake.notify_one();
                        log_line("[YIELD] Yield peer offline — resuming Pawn bot standby");
                    } else {
                        *resume_at = Some(now + resume_delay);
                        log_line(&format!(
                            "[YIELD] Yield peer offline — resuming Pawn bot standby in {}s",
                            resume_delay.as_secs()
                        ));
                    }
                }
                Some(deadline) if now >= deadline => {
                    *resume_at = None;
                    *paused = false;
                    let _ = standby_pause_tx.send(false);
                    wake.wake.notify_one();
                    log_line("[YIELD] Resuming Pawn bot standby");
                }
                Some(_) => {}
            }
        }
    };

    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
            Some(upd) = presence_rx.recv() => {
                let id = upd.peer_id.trim().to_ascii_lowercase();
                if !yield_peers.contains(&id) {
                    continue;
                }
                let now = Instant::now();
                let prev = active.get(&id).map(|(s, _)| s.clone());
                if upd.status == "offline" {
                    if active.remove(&id).is_some() {
                        log_line(&format!("[YIELD] Peer {} went offline", short_peer_id(&id)));
                    }
                } else {
                    if prev.as_deref() != Some(upd.status.as_str()) {
                        log_line(&format!(
                            "[YIELD] Peer {} status -> {}",
                            short_peer_id(&id),
                            upd.status
                        ));
                    }
                    active.insert(id, (upd.status, now));
                }
                recompute(&mut active, &mut paused, &mut resume_at, now);
            }
            Some(hit_id) = handshake_hit_rx.recv() => {
                let id = hit_id.trim().to_ascii_lowercase();
                if !yield_peers.contains(&id) {
                    continue;
                }
                let now = Instant::now();
                log_line(&format!(
                    "[YIELD] Rejected Quick Match handshake from yield peer {} (SlotBusy)",
                    short_peer_id(&id)
                ));
                active.insert(id, ("searching".to_string(), now));
                recompute(&mut active, &mut paused, &mut resume_at, now);
            }
            _ = tick.tick() => {
                recompute(&mut active, &mut paused, &mut resume_at, Instant::now());
            }
        }
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let cfg = Config::parse_args()?;
    if cfg.print_peers {
        return run_print_peers().await;
    }
    cleanup_stale_temp_dirs();

    let t0 = Instant::now();
    log_line(&format!(
        "[PAWN] Loading pure-Rust tract-onnx engine from {}.safetensors (temp={}, threads={})...",
        cfg.weights.display(),
        cfg.temp,
        cfg.threads
    ));
    let mut engine = load_engine(&cfg.weights, cfg.threads)?;
    let warm_t0 = Instant::now();
    let warm = engine
        .best_move(&GameState::new(), 0.0, true)
        .map_err(|e| anyhow::anyhow!("warmup failed: {e}"))?;
    let warm_ms = warm_t0.elapsed().as_millis();
    if let Some((mv, wp)) = warm {
        log_line(&format!(
            "[PAWN] Pure-Rust engine ready in {:.2}s (warmup {} in {}ms, wp={:.1}%)",
            t0.elapsed().as_secs_f32(),
            move_to_uci(&mv),
            warm_ms,
            wp * 100.0
        ));
    }

    let peer_filter = PeerFilter::new();
    let (handshake_hit_tx, handshake_hit_rx) = mpsc::unbounded_channel::<String>();
    if !cfg.yield_peers.is_empty() {
        peer_filter.set_ignored(cfg.yield_peers.iter().cloned());
        peer_filter.set_on_ignored(handshake_hit_tx);
    }

    let yield_peers = cfg.yield_peers.clone();
    let yield_mode = cfg.yield_mode;
    let yield_resume_delay = Duration::from_secs(cfg.yield_resume_delay_secs);

    let state = Arc::new(SharedState {
        cfg,
        engine: Mutex::new(engine),
        peer_filter,
        active_games: AtomicUsize::new(0),
        standby_running: AtomicBool::new(false),
        fast_failures: AtomicUsize::new(0),
        wake: Notify::new(),
    });

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (standby_pause_tx, standby_pause_rx) = watch::channel(false);

    let mut _presence_observer = None;
    let mut yield_task = None;
    if !yield_peers.is_empty() {
        let short_list: Vec<String> = yield_peers.iter().map(|p| short_peer_id(p)).collect();
        log_line(&format!(
            "[YIELD] Auto-yield enabled (mode={}, resume_delay={}s) for: {}",
            match yield_mode {
                YieldMode::Any => "any",
                YieldMode::Searching => "searching",
            },
            yield_resume_delay.as_secs(),
            short_list.join(", ")
        ));
        let (presence_tx, presence_rx) = mpsc::unbounded_channel::<PeerPresenceUpdate>();
        _presence_observer = Some(start_presence_observer(
            &tokio::runtime::Handle::current(),
            presence_tx,
        ));
        let st = state.clone();
        let rx = shutdown_rx.clone();
        yield_task = Some(tokio::spawn(async move {
            run_yield_watcher(
                yield_peers,
                yield_mode,
                yield_resume_delay,
                presence_rx,
                handshake_hit_rx,
                standby_pause_tx,
                st,
                rx,
            )
            .await;
        }));
        // Brief initial presence listen so if a yield peer is already online at startup,
        // we pause immediately without briefly spawning a standby bot.
        tokio::time::sleep(Duration::from_secs(4)).await;
    }

    let mut next_slot_id: usize = 1;
    let mut offline_backoff = Duration::from_secs(5);
    let mut tasks = tokio::task::JoinSet::new();

    let shutdown_fut = wait_shutdown_signal();
    tokio::pin!(shutdown_fut);

    loop {
        while tasks.try_join_next().is_some() {}

        let is_paused = *standby_pause_rx.borrow();
        let need_standby = !is_paused
            && !state.standby_running.load(Ordering::SeqCst)
            && state.active_games.load(Ordering::SeqCst) < state.cfg.max_games;

        if need_standby {
            if !check_internet().await {
                log_line(&format!(
                    "[NET] Internet unreachable; retrying in {}s...",
                    offline_backoff.as_secs()
                ));
                tokio::select! {
                    _ = &mut shutdown_fut => break,
                    _ = tokio::time::sleep(offline_backoff) => {}
                }
                offline_backoff = (offline_backoff * 2).min(Duration::from_secs(30));
                continue;
            }
            offline_backoff = Duration::from_secs(5);

            let fails = state.fast_failures.load(Ordering::SeqCst);
            if fails > 0 {
                let secs = (5u64 << (fails.saturating_sub(1).min(4))).min(30);
                log_line(&format!(
                    "[POOL] Backing off {secs}s after {fails} fast standby exit(s)"
                ));
                tokio::select! {
                    _ = &mut shutdown_fut => break,
                    _ = tokio::time::sleep(Duration::from_secs(secs)) => {}
                }
            }

            if !*standby_pause_rx.borrow()
                && state
                    .standby_running
                    .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
            {
                let slot_id = next_slot_id;
                next_slot_id += 1;
                let st = state.clone();
                let rx = shutdown_rx.clone();
                let pause_rx = standby_pause_rx.clone();
                tasks.spawn(async move {
                    run_peer_slot(slot_id, st, rx, pause_rx).await;
                });
            }
        }

        tokio::select! {
            _ = &mut shutdown_fut => break,
            _ = state.wake.notified() => {}
            _ = tokio::time::sleep(Duration::from_secs(5)) => {}
        }
    }

    log_line("[POOL] Shutdown signal received; closing all active slots...");
    let _ = shutdown_tx.send(true);
    if let Some(mut obs) = _presence_observer.take() {
        obs.stop();
    }
    if let Some(jt) = yield_task.take() {
        let _ = tokio::time::timeout(Duration::from_secs(2), jt).await;
    }
    let _ = tokio::time::timeout(Duration::from_secs(4), async {
        while tasks.join_next().await.is_some() {}
    })
    .await;
    log_line("[POOL] All slots stopped cleanly.");
    Ok(())
}
