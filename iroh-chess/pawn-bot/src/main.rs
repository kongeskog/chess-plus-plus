//! Pure-Rust 24/7 Chess++ Pawn 0.94M standby pool daemon.
//!
//! Zero Python, zero NumPy, zero child processes, zero IPC sockets:
//! - Loads `pawn-core` (`TractDirectRunner`) once into RAM and shares it across all
//!   concurrent games via `tokio::task::spawn_blocking`.
//! - Keeps strictly ONE standby Quick Match slot searching at any moment (zero
//!   bot-vs-bot matches) while anchoring the serverless `iroh-gossip` presence mesh.
//! - On match, immediately spawns the next standby slot (up to `--max-games`).
//! - Handles internet outages with exponential backoff, 30-min presence rollover,
//!   idle/abandoned game timeouts, post-game rematch grace periods, and clean
//!   `SIGTERM`/`SIGINT` offline broadcasts + temp-dir cleanup.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use chesspp_iroh::protocol::{NativeEvent, WireMessage};
use chesspp_iroh::session::ChessP2pManager;
use pawn_core::{
    Engine, ExportOptions, GameState, PawnWeights, TractDirectRunner, export_onnx, move_to_uci,
    set_intra_threads,
};
use shakmaty::Position;
use tokio::net::TcpStream;
use tokio::sync::{Notify, watch};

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
}

impl Config {
    fn parse_args() -> Result<Self> {
        let args: Vec<String> = std::env::args().skip(1).collect();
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
                           --threads <N>             tract MatMul threads (default: 2)"
                    );
                    std::process::exit(0);
                }
                other => anyhow::bail!("unknown argument: {other}"),
            }
            i += 1;
        }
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
    engine: Mutex<Engine<TractDirectRunner>>,
    active_games: AtomicUsize,
    standby_running: AtomicBool,
    fast_failures: AtomicUsize,
    wake: Notify,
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

fn load_engine(weights_prefix: &Path, threads: usize) -> Result<Engine<TractDirectRunner>> {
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
    let runner = TractDirectRunner::from_onnx_bytes(&onnx_bytes, opts.batch_size, opts.value_sigmoid)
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
) {
    let started_at = Instant::now();
    let dir = std::env::temp_dir().join(format!("chesspp-peer-{}-{slot_id}", std::process::id()));
    let _dir_guard = TempDirGuard(dir.clone());

    let mgr = ChessP2pManager::new();
    let init_res = mgr.init(dir.to_str().unwrap_or("/tmp"));
    if let Err(e) = init_res {
        log_line(&format!("[ERR #{slot_id}] init failed: {e:#}"));
        state.fast_failures.fetch_add(1, Ordering::SeqCst);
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

    let lifetime = started_at.elapsed().as_secs_f32();
    if is_matched {
        let remaining = state.active_games.fetch_sub(1, Ordering::SeqCst) - 1;
        log_line(&format!(
            "[EXIT #{slot_id}] MATCH vs '{opponent_name}' finished after {lifetime:.1}s (active_games={remaining}/{})",
            state.cfg.max_games
        ));
    } else {
        if lifetime < 10.0 && !*shutdown_rx.borrow() {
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

#[tokio::main]
async fn main() -> Result<()> {
    let cfg = Config::parse_args()?;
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

    let state = Arc::new(SharedState {
        cfg,
        engine: Mutex::new(engine),
        active_games: AtomicUsize::new(0),
        standby_running: AtomicBool::new(false),
        fast_failures: AtomicUsize::new(0),
        wake: Notify::new(),
    });

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let mut next_slot_id: usize = 1;
    let mut offline_backoff = Duration::from_secs(5);
    let mut tasks = tokio::task::JoinSet::new();

    let shutdown_fut = wait_shutdown_signal();
    tokio::pin!(shutdown_fut);

    loop {
        while tasks.try_join_next().is_some() {}

        let need_standby = !state.standby_running.load(Ordering::SeqCst)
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

            if state
                .standby_running
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                let slot_id = next_slot_id;
                next_slot_id += 1;
                let st = state.clone();
                let rx = shutdown_rx.clone();
                tasks.spawn(async move {
                    run_peer_slot(slot_id, st, rx).await;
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
    let _ = tokio::time::timeout(Duration::from_secs(4), async {
        while tasks.join_next().await.is_some() {}
    })
    .await;
    log_line("[POOL] All slots stopped cleanly.");
    Ok(())
}
