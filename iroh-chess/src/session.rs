use crate::presence::{start_presence_mesh, PresenceHandle};
use crate::protocol::{
    current_quickmatch_bucket, derive_quickmatch_endpoint_id, derive_quickmatch_secret_key,
    derive_room_secret_key, format_room_code, read_frame, resolve_target_endpoint_id,
    sanitize_name, write_frame, NativeEvent, WireMessage, ALPN, PROTOCOL_VERSION,
    QUICKMATCH_SLOTS, QUICKMATCH_WINDOW_SECS,
};
use anyhow::{anyhow, Context, Result};
use iroh::endpoint::{presets, Connection, RecvStream, SendStream};
#[cfg(test)]
use iroh::EndpointAddr;
use iroh::{Endpoint, EndpointId, SecretKey};
use rand::seq::SliceRandom;
use rand::Rng;
use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::{mpsc, oneshot, Notify};

fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn generate_game_id() -> String {
    let mut bytes = [0u8; 16];
    rand::thread_rng().fill(&mut bytes);
    let mut s = String::with_capacity(32);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn flip_side(side: &str) -> String {
    if side.eq_ignore_ascii_case("white") {
        "black".to_string()
    } else {
        "white".to_string()
    }
}

fn resolve_host_side(pref: &str) -> String {
    match pref.trim().to_ascii_lowercase().as_str() {
        "white" => "white".to_string(),
        "black" => "black".to_string(),
        _ => {
            if rand::thread_rng().gen_bool(0.5) {
                "white".to_string()
            } else {
                "black".to_string()
            }
        }
    }
}

/// Loads or generates the persistent 32-byte Ed25519 key in `key_dir/iroh_node.key`.
pub fn load_or_create_key(key_dir: &str) -> Result<SecretKey> {
    let dir = PathBuf::from(key_dir);
    fs::create_dir_all(&dir)?;
    let path = dir.join("iroh_node.key");
    if path.exists() {
        let bytes = fs::read(&path)?;
        if bytes.len() == 32 {
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&bytes);
            return Ok(SecretKey::from_bytes(&arr));
        }
    }
    let key = SecretKey::generate();
    fs::write(&path, key.to_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(key)
}

#[derive(Clone)]
pub struct EventBus {
    queue: Arc<Mutex<VecDeque<NativeEvent>>>,
    notify: Arc<Notify>,
}

impl EventBus {
    pub fn new() -> Self {
        Self {
            queue: Arc::new(Mutex::new(VecDeque::new())),
            notify: Arc::new(Notify::new()),
        }
    }

    pub fn push(&self, ev: NativeEvent) {
        {
            let mut q = self.queue.lock().unwrap();
            if q.len() >= 256 {
                q.pop_front();
            }
            q.push_back(ev);
        }
        self.notify.notify_one();
    }

    pub fn clear(&self) {
        self.queue.lock().unwrap().clear();
    }

    pub async fn poll(&self, timeout: Duration) -> Option<NativeEvent> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let notified = self.notify.notified();
            {
                let mut q = self.queue.lock().unwrap();
                if let Some(ev) = q.pop_front() {
                    return Some(ev);
                }
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return None;
            }
            if tokio::time::timeout(remaining, notified).await.is_err() {
                return self.queue.lock().unwrap().pop_front();
            }
        }
    }
}

struct ActiveSession {
    cancel: Option<oneshot::Sender<()>>,
    outbound: Arc<Mutex<Option<mpsc::UnboundedSender<WireMessage>>>>,
    endpoints: Arc<Mutex<Vec<Endpoint>>>,
}

impl ActiveSession {
    fn stop(&mut self) {
        if let Some(tx) = self.outbound.lock().unwrap().take() {
            let _ = tx.send(WireMessage::Leave);
        }
        if let Some(cancel) = self.cancel.take() {
            let _ = cancel.send(());
        }
    }

    fn send(&self, msg: WireMessage) -> Result<()> {
        let guard = self.outbound.lock().unwrap();
        let tx = guard
            .as_ref()
            .ok_or_else(|| anyhow!("no active online match"))?;
        tx.send(msg).map_err(|_| anyhow!("match channel closed"))
    }
}

#[derive(Clone, Default)]
pub struct PeerFilter {
    ignored: Arc<Mutex<HashSet<String>>>,
    on_ignored: Arc<Mutex<Option<mpsc::UnboundedSender<String>>>>,
}

impl PeerFilter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_ignored(&self, peers: impl IntoIterator<Item = String>) {
        let mut g = self.ignored.lock().unwrap();
        g.clear();
        g.extend(peers.into_iter().map(|p| p.trim().to_ascii_lowercase()));
    }

    pub fn add_ignored(&self, peer_id: String) {
        let clean = peer_id.trim().to_ascii_lowercase();
        if !clean.is_empty() {
            self.ignored.lock().unwrap().insert(clean);
        }
    }

    pub fn remove_ignored(&self, peer_id: &str) {
        let clean = peer_id.trim().to_ascii_lowercase();
        self.ignored.lock().unwrap().remove(&clean);
    }

    pub fn set_on_ignored(&self, tx: mpsc::UnboundedSender<String>) {
        *self.on_ignored.lock().unwrap() = Some(tx);
    }

    pub fn is_ignored(&self, peer_id: &str) -> bool {
        let clean = peer_id.trim().to_ascii_lowercase();
        self.ignored.lock().unwrap().contains(&clean)
    }

    pub fn check_and_notify(&self, peer_id: &str) -> bool {
        let clean = peer_id.trim().to_ascii_lowercase();
        if !self.ignored.lock().unwrap().contains(&clean) {
            return false;
        }
        if let Some(ref tx) = *self.on_ignored.lock().unwrap() {
            let _ = tx.send(clean);
        }
        true
    }
}

pub struct ChessP2pManager {
    secret_key: Mutex<Option<SecretKey>>,
    session: Mutex<Option<ActiveSession>>,
    presence: Mutex<Option<PresenceHandle>>,
    peer_filter: Mutex<PeerFilter>,
    pub events: EventBus,
}

impl ChessP2pManager {
    pub fn new() -> Self {
        Self {
            secret_key: Mutex::new(None),
            session: Mutex::new(None),
            presence: Mutex::new(None),
            peer_filter: Mutex::new(PeerFilter::new()),
            events: EventBus::new(),
        }
    }

    pub fn set_peer_filter(&self, filter: PeerFilter) {
        *self.peer_filter.lock().unwrap() = filter;
    }

    pub fn start_presence(&self, rt: &tokio::runtime::Handle, status: &str) -> Result<()> {
        let sk = self.persistent_key()?;
        let my_id = sk.public().to_string();
        let mut guard = self.presence.lock().unwrap();
        if let Some(ref handle) = *guard {
            handle.set_status(status);
            return Ok(());
        }
        let handle = start_presence_mesh(rt, my_id, status.to_string(), self.events.clone());
        *guard = Some(handle);
        Ok(())
    }

    pub fn set_presence_status(&self, status: &str) {
        let guard = self.presence.lock().unwrap();
        if let Some(ref handle) = *guard {
            handle.set_status(status);
        }
    }

    pub fn stop_presence(&self) {
        let mut guard = self.presence.lock().unwrap();
        if let Some(mut handle) = guard.take() {
            handle.stop();
        }
    }

    pub fn init(&self, key_dir: &str) -> Result<String> {
        let sk = load_or_create_key(key_dir)?;
        let id = sk.public().to_string();
        *self.secret_key.lock().unwrap() = Some(sk);
        Ok(id)
    }

    fn persistent_key(&self) -> Result<SecretKey> {
        self.secret_key
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| anyhow!("Iroh P2P engine not initialized"))
    }

    pub fn disconnect(&self) {
        let mut guard = self.session.lock().unwrap();
        if let Some(mut active) = guard.take() {
            active.stop();
        }
    }

    pub fn send(&self, msg: WireMessage) -> Result<()> {
        let guard = self.session.lock().unwrap();
        match guard.as_ref() {
            Some(active) => active.send(msg),
            None => Err(anyhow!("no active online match")),
        }
    }

    pub fn network_change(&self) {
        let eps: Vec<Endpoint> = {
            let guard = self.session.lock().unwrap();
            guard
                .as_ref()
                .map(|a| a.endpoints.lock().unwrap().clone())
                .unwrap_or_default()
        };
        for ep in eps {
            // Iroh 1.7 monitors network interfaces internally; touch addr() to wake watchers.
            let _ = ep.addr();
        }
    }

    fn replace_session(
        &self,
        cancel: oneshot::Sender<()>,
        outbound: Arc<Mutex<Option<mpsc::UnboundedSender<WireMessage>>>>,
        endpoints: Arc<Mutex<Vec<Endpoint>>>,
    ) {
        let mut guard = self.session.lock().unwrap();
        if let Some(mut old) = guard.take() {
            old.stop();
        }
        self.events.clear();
        *guard = Some(ActiveSession {
            cancel: Some(cancel),
            outbound,
            endpoints,
        });
    }

    pub fn start_host_room(
        &self,
        rt: &tokio::runtime::Handle,
        code: String,
        player_name: String,
        color_pref: String,
        clock_on: bool,
        clock_minutes: u32,
        clock_increment_sec: u32,
    ) -> Result<()> {
        let persistent_sk = self.persistent_key()?;
        let room_sk = derive_room_secret_key(&code)?;
        let formatted_code = format_room_code(&code);
        let my_id = persistent_sk.public().to_string();
        let my_name = sanitize_name(&player_name);

        let (cancel_tx, mut cancel_rx) = oneshot::channel::<()>();
        let outbound = Arc::new(Mutex::new(None));
        let endpoints = Arc::new(Mutex::new(Vec::new()));
        self.replace_session(cancel_tx, outbound.clone(), endpoints.clone());

        let events = self.events.clone();
        rt.spawn(async move {
            events.push(NativeEvent::Status {
                state: "connecting".into(),
                message: "Connecting to Iroh network...".into(),
            });

            let ep = match Endpoint::builder(presets::N0)
                .relay_mode(crate::atlify_relay_mode())
                .secret_key(room_sk)
                .alpns(vec![ALPN.to_vec()])
                .bind()
                .await
            {
                Ok(ep) => ep,
                Err(e) => {
                    events.push(NativeEvent::Error {
                        message: format!("Could not start Iroh endpoint: {e:#}"),
                    });
                    return;
                }
            };
            endpoints.lock().unwrap().push(ep.clone());

            // Wait for relay/online readiness (capped at 12s so LAN-only or slow networks still proceed).
            tokio::select! {
                _ = &mut cancel_rx => {
                    ep.close().await;
                    return;
                }
                _ = tokio::time::timeout(Duration::from_secs(12), ep.online()) => {}
            }

            events.push(NativeEvent::RoomReady {
                code: formatted_code,
                endpoint_id: ep.id().to_string(),
            });
            events.push(NativeEvent::Status {
                state: "waiting".into(),
                message: "Waiting for opponent...".into(),
            });

            let matched = loop {
                tokio::select! {
                    _ = &mut cancel_rx => {
                        ep.close().await;
                        return;
                    }
                    incoming = ep.accept() => {
                        let Some(incoming) = incoming else {
                            events.push(NativeEvent::Error { message: "Room listener closed".into() });
                            ep.close().await;
                            return;
                        };
                        let Ok(conn) = incoming.await else { continue; };
                        match host_handshake(
                            conn,
                            &my_id,
                            &my_name,
                            &color_pref,
                            clock_on,
                            clock_minutes,
                            clock_increment_sec,
                        ).await {
                            Ok(m) => break m,
                            Err(_) => continue,
                        }
                    }
                }
            };

            run_active_match(matched, outbound, events, cancel_rx).await;
            ep.close().await;
        });

        Ok(())
    }

    pub fn start_join_room(
        &self,
        rt: &tokio::runtime::Handle,
        target: String,
        player_name: String,
    ) -> Result<()> {
        let persistent_sk = self.persistent_key()?;
        let target_id = resolve_target_endpoint_id(&target)?;
        let my_id = persistent_sk.public().to_string();
        let my_name = sanitize_name(&player_name);

        let (cancel_tx, mut cancel_rx) = oneshot::channel::<()>();
        let outbound = Arc::new(Mutex::new(None));
        let endpoints = Arc::new(Mutex::new(Vec::new()));
        self.replace_session(cancel_tx, outbound.clone(), endpoints.clone());

        let events = self.events.clone();
        rt.spawn(async move {
            events.push(NativeEvent::Status {
                state: "connecting".into(),
                message: "Connecting to Iroh network...".into(),
            });

            let ep = match Endpoint::builder(presets::N0)
                .relay_mode(crate::atlify_relay_mode())
                .secret_key(persistent_sk)
                .alpns(vec![ALPN.to_vec()])
                .bind()
                .await
            {
                Ok(ep) => ep,
                Err(e) => {
                    events.push(NativeEvent::Error {
                        message: format!("Could not start Iroh endpoint: {e:#}"),
                    });
                    return;
                }
            };
            endpoints.lock().unwrap().push(ep.clone());

            tokio::select! {
                _ = &mut cancel_rx => {
                    ep.close().await;
                    return;
                }
                _ = tokio::time::timeout(Duration::from_secs(10), ep.online()) => {}
            }

            events.push(NativeEvent::Status {
                state: "joining".into(),
                message: "Finding room...".into(),
            });

            let deadline = tokio::time::Instant::now() + Duration::from_secs(45);
            let mut last_err = String::from("Room not found or timed out");

            let matched = loop {
                if tokio::time::Instant::now() >= deadline {
                    events.push(NativeEvent::Error { message: last_err });
                    ep.close().await;
                    return;
                }
                let connect_fut = tokio::time::timeout(
                    Duration::from_secs(10),
                    ep.connect(target_id, ALPN),
                );
                let conn_res = tokio::select! {
                    _ = &mut cancel_rx => {
                        ep.close().await;
                        return;
                    }
                    res = connect_fut => res,
                };

                match conn_res {
                    Ok(Ok(conn)) => {
                        events.push(NativeEvent::Status {
                            state: "handshaking".into(),
                            message: "Starting match...".into(),
                        });
                        match join_handshake(conn, &my_id, &my_name, false, 10, 0).await {
                            Ok(HandshakeOutcome::Matched(m)) => break m,
                            Ok(HandshakeOutcome::SlotBusy) => {
                                events.push(NativeEvent::Error {
                                    message: "That room is already full".into(),
                                });
                                ep.close().await;
                                return;
                            }
                            Err(e) => {
                                last_err = format!("Handshake failed: {e:#}");
                            }
                        }
                    }
                    Ok(Err(e)) => {
                        last_err = format!("Could not reach room: {e:#}");
                    }
                    Err(_) => {
                        last_err = "Room not found yet".into();
                    }
                }

                tokio::select! {
                    _ = &mut cancel_rx => {
                        ep.close().await;
                        return;
                    }
                    _ = tokio::time::sleep(Duration::from_millis(1500)) => {}
                }
            };

            run_active_match(matched, outbound, events, cancel_rx).await;
            ep.close().await;
        });

        Ok(())
    }

    /// Serverless global Quick Match using deterministic time-bucketed Iroh rendezvous slots.
    /// Probes all slots first, then hosts an open slot while periodically cross-probing other
    /// slots so simultaneous joiners never deadlock.
    pub fn start_quick_match(
        &self,
        rt: &tokio::runtime::Handle,
        player_name: String,
        clock_on: bool,
        clock_minutes: u32,
        clock_increment_sec: u32,
    ) -> Result<()> {
        let persistent_sk = self.persistent_key()?;
        let my_id = persistent_sk.public().to_string();
        let my_name = sanitize_name(&player_name);
        let peer_filter = self.peer_filter.lock().unwrap().clone();

        let (cancel_tx, mut cancel_rx) = oneshot::channel::<()>();
        let outbound = Arc::new(Mutex::new(None));
        let endpoints = Arc::new(Mutex::new(Vec::new()));
        self.replace_session(cancel_tx, outbound.clone(), endpoints.clone());

        let events = self.events.clone();
        rt.spawn(async move {
            events.push(NativeEvent::Status {
                state: "connecting".into(),
                message: "Connecting to Iroh network...".into(),
            });

            let client_ep = match Endpoint::builder(presets::N0)
                .relay_mode(crate::atlify_relay_mode())
                .secret_key(persistent_sk)
                .alpns(vec![ALPN.to_vec()])
                .bind()
                .await
            {
                Ok(ep) => ep,
                Err(e) => {
                    events.push(NativeEvent::Error {
                        message: format!("Could not start Iroh endpoint: {e:#}"),
                    });
                    return;
                }
            };
            endpoints.lock().unwrap().push(client_ep.clone());

            tokio::select! {
                _ = &mut cancel_rx => {
                    client_ep.close().await;
                    return;
                }
                _ = tokio::time::timeout(Duration::from_secs(12), client_ep.online()) => {}
            }

            events.push(NativeEvent::Status {
                state: "searching".into(),
                message: "Searching for opponent...".into(),
            });

            // Phase 1: Probe open slots in the current (and boundary previous) 10-min UTC window.
            let now = unix_secs();
            let bucket = current_quickmatch_bucket(now);
            let mut probe_targets: Vec<EndpointId> = (0..QUICKMATCH_SLOTS)
                .map(|slot| derive_quickmatch_endpoint_id(bucket, slot))
                .collect();
            if now % QUICKMATCH_WINDOW_SECS < 45 && bucket > 0 {
                for slot in 0..QUICKMATCH_SLOTS {
                    probe_targets.push(derive_quickmatch_endpoint_id(bucket - 1, slot));
                }
            }
            probe_targets.shuffle(&mut rand::thread_rng());

            let initial_probe = probe_slots(
                &client_ep,
                &probe_targets,
                &my_id,
                &my_name,
                clock_on,
                clock_minutes,
                clock_increment_sec,
                Duration::from_millis(4500),
                &peer_filter,
            );
            let matched_opt = tokio::select! {
                _ = &mut cancel_rx => {
                    client_ep.close().await;
                    return;
                }
                m = initial_probe => m,
            };

            if let Some(matched) = matched_opt {
                run_active_match(matched, outbound, events, cancel_rx).await;
                client_ep.close().await;
                return;
            }

            // Phase 2: Host one random slot in the current bucket while cross-probing the others.
            let mut active_bucket = current_quickmatch_bucket(unix_secs());
            let mut my_slot: u32 = rand::thread_rng().gen_range(0..QUICKMATCH_SLOTS);
            let mut host_ep = match bind_quickmatch_host(active_bucket, my_slot).await {
                Ok(ep) => ep,
                Err(e) => {
                    events.push(NativeEvent::Error {
                        message: format!("Quick Match host error: {e:#}"),
                    });
                    client_ep.close().await;
                    return;
                }
            };
            endpoints.lock().unwrap().push(host_ep.clone());

            let matched = loop {
                let jitter_ms = rand::thread_rng().gen_range(5000..8500);
                let probe_timer = tokio::time::sleep(Duration::from_millis(jitter_ms));
                tokio::pin!(probe_timer);

                tokio::select! {
                    _ = &mut cancel_rx => {
                        host_ep.close().await;
                        client_ep.close().await;
                        return;
                    }
                    incoming = host_ep.accept() => {
                        let Some(incoming) = incoming else { continue; };
                        let Ok(conn) = incoming.await else { continue; };
                        match host_handshake_with_filter(
                            conn,
                            &my_id,
                            &my_name,
                            "random",
                            clock_on,
                            clock_minutes,
                            clock_increment_sec,
                            Some(&peer_filter),
                        ).await {
                            Ok(m) => break m,
                            Err(_) => continue,
                        }
                    }
                    _ = &mut probe_timer => {
                        let cur_bucket = current_quickmatch_bucket(unix_secs());
                        if cur_bucket != active_bucket {
                            host_ep.close().await;
                            active_bucket = cur_bucket;
                            my_slot = rand::thread_rng().gen_range(0..QUICKMATCH_SLOTS);
                            if let Ok(new_ep) = bind_quickmatch_host(active_bucket, my_slot).await {
                                host_ep = new_ep;
                                endpoints.lock().unwrap().push(host_ep.clone());
                            }
                            continue;
                        }
                        let mut other_targets: Vec<EndpointId> = (0..QUICKMATCH_SLOTS)
                            .filter(|&s| s != my_slot)
                            .map(|s| derive_quickmatch_endpoint_id(active_bucket, s))
                            .collect();
                        other_targets.shuffle(&mut rand::thread_rng());
                        if let Some(m) = probe_slots(
                            &client_ep,
                            &other_targets,
                            &my_id,
                            &my_name,
                            clock_on,
                            clock_minutes,
                            clock_increment_sec,
                            Duration::from_millis(3500),
                            &peer_filter,
                        ).await {
                            break m;
                        }
                    }
                }
            };

            // Keep both endpoints open for whichever connection won until match ends.
            run_active_match(matched, outbound, events, cancel_rx).await;
            host_ep.close().await;
            client_ep.close().await;
        });

        Ok(())
    }
}

async fn bind_quickmatch_host(bucket: u64, slot: u32) -> Result<Endpoint> {
    let sk = derive_quickmatch_secret_key(bucket, slot);
    let ep = Endpoint::builder(presets::N0)
        .relay_mode(crate::atlify_relay_mode())
        .secret_key(sk)
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .context("bind quickmatch slot")?;
    let _ = tokio::time::timeout(Duration::from_secs(8), ep.online()).await;
    Ok(ep)
}

async fn probe_slots(
    client_ep: &Endpoint,
    targets: &[EndpointId],
    my_id: &str,
    my_name: &str,
    clock_on: bool,
    clock_minutes: u32,
    clock_increment_sec: u32,
    per_round_timeout: Duration,
    peer_filter: &PeerFilter,
) -> Option<MatchedSession> {
    let (win_tx, mut win_rx) = mpsc::channel::<MatchedSession>(1);
    let mut handles = Vec::with_capacity(targets.len());

    for &target in targets {
        let ep = client_ep.clone();
        let my_id = my_id.to_string();
        let my_name = my_name.to_string();
        let win_tx = win_tx.clone();
        let filter = peer_filter.clone();
        handles.push(tokio::spawn(async move {
            let Ok(Ok(conn)) = tokio::time::timeout(per_round_timeout, ep.connect(target, ALPN)).await
            else {
                return;
            };
            if let Ok(HandshakeOutcome::Matched(m)) = join_handshake_with_filter(
                conn,
                &my_id,
                &my_name,
                clock_on,
                clock_minutes,
                clock_increment_sec,
                Some(&filter),
            )
            .await
            {
                let _ = win_tx.try_send(m);
            }
        }));
    }
    drop(win_tx);

    let winner = tokio::time::timeout(per_round_timeout + Duration::from_secs(2), win_rx.recv())
        .await
        .ok()
        .flatten();
    for h in handles {
        h.abort();
    }
    winner
}

pub struct MatchedSession {
    pub conn: Connection,
    pub send: SendStream,
    pub recv: RecvStream,
    pub game_id: String,
    pub local_side: String,
    pub opponent_id: String,
    pub opponent_name: String,
    pub is_host: bool,
    pub clock_on: bool,
    pub clock_minutes: u32,
    pub clock_increment_sec: u32,
}

pub enum HandshakeOutcome {
    Matched(MatchedSession),
    SlotBusy,
}

pub async fn host_handshake(
    conn: Connection,
    my_id: &str,
    my_name: &str,
    color_pref: &str,
    clock_on: bool,
    clock_minutes: u32,
    clock_increment_sec: u32,
) -> Result<MatchedSession> {
    host_handshake_with_filter(
        conn,
        my_id,
        my_name,
        color_pref,
        clock_on,
        clock_minutes,
        clock_increment_sec,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn host_handshake_with_filter(
    conn: Connection,
    my_id: &str,
    my_name: &str,
    color_pref: &str,
    clock_on: bool,
    clock_minutes: u32,
    clock_increment_sec: u32,
    peer_filter: Option<&PeerFilter>,
) -> Result<MatchedSession> {
    let (mut send, mut recv) = tokio::time::timeout(Duration::from_secs(8), conn.accept_bi())
        .await
        .context("accept_bi timeout")?
        .context("accept_bi failed")?;

    let req = tokio::time::timeout(Duration::from_secs(8), read_frame(&mut recv))
        .await
        .context("read MatchRequest timeout")?
        .context("read MatchRequest failed")?;

    let (opp_id, opp_name) = match req {
        WireMessage::MatchRequest {
            protocol,
            peer_id,
            name,
            ..
        } => {
            if protocol != PROTOCOL_VERSION {
                return Err(anyhow!("unsupported protocol version {protocol}"));
            }
            if peer_id == my_id {
                let _ = write_frame(&mut send, &WireMessage::SlotBusy).await;
                let _ = send.finish();
                let _ = tokio::time::timeout(Duration::from_millis(150), send.stopped()).await;
                return Err(anyhow!("ignoring self connection"));
            }
            if peer_filter.is_some_and(|f| f.check_and_notify(&peer_id)) {
                let _ = write_frame(&mut send, &WireMessage::SlotBusy).await;
                let _ = send.finish();
                let _ = tokio::time::timeout(Duration::from_millis(150), send.stopped()).await;
                return Err(anyhow!("ignoring filtered peer {peer_id}"));
            }
            (peer_id, sanitize_name(&name))
        }
        _ => return Err(anyhow!("unexpected handshake message")),
    };

    let game_id = generate_game_id();
    let host_side = resolve_host_side(color_pref);
    let hello = WireMessage::Hello {
        protocol: PROTOCOL_VERSION,
        game_id: game_id.clone(),
        peer_id: my_id.to_string(),
        name: my_name.to_string(),
        host_side: host_side.clone(),
        clock_on,
        clock_minutes,
        clock_increment_sec,
    };
    write_frame(&mut send, &hello).await?;

    let ack = tokio::time::timeout(Duration::from_secs(8), read_frame(&mut recv))
        .await
        .context("read HelloAck timeout")?
        .context("read HelloAck failed")?;

    match ack {
        WireMessage::HelloAck {
            game_id: ack_gid, ..
        } if ack_gid == game_id => Ok(MatchedSession {
            conn,
            send,
            recv,
            game_id,
            local_side: host_side,
            opponent_id: opp_id,
            opponent_name: opp_name,
            is_host: true,
            clock_on,
            clock_minutes,
            clock_increment_sec,
        }),
        _ => Err(anyhow!("invalid HelloAck")),
    }
}

pub async fn join_handshake(
    conn: Connection,
    my_id: &str,
    my_name: &str,
    clock_on: bool,
    clock_minutes: u32,
    clock_increment_sec: u32,
) -> Result<HandshakeOutcome> {
    join_handshake_with_filter(
        conn,
        my_id,
        my_name,
        clock_on,
        clock_minutes,
        clock_increment_sec,
        None,
    )
    .await
}

pub async fn join_handshake_with_filter(
    conn: Connection,
    my_id: &str,
    my_name: &str,
    clock_on: bool,
    clock_minutes: u32,
    clock_increment_sec: u32,
    peer_filter: Option<&PeerFilter>,
) -> Result<HandshakeOutcome> {
    let (mut send, mut recv) = tokio::time::timeout(Duration::from_secs(8), conn.open_bi())
        .await
        .context("open_bi timeout")?
        .context("open_bi failed")?;

    let req = WireMessage::MatchRequest {
        protocol: PROTOCOL_VERSION,
        peer_id: my_id.to_string(),
        name: my_name.to_string(),
        clock_on,
        clock_minutes,
        clock_increment_sec,
    };
    write_frame(&mut send, &req).await?;

    let resp = tokio::time::timeout(Duration::from_secs(8), read_frame(&mut recv))
        .await
        .context("read Hello timeout")?
        .context("read Hello failed")?;

    match resp {
        WireMessage::SlotBusy => Ok(HandshakeOutcome::SlotBusy),
        WireMessage::Hello {
            protocol,
            game_id,
            peer_id,
            name,
            host_side,
            clock_on,
            clock_minutes,
            clock_increment_sec,
        } => {
            if protocol != PROTOCOL_VERSION {
                return Err(anyhow!("unsupported protocol version {protocol}"));
            }
            if peer_id == my_id || peer_filter.is_some_and(|f| f.check_and_notify(&peer_id)) {
                return Ok(HandshakeOutcome::SlotBusy);
            }
            let ack = WireMessage::HelloAck {
                protocol: PROTOCOL_VERSION,
                game_id: game_id.clone(),
                peer_id: my_id.to_string(),
                name: my_name.to_string(),
            };
            write_frame(&mut send, &ack).await?;
            Ok(HandshakeOutcome::Matched(MatchedSession {
                conn,
                send,
                recv,
                game_id,
                local_side: flip_side(&host_side),
                opponent_id: peer_id,
                opponent_name: sanitize_name(&name),
                is_host: false,
                clock_on,
                clock_minutes,
                clock_increment_sec,
            }))
        }
        _ => Err(anyhow!("unexpected handshake response")),
    }
}

pub async fn run_active_match(
    session: MatchedSession,
    outbound_slot: Arc<Mutex<Option<mpsc::UnboundedSender<WireMessage>>>>,
    events: EventBus,
    mut cancel_rx: oneshot::Receiver<()>,
) {
    let MatchedSession {
        conn,
        mut send,
        mut recv,
        game_id,
        local_side,
        opponent_id,
        opponent_name,
        is_host,
        clock_on,
        clock_minutes,
        clock_increment_sec,
    } = session;

    let (tx, mut rx) = mpsc::unbounded_channel::<WireMessage>();
    *outbound_slot.lock().unwrap() = Some(tx.clone());

    events.push(NativeEvent::Matched {
        game_id,
        local_side,
        opponent_id,
        opponent_name,
        is_host,
        clock_on,
        clock_minutes,
        clock_increment_sec,
    });

    let mut ping_interval = tokio::time::interval(Duration::from_secs(10));
    ping_interval.tick().await; // consume immediate first tick

    let (reader_done_tx, mut reader_done_rx) = oneshot::channel::<String>();
    let reader_tx = tx.clone();
    let reader_events = events.clone();
    let reader_handle = tokio::spawn(async move {
        let reason = loop {
            match read_frame(&mut recv).await {
                Ok(WireMessage::Move { seq, lan, white_ms, black_ms }) => {
                    let _ = reader_tx.send(WireMessage::MoveAck { seq });
                    reader_events.push(NativeEvent::MoveReceived { seq, lan, white_ms, black_ms });
                }
                Ok(WireMessage::MoveAck { seq }) => {
                    reader_events.push(NativeEvent::MoveAck { seq });
                }
                Ok(WireMessage::DrawOffer) => reader_events.push(NativeEvent::DrawOffered),
                Ok(WireMessage::DrawAccept) => reader_events.push(NativeEvent::DrawAccepted),
                Ok(WireMessage::DrawDecline) => reader_events.push(NativeEvent::DrawDeclined),
                Ok(WireMessage::Resign) => reader_events.push(NativeEvent::OpponentResigned),
                Ok(WireMessage::RematchOffer) => reader_events.push(NativeEvent::RematchOffered),
                Ok(WireMessage::RematchAccept { game_id, accepter_side }) => {
                    reader_events.push(NativeEvent::RematchAccepted {
                        game_id,
                        local_side: flip_side(&accepter_side),
                    });
                }
                Ok(WireMessage::SyncState { game_id, moves, white_ms, black_ms }) => {
                    reader_events.push(NativeEvent::SyncState { game_id, moves, white_ms, black_ms });
                }
                Ok(WireMessage::Ping { ts }) => {
                    let _ = reader_tx.send(WireMessage::Pong { ts });
                }
                Ok(WireMessage::Pong { .. }) => {}
                Ok(WireMessage::Leave) => break "opponent_left".to_string(),
                Ok(_) => {}
                Err(e) => break format!("disconnected: {e}"),
            }
        };
        let _ = reader_done_tx.send(reason);
    });

    let disconnect_reason: String = loop {
        tokio::select! {
            _ = &mut cancel_rx => {
                let _ = write_frame(&mut send, &WireMessage::Leave).await;
                let _ = send.finish();
                break "closed".to_string();
            }
            maybe_out = rx.recv() => {
                let Some(msg) = maybe_out else {
                    break "closed".to_string();
                };
                let is_leave = matches!(msg, WireMessage::Leave);
                if let Err(e) = write_frame(&mut send, &msg).await {
                    break format!("send failed: {e}");
                }
                if is_leave {
                    let _ = send.finish();
                    break "left".to_string();
                }
            }
            _ = ping_interval.tick() => {
                if let Err(e) = write_frame(&mut send, &WireMessage::Ping { ts: unix_secs() }).await {
                    break format!("connection lost: {e}");
                }
            }
            done = &mut reader_done_rx => {
                break done.unwrap_or_else(|_| "disconnected".to_string());
            }
        }
    };

    reader_handle.abort();
    *outbound_slot.lock().unwrap() = None;
    conn.close(0u32.into(), b"bye");
    if disconnect_reason != "closed" && disconnect_reason != "left" {
        events.push(NativeEvent::Disconnected {
            reason: disconnect_reason,
        });
    }
}

/// Helper for direct tests over local Minimal endpoints (no network required).
#[cfg(test)]
pub async fn connect_direct_for_test(
    ep: &Endpoint,
    addr: EndpointAddr,
    my_id: &str,
    my_name: &str,
) -> Result<HandshakeOutcome> {
    let conn = ep.connect(addr, ALPN).await?;
    join_handshake(conn, my_id, my_name, false, 10, 0).await
}
