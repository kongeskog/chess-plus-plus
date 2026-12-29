use anyhow::{anyhow, Context, Result};
use chesspp_iroh::protocol::{generate_room_code, NativeEvent, WireMessage};
use chesspp_iroh::session::ChessP2pManager;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::os::unix::net::UnixStream;

enum MoveProvider {
    Pawn(PawnProcess),
    #[cfg(unix)]
    Socket(PathBuf),
    Fixed(Option<String>),
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct PawnProcess {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl PawnProcess {
    fn spawn(script_path: &PathBuf, weights_prefix: &PathBuf, temp: &str) -> Result<Self> {
        let mut child = Command::new("uv")
            .arg("run")
            .arg("--quiet")
            .arg("--script")
            .arg(script_path)
            .arg(weights_prefix)
            .arg(temp)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .context("failed to spawn uv run pawn_engine.py")?;

        let stdin = child.stdin.take().ok_or_else(|| anyhow!("missing stdin"))?;
        let stdout = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| anyhow!("missing stdout"))?,
        );
        let mut proc = Self {
            child,
            stdin,
            stdout,
        };
        let mut ready = String::new();
        proc.stdout.read_line(&mut ready)?;
        if ready.trim() != "READY" {
            anyhow::bail!("pawn_engine.py did not report READY (got: {})", ready.trim());
        }
        Ok(proc)
    }

    fn best_move(&mut self, moves: &[String]) -> Result<(Option<String>, f32)> {
        if moves.is_empty() {
            writeln!(self.stdin, "moves")?;
        } else {
            writeln!(self.stdin, "moves {}", moves.join(" "))?;
        }
        self.stdin.flush()?;
        let mut line = String::new();
        self.stdout.read_line(&mut line)?;
        parse_move_response(&line)
    }
}

fn parse_move_response(line: &str) -> Result<(Option<String>, f32)> {
    let mut parts = line.split_whitespace();
    let mv = parts.next().unwrap_or("none");
    let wp: f32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0.5);
    if mv == "none" {
        Ok((None, wp))
    } else {
        Ok((Some(mv.to_string()), wp))
    }
}

#[cfg(unix)]
fn query_pawn_socket(sock_path: &PathBuf, moves: &[String]) -> Result<(Option<String>, f32)> {
    let mut stream = UnixStream::connect(sock_path)
        .with_context(|| format!("connect to pawn socket {}", sock_path.display()))?;
    stream.set_read_timeout(Some(Duration::from_secs(15)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    if moves.is_empty() {
        writeln!(stream, "moves")?;
    } else {
        writeln!(stream, "moves {}", moves.join(" "))?;
    }
    stream.flush()?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    parse_move_response(&line)
}

impl Drop for PawnProcess {
    fn drop(&mut self) {
        let _ = writeln!(self.stdin, "quit");
        let _ = self.stdin.flush();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl MoveProvider {
    fn next_move(&mut self, moves: &[String]) -> Result<(Option<String>, Option<f32>)> {
        match self {
            MoveProvider::Pawn(p) => {
                let (mv, wp) = p.best_move(moves)?;
                Ok((mv, Some(wp)))
            }
            #[cfg(unix)]
            MoveProvider::Socket(sock) => {
                let (mv, wp) = query_pawn_socket(sock, moves)?;
                Ok((mv, Some(wp)))
            }
            MoveProvider::Fixed(slot) => Ok((slot.take(), None)),
        }
    }
}

async fn wait_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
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

#[tokio::main]
async fn main() -> Result<()> {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let mut use_fixed: Option<String> = None;
    let mut pawn_socket: Option<PathBuf> = None;
    let mut temp = String::from("0.0");
    let mut color_pref = String::from("random");
    let mut clock_on = true;
    let mut clock_minutes: u32 = 3;
    let mut clock_increment_sec: u32 = 0;
    let mut idle_timeout_secs: u64 = 0;
    let mut rematch_wait_secs: u64 = 0;
    let mut search_timeout_secs: u64 = 0;
    let mut positional: Vec<String> = Vec::new();

    let mut i = 0;
    while i < raw_args.len() {
        match raw_args[i].as_str() {
            "--fixed" => {
                i += 1;
                use_fixed = raw_args.get(i).cloned();
            }
            "--pawn-socket" => {
                i += 1;
                pawn_socket = raw_args.get(i).map(PathBuf::from);
            }
            "--temp" => {
                i += 1;
                if let Some(t) = raw_args.get(i) {
                    temp = t.clone();
                }
            }
            "--color" => {
                i += 1;
                if let Some(c) = raw_args.get(i) {
                    color_pref = c.clone();
                }
            }
            "--idle-timeout" => {
                i += 1;
                if let Some(s) = raw_args.get(i) {
                    idle_timeout_secs = s.parse().unwrap_or(0);
                }
            }
            "--rematch-wait" => {
                i += 1;
                if let Some(s) = raw_args.get(i) {
                    rematch_wait_secs = s.parse().unwrap_or(0);
                }
            }
            "--search-timeout" => {
                i += 1;
                if let Some(s) = raw_args.get(i) {
                    search_timeout_secs = s.parse().unwrap_or(0);
                }
            }
            "--clock" => {
                i += 1;
                if let Some(spec) = raw_args.get(i) {
                    if spec.eq_ignore_ascii_case("off") || spec == "0" {
                        clock_on = false;
                    } else if let Some((m, inc)) = spec.split_once('+') {
                        clock_on = true;
                        clock_minutes = m.parse().unwrap_or(3);
                        clock_increment_sec = inc.parse().unwrap_or(0);
                    } else if let Ok(m) = spec.parse::<u32>() {
                        clock_on = m > 0;
                        clock_minutes = m.max(1);
                        clock_increment_sec = 0;
                    }
                }
            }
            other => positional.push(other.to_string()),
        }
        i += 1;
    }

    if positional.is_empty() {
        eprintln!("Chess++ P2P LinuxPeer (powered by d3xvn/pawn 0.94M transformer)");
        eprintln!("Usage:");
        eprintln!("  peer host [CODE] [NAME] [--color white|black|random] [--clock 3+0|5+0|off] [--temp 0.0]");
        eprintln!("  peer join <CODE_OR_ID> [NAME] [--temp 0.0]");
        eprintln!("  peer quickmatch [NAME] [--clock 3+0|5+0|off] [--temp 0.0]");
        eprintln!("  Optional daemon flags: --pawn-socket <path> --idle-timeout <sec> --rematch-wait <sec> --search-timeout <sec>");
        eprintln!("  (add --fixed e7e5 to play a single scripted move instead of Pawn)");
        std::process::exit(1);
    }

    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let script_path = manifest_dir.join("pawn_engine.py");
    let weights_prefix = manifest_dir.join("pawn-repo/weights/pawn-1m");

    let mut provider = if let Some(fixed_lan) = use_fixed {
        MoveProvider::Fixed(Some(fixed_lan))
    } else if let Some(sock) = pawn_socket {
        #[cfg(unix)]
        {
            println!("ENGINE=d3xvn/pawn (shared socket {})", sock.display());
            MoveProvider::Socket(sock)
        }
        #[cfg(not(unix))]
        {
            let _ = sock;
            anyhow::bail!("--pawn-socket is only supported on Unix platforms");
        }
    } else if script_path.exists()
        && PathBuf::from(format!("{}.safetensors", weights_prefix.display())).exists()
    {
        println!("ENGINE=d3xvn/pawn (0.94M searchless transformer, temp={temp})");
        MoveProvider::Pawn(PawnProcess::spawn(&script_path, &weights_prefix, &temp)?)
    } else {
        anyhow::bail!(
            "d3xvn/pawn weights not found at {}.safetensors — clone https://github.com/d3xvn/pawn into iroh-chess/pawn-repo or pass --pawn-socket <path> / --fixed <LAN>",
            weights_prefix.display()
        );
    };

    let default_name = match &provider {
        MoveProvider::Fixed(_) => "LinuxPeer",
        _ => "Pawn 0.94M",
    };

    let mgr = ChessP2pManager::new();
    let dir = std::env::temp_dir().join(format!("chesspp-peer-{}", std::process::id()));
    let _dir_guard = TempDirGuard(dir.clone());
    let id = mgr.init(dir.to_str().unwrap())?;
    println!("LOCAL_PEER_ID={id}");

    let handle = tokio::runtime::Handle::current();

    match positional[0].as_str() {
        "host" => {
            let code = positional
                .get(1)
                .cloned()
                .unwrap_or_else(generate_room_code);
            let name = positional
                .get(2)
                .cloned()
                .unwrap_or_else(|| default_name.into());
            mgr.start_host_room(
                &handle,
                code,
                name,
                color_pref,
                clock_on,
                clock_minutes,
                clock_increment_sec,
            )?;
        }
        "join" => {
            let target = positional
                .get(1)
                .ok_or_else(|| anyhow!("missing target room code or peer id"))?
                .clone();
            let name = positional
                .get(2)
                .cloned()
                .unwrap_or_else(|| default_name.into());
            mgr.start_join_room(&handle, target, name)?;
        }
        "quickmatch" => {
            let name = positional
                .get(1)
                .cloned()
                .unwrap_or_else(|| default_name.into());
            let _ = mgr.start_presence(&handle, "searching");
            mgr.start_quick_match(
                &handle,
                name,
                clock_on,
                clock_minutes,
                clock_increment_sec,
            )?;
        }
        other => anyhow::bail!("unknown command: {other}"),
    }

    let started_at = Instant::now();
    let mut is_matched = false;
    let mut last_activity = Instant::now();
    let mut game_ended_at: Option<Instant> = None;

    let mut moves: Vec<String> = Vec::new();
    let mut local_is_white = false;
    let mut last_win_prob: f32 = 0.5;
    let mut match_clock_on = false;
    let mut match_inc_ms: u64 = 0;
    let mut match_initial_ms: u64 = 180_000;
    let mut white_ms_rem: u64 = 180_000;
    let mut black_ms_rem: u64 = 180_000;
    #[allow(unused_assignments)]
    let mut turn_started = Instant::now();

    let maybe_play = |provider: &mut MoveProvider,
                      mgr: &ChessP2pManager,
                      moves: &mut Vec<String>,
                      local_is_white: bool,
                      last_win_prob: &mut f32,
                      match_clock_on: bool,
                      match_inc_ms: u64,
                      white_ms_rem: &mut u64,
                      black_ms_rem: &mut u64,
                      turn_started: &mut Instant|
     -> Result<bool> {
        let my_turn = (moves.len() % 2 == 0) == local_is_white;
        if !my_turn {
            return Ok(false);
        }
        let (mv_opt, wp_opt) = provider.next_move(moves)?;
        if let Some(wp) = wp_opt {
            *last_win_prob = wp;
        }
        if let Some(lan) = mv_opt {
            if match_clock_on && !moves.is_empty() {
                let elapsed = turn_started.elapsed().as_millis() as u64;
                if local_is_white {
                    *white_ms_rem = white_ms_rem.saturating_sub(elapsed) + match_inc_ms;
                } else {
                    *black_ms_rem = black_ms_rem.saturating_sub(elapsed) + match_inc_ms;
                }
            }
            moves.push(lan.clone());
            let seq = moves.len() as u32;
            *turn_started = Instant::now();
            mgr.send(WireMessage::Move {
                seq,
                lan: lan.clone(),
                white_ms: match_clock_on.then_some(*white_ms_rem),
                black_ms: match_clock_on.then_some(*black_ms_rem),
            })?;
            match wp_opt {
                Some(wp) => println!("SENT_MOVE={seq}:{lan} (pawn_wp={:.1}%)", wp * 100.0),
                None => println!("SENT_MOVE={seq}:{lan}"),
            }
            Ok(false)
        } else {
            // Engine reports no legal moves (checkmate, stalemate, or automatic draw).
            Ok(true)
        }
    };

    let shutdown_fut = wait_shutdown_signal();
    tokio::pin!(shutdown_fut);

    loop {
        if !is_matched
            && search_timeout_secs > 0
            && started_at.elapsed() >= Duration::from_secs(search_timeout_secs)
        {
            println!("TIMEOUT=search_recycle");
            break;
        }
        if is_matched {
            if let Some(ended) = game_ended_at {
                if rematch_wait_secs > 0 && ended.elapsed() >= Duration::from_secs(rematch_wait_secs)
                {
                    println!("TIMEOUT=rematch_wait");
                    break;
                }
            } else if idle_timeout_secs > 0
                && last_activity.elapsed() >= Duration::from_secs(idle_timeout_secs)
            {
                println!("TIMEOUT=match_idle");
                break;
            }
        }

        let ev = tokio::select! {
            _ = &mut shutdown_fut => {
                println!("SIGNAL=shutdown");
                break;
            }
            polled = mgr.events.poll(Duration::from_millis(500)) => {
                match polled {
                    Some(ev) => ev,
                    None => continue,
                }
            }
        };

        println!("EVENT={}", serde_json::to_string(&ev)?);
        let _ = std::io::stdout().flush();

        match ev {
            NativeEvent::RoomReady { code, .. } => {
                println!(">>> Share this room code in Chess++: {code} <<<");
            }
            NativeEvent::Matched {
                local_side,
                opponent_name,
                clock_on: m_clock_on,
                clock_minutes: m_clock_min,
                clock_increment_sec: m_clock_inc,
                ..
            } => {
                is_matched = true;
                game_ended_at = None;
                moves.clear();
                mgr.set_presence_status("playing");
                local_is_white = local_side.eq_ignore_ascii_case("white");
                match_clock_on = m_clock_on;
                match_inc_ms = (m_clock_inc as u64) * 1000;
                match_initial_ms = (m_clock_min as u64) * 60_000;
                white_ms_rem = match_initial_ms;
                black_ms_rem = match_initial_ms;
                turn_started = Instant::now();
                let clock_desc = if m_clock_on {
                    format!("{m_clock_min}+{m_clock_inc}")
                } else {
                    "untimed".to_string()
                };
                println!(
                    ">>> Matched vs {opponent_name}! Playing as {local_side} ({clock_desc}). <<<"
                );
                tokio::time::sleep(Duration::from_millis(450)).await;
                if maybe_play(
                    &mut provider,
                    &mgr,
                    &mut moves,
                    local_is_white,
                    &mut last_win_prob,
                    match_clock_on,
                    match_inc_ms,
                    &mut white_ms_rem,
                    &mut black_ms_rem,
                    &mut turn_started,
                )? {
                    game_ended_at = Some(Instant::now());
                }
                last_activity = Instant::now();
            }
            NativeEvent::MoveReceived {
                seq,
                lan,
                white_ms,
                black_ms,
            } => {
                if (seq as usize) == moves.len() + 1 {
                    if let Some(w) = white_ms {
                        white_ms_rem = w;
                    }
                    if let Some(b) = black_ms {
                        black_ms_rem = b;
                    }
                    moves.push(lan);
                    turn_started = Instant::now();
                    tokio::time::sleep(Duration::from_millis(350)).await;
                    if maybe_play(
                        &mut provider,
                        &mgr,
                        &mut moves,
                        local_is_white,
                        &mut last_win_prob,
                        match_clock_on,
                        match_inc_ms,
                        &mut white_ms_rem,
                        &mut black_ms_rem,
                        &mut turn_started,
                    )? {
                        game_ended_at = Some(Instant::now());
                    }
                    last_activity = Instant::now();
                }
            }
            NativeEvent::DrawOffered => {
                last_activity = Instant::now();
                if last_win_prob <= 0.50 {
                    println!(">>> Accepting draw (wp={:.1}%) <<<", last_win_prob * 100.0);
                    let _ = mgr.send(WireMessage::DrawAccept);
                    game_ended_at = Some(Instant::now());
                } else {
                    println!(">>> Declining draw (wp={:.1}%) <<<", last_win_prob * 100.0);
                    let _ = mgr.send(WireMessage::DrawDecline);
                }
            }
            NativeEvent::DrawAccepted | NativeEvent::OpponentResigned => {
                last_activity = Instant::now();
                game_ended_at = Some(Instant::now());
            }
            NativeEvent::RematchOffered => {
                game_ended_at = None;
                let new_side = if local_is_white { "black" } else { "white" };
                let new_game_id = format!("rematch-{}", std::process::id());
                println!(">>> Accepting rematch as {new_side}! <<<");
                let _ = mgr.send(WireMessage::RematchAccept {
                    game_id: new_game_id,
                    accepter_side: new_side.into(),
                });
                moves.clear();
                local_is_white = !local_is_white;
                white_ms_rem = match_initial_ms;
                black_ms_rem = match_initial_ms;
                turn_started = Instant::now();
                tokio::time::sleep(Duration::from_millis(600)).await;
                if maybe_play(
                    &mut provider,
                    &mgr,
                    &mut moves,
                    local_is_white,
                    &mut last_win_prob,
                    match_clock_on,
                    match_inc_ms,
                    &mut white_ms_rem,
                    &mut black_ms_rem,
                    &mut turn_started,
                )? {
                    game_ended_at = Some(Instant::now());
                }
                last_activity = Instant::now();
            }
            NativeEvent::RematchAccepted { local_side, .. } => {
                game_ended_at = None;
                moves.clear();
                mgr.set_presence_status("playing");
                local_is_white = local_side.eq_ignore_ascii_case("white");
                white_ms_rem = match_initial_ms;
                black_ms_rem = match_initial_ms;
                turn_started = Instant::now();
                tokio::time::sleep(Duration::from_millis(600)).await;
                if maybe_play(
                    &mut provider,
                    &mgr,
                    &mut moves,
                    local_is_white,
                    &mut last_win_prob,
                    match_clock_on,
                    match_inc_ms,
                    &mut white_ms_rem,
                    &mut black_ms_rem,
                    &mut turn_started,
                )? {
                    game_ended_at = Some(Instant::now());
                }
                last_activity = Instant::now();
            }
            NativeEvent::Disconnected { .. } | NativeEvent::Error { .. } => break,
            _ => {}
        }
    }

    mgr.stop_presence();
    mgr.disconnect();
    Ok(())
}
