use crate::protocol::NativeEvent;
use crate::session::EventBus;
#[cfg(test)]
use anyhow::Result;
use bytes::Bytes;
use iroh::endpoint::presets;
use iroh::protocol::Router;
use iroh::{Endpoint, EndpointId, SecretKey};
use iroh_gossip::{Event, Gossip, TopicId};
use n0_future::StreamExt;
use rand::seq::SliceRandom;
use rand::Rng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{mpsc, oneshot};

pub const PRESENCE_SEEDS: u32 = 3;
pub const PRESENCE_WINDOW_SECS: u64 = 1800; // 30-minute rotating seed window
const PEER_TTL: Duration = Duration::from_secs(38);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(12);

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PresenceBeat {
    peer_id: String,
    /// `"lobby"`, `"searching"`, `"playing"`, or `"offline"`
    status: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerPresenceUpdate {
    pub peer_id: String,
    /// `"lobby"`, `"searching"`, `"playing"`, or `"offline"`
    pub status: String,
}

pub struct PresenceObserverHandle {
    cancel_tx: Option<oneshot::Sender<()>>,
}

impl PresenceObserverHandle {
    pub fn stop(&mut self) {
        if let Some(cancel) = self.cancel_tx.take() {
            let _ = cancel.send(());
        }
    }
}

impl Drop for PresenceObserverHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn presence_topic_id() -> TopicId {
    let mut hasher = Sha256::new();
    hasher.update(b"chesspp-presence-topic-v1");
    let digest: [u8; 32] = hasher.finalize().into();
    TopicId::from_bytes(digest)
}

pub fn presence_seed_bucket(unix_secs: u64) -> u64 {
    unix_secs / PRESENCE_WINDOW_SECS
}

pub fn derive_presence_seed_key(bucket: u64, slot: u32) -> SecretKey {
    let mut hasher = Sha256::new();
    hasher.update(b"chesspp-presence-seed-v1:");
    hasher.update(bucket.to_be_bytes());
    hasher.update(slot.to_be_bytes());
    let digest: [u8; 32] = hasher.finalize().into();
    SecretKey::from_bytes(&digest)
}

pub fn derive_presence_seed_id(bucket: u64, slot: u32) -> EndpointId {
    derive_presence_seed_key(bucket, slot).public()
}

fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub struct PresenceHandle {
    status_tx: mpsc::UnboundedSender<String>,
    cancel_tx: Option<oneshot::Sender<()>>,
}

impl PresenceHandle {
    pub fn set_status(&self, status: &str) {
        let _ = self.status_tx.send(status.to_string());
    }

    pub fn stop(&mut self) {
        if let Some(cancel) = self.cancel_tx.take() {
            let _ = cancel.send(());
        }
    }
}

pub fn start_presence_mesh(
    rt: &tokio::runtime::Handle,
    my_peer_id: String,
    initial_status: String,
    events: EventBus,
) -> PresenceHandle {
    let (status_tx, mut status_rx) = mpsc::unbounded_channel::<String>();
    let (cancel_tx, mut cancel_rx) = oneshot::channel::<()>();

    rt.spawn(async move {
        let ep = match Endpoint::builder(presets::N0)
            .relay_mode(crate::atlify_relay_mode())
            .bind()
            .await
        {
            Ok(ep) => ep,
            Err(_) => return,
        };
        let _ = tokio::time::timeout(Duration::from_secs(10), ep.online()).await;

        let gossip = Gossip::builder().spawn(ep.clone());
        let router = Router::builder(ep.clone())
            .accept(iroh_gossip::ALPN, gossip.clone())
            .spawn();

        let topic_id = presence_topic_id();
        let now = unix_secs();
        let bucket = presence_seed_bucket(now);
        let mut seeds: Vec<EndpointId> = (0..PRESENCE_SEEDS)
            .map(|s| derive_presence_seed_id(bucket, s))
            .collect();
        if now % PRESENCE_WINDOW_SECS < 90 && bucket > 0 {
            for s in 0..PRESENCE_SEEDS {
                seeds.push(derive_presence_seed_id(bucket - 1, s));
            }
        }
        seeds.shuffle(&mut rand::thread_rng());

        let Ok(topic) = gossip.subscribe(topic_id, seeds.clone()).await else {
            let _ = router.shutdown().await;
            return;
        };
        let (sender, mut receiver) = topic.split();

        let current_status = Arc::new(Mutex::new(initial_status.clone()));
        let mut peers: HashMap<String, (String, Instant)> = HashMap::new();
        peers.insert(my_peer_id.clone(), (initial_status.clone(), Instant::now()));

        let mut last_emitted: (u32, u32) = (0, 0);
        let emit_counts =
            |peers: &mut HashMap<String, (String, Instant)>, last_emitted: &mut (u32, u32)| {
                let cutoff = Instant::now();
                peers.retain(|id, (_, seen)| {
                    id == &my_peer_id || cutoff.saturating_duration_since(*seen) <= PEER_TTL
                });
                let online = peers.len() as u32;
                let searching = peers.values().filter(|(st, _)| st == "searching").count() as u32;
                if (online, searching) != *last_emitted {
                    *last_emitted = (online, searching);
                    events.push(NativeEvent::Presence { online, searching });
                }
            };

        emit_counts(&mut peers, &mut last_emitted);

        // Broadcast our initial beat immediately.
        let make_beat = |status: &str| -> Bytes {
            let payload = PresenceBeat {
                peer_id: my_peer_id.clone(),
                status: status.to_string(),
            };
            Bytes::from(serde_json::to_vec(&payload).unwrap_or_default())
        };
        let _ = sender.broadcast(make_beat(&initial_status)).await;

        // If we haven't connected to any gossip neighbor within 4.5s, also host one seed slot
        // so the next Chess++ peer opening Online P2P immediately discovers and joins our mesh.
        let mut seed_router: Option<Router> = None;
        let mut seed_bucket: Option<u64> = None;
        let mut has_neighbor = false;
        let seed_promote = tokio::time::sleep(Duration::from_millis(4500));
        tokio::pin!(seed_promote);
        let mut seed_promoted = false;

        let mut hb = tokio::time::interval(HEARTBEAT_INTERVAL);
        hb.tick().await;

        loop {
            tokio::select! {
                _ = &mut cancel_rx => {
                    let _ = sender.broadcast(make_beat("offline")).await;
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    break;
                }
                Some(new_status) = status_rx.recv() => {
                    *current_status.lock().unwrap() = new_status.clone();
                    peers.insert(my_peer_id.clone(), (new_status.clone(), Instant::now()));
                    emit_counts(&mut peers, &mut last_emitted);
                    let _ = sender.broadcast(make_beat(&new_status)).await;
                }
                _ = &mut seed_promote, if !seed_promoted => {
                    seed_promoted = true;
                    if !has_neighbor {
                        let cur_bucket = presence_seed_bucket(unix_secs());
                        if let Some(sr) = spawn_presence_seed(cur_bucket, topic_id, ep.id()).await {
                            seed_router = Some(sr);
                            seed_bucket = Some(cur_bucket);
                        }
                    }
                }
                _ = hb.tick() => {
                    let st = current_status.lock().unwrap().clone();
                    peers.insert(my_peer_id.clone(), (st.clone(), Instant::now()));
                    emit_counts(&mut peers, &mut last_emitted);
                    let _ = sender.broadcast(make_beat(&st)).await;

                    let cur_bucket = presence_seed_bucket(unix_secs());
                    let all_seeds: Vec<EndpointId> = (0..PRESENCE_SEEDS)
                        .map(|s| derive_presence_seed_id(cur_bucket, s))
                        .collect();

                    // Roll over hosted seed across 30-min bucket boundaries, or self-promote if we
                    // became the last peer online after an earlier seed host disconnected.
                    if seed_router.is_some() && seed_bucket != Some(cur_bucket) {
                        if let Some(old) = seed_router.take() {
                            let _ = old.shutdown().await;
                        }
                        if let Some(sr) = spawn_presence_seed(cur_bucket, topic_id, ep.id()).await {
                            seed_router = Some(sr);
                            seed_bucket = Some(cur_bucket);
                        }
                        let _ = sender.join_peers(all_seeds).await;
                    } else if seed_promoted && seed_router.is_none() && peers.len() <= 1 {
                        if let Some(sr) = spawn_presence_seed(cur_bucket, topic_id, ep.id()).await {
                            seed_router = Some(sr);
                            seed_bucket = Some(cur_bucket);
                        }
                        let _ = sender.join_peers(all_seeds).await;
                    } else if !has_neighbor || peers.len() <= 1 {
                        let _ = sender.join_peers(all_seeds).await;
                    }
                }
                ev = receiver.next() => {
                    match ev {
                        Some(Ok(Event::NeighborUp(_))) => {
                            has_neighbor = true;
                            let st = current_status.lock().unwrap().clone();
                            let _ = sender.broadcast(make_beat(&st)).await;
                        }
                        Some(Ok(Event::NeighborDown(_))) => {
                            emit_counts(&mut peers, &mut last_emitted);
                        }
                        Some(Ok(Event::Received(msg))) => {
                            has_neighbor = true;
                            if let Ok(beat) = serde_json::from_slice::<PresenceBeat>(&msg.content) {
                                if beat.peer_id != my_peer_id {
                                    if beat.status == "offline" {
                                        peers.remove(&beat.peer_id);
                                    } else {
                                        peers.insert(beat.peer_id, (beat.status, Instant::now()));
                                    }
                                    emit_counts(&mut peers, &mut last_emitted);
                                }
                            }
                        }
                        Some(Ok(Event::Lagged)) | Some(Ok(_)) => {}
                        Some(Err(_)) | None => break,
                    }
                }
            }
        }

        if let Some(sr) = seed_router {
            let _ = sr.shutdown().await;
        }
        let _ = router.shutdown().await;
    });

    PresenceHandle {
        status_tx,
        cancel_tx: Some(cancel_tx),
    }
}

/// Joins the global Chess++ presence gossip mesh as a silent observer.
/// Never broadcasts a `PresenceBeat` of its own (so it never inflates player counts),
/// while emitting every observed peer's `(peer_id, status)` updates on `updates_tx`.
pub fn start_presence_observer(
    rt: &tokio::runtime::Handle,
    updates_tx: mpsc::UnboundedSender<PeerPresenceUpdate>,
) -> PresenceObserverHandle {
    let (cancel_tx, mut cancel_rx) = oneshot::channel::<()>();

    rt.spawn(async move {
        let ep = match Endpoint::builder(presets::N0)
            .relay_mode(crate::atlify_relay_mode())
            .bind()
            .await
        {
            Ok(ep) => ep,
            Err(_) => return,
        };
        let _ = tokio::time::timeout(Duration::from_secs(10), ep.online()).await;

        let gossip = Gossip::builder().spawn(ep.clone());
        let router = Router::builder(ep.clone())
            .accept(iroh_gossip::ALPN, gossip.clone())
            .spawn();

        let topic_id = presence_topic_id();
        let now = unix_secs();
        let bucket = presence_seed_bucket(now);
        let mut seeds: Vec<EndpointId> = (0..PRESENCE_SEEDS)
            .map(|s| derive_presence_seed_id(bucket, s))
            .collect();
        if now % PRESENCE_WINDOW_SECS < 90 && bucket > 0 {
            for s in 0..PRESENCE_SEEDS {
                seeds.push(derive_presence_seed_id(bucket - 1, s));
            }
        }
        seeds.shuffle(&mut rand::thread_rng());

        let Ok(topic) = gossip.subscribe(topic_id, seeds).await else {
            let _ = router.shutdown().await;
            return;
        };
        let (sender, mut receiver) = topic.split();

        let mut seed_router: Option<Router> = None;
        let mut seed_bucket: Option<u64> = None;
        let mut neighbor_count: usize = 0;
        let seed_promote = tokio::time::sleep(Duration::from_millis(4500));
        tokio::pin!(seed_promote);
        let mut seed_promoted = false;

        let mut hb = tokio::time::interval(HEARTBEAT_INTERVAL);
        hb.tick().await;

        loop {
            tokio::select! {
                _ = &mut cancel_rx => {
                    break;
                }
                _ = &mut seed_promote, if !seed_promoted => {
                    seed_promoted = true;
                    if neighbor_count == 0 {
                        let cur_bucket = presence_seed_bucket(unix_secs());
                        if let Some(sr) = spawn_presence_seed(cur_bucket, topic_id, ep.id()).await {
                            seed_router = Some(sr);
                            seed_bucket = Some(cur_bucket);
                        }
                    }
                }
                _ = hb.tick() => {
                    let cur_bucket = presence_seed_bucket(unix_secs());
                    let all_seeds: Vec<EndpointId> = (0..PRESENCE_SEEDS)
                        .map(|s| derive_presence_seed_id(cur_bucket, s))
                        .collect();

                    if seed_router.is_some() && seed_bucket != Some(cur_bucket) {
                        if let Some(old) = seed_router.take() {
                            let _ = old.shutdown().await;
                        }
                        if let Some(sr) = spawn_presence_seed(cur_bucket, topic_id, ep.id()).await {
                            seed_router = Some(sr);
                            seed_bucket = Some(cur_bucket);
                        }
                        let _ = sender.join_peers(all_seeds).await;
                    } else if seed_promoted && seed_router.is_none() && neighbor_count == 0 {
                        if let Some(sr) = spawn_presence_seed(cur_bucket, topic_id, ep.id()).await {
                            seed_router = Some(sr);
                            seed_bucket = Some(cur_bucket);
                        }
                        let _ = sender.join_peers(all_seeds).await;
                    } else if neighbor_count == 0 {
                        let _ = sender.join_peers(all_seeds).await;
                    }
                }
                ev = receiver.next() => {
                    match ev {
                        Some(Ok(Event::NeighborUp(_))) => {
                            neighbor_count += 1;
                        }
                        Some(Ok(Event::NeighborDown(_))) => {
                            neighbor_count = neighbor_count.saturating_sub(1);
                        }
                        Some(Ok(Event::Received(msg))) => {
                            if let Ok(beat) = serde_json::from_slice::<PresenceBeat>(&msg.content) {
                                if updates_tx
                                    .send(PeerPresenceUpdate {
                                        peer_id: beat.peer_id,
                                        status: beat.status,
                                    })
                                    .is_err()
                                {
                                    break;
                                }
                            }
                        }
                        Some(Ok(Event::Lagged)) | Some(Ok(_)) => {}
                        Some(Err(_)) | None => break,
                    }
                }
            }
        }

        if let Some(sr) = seed_router {
            let _ = sr.shutdown().await;
        }
        let _ = router.shutdown().await;
    });

    PresenceObserverHandle {
        cancel_tx: Some(cancel_tx),
    }
}

async fn spawn_presence_seed(
    bucket: u64,
    topic_id: TopicId,
    main_ep_id: EndpointId,
) -> Option<Router> {
    let slot = rand::thread_rng().gen_range(0..PRESENCE_SEEDS);
    let seed_sk = derive_presence_seed_key(bucket, slot);
    let sep = Endpoint::builder(presets::N0)
        .relay_mode(crate::atlify_relay_mode())
        .secret_key(seed_sk)
        .bind()
        .await
        .ok()?;
    let _ = tokio::time::timeout(Duration::from_secs(6), sep.online()).await;
    let sg = Gossip::builder().spawn(sep.clone());
    let sr = Router::builder(sep.clone())
        .accept(iroh_gossip::ALPN, sg.clone())
        .spawn();
    let mut seed_peers = vec![main_ep_id];
    for s in 0..PRESENCE_SEEDS {
        if s != slot {
            seed_peers.push(derive_presence_seed_id(bucket, s));
        }
    }
    if let Ok(st) = sg.subscribe(topic_id, seed_peers).await {
        let (_ss, mut srx) = st.split();
        tokio::spawn(async move {
            while srx.next().await.is_some() {}
        });
    }
    Some(sr)
}

/// Self-contained test helper verifying two local `iroh-gossip` nodes exchange presence counts.
#[cfg(test)]
pub async fn test_two_node_presence() -> Result<(u32, u32)> {
    let ep1 = Endpoint::builder(presets::Minimal).bind().await?;
    let ep2 = Endpoint::builder(presets::Minimal).bind().await?;
    let g1 = Gossip::builder().spawn(ep1.clone());
    let g2 = Gossip::builder().spawn(ep2.clone());
    let r1 = Router::builder(ep1.clone())
        .accept(iroh_gossip::ALPN, g1.clone())
        .spawn();
    let r2 = Router::builder(ep2.clone())
        .accept(iroh_gossip::ALPN, g2.clone())
        .spawn();

    let topic = presence_topic_id();
    let t1 = g1.subscribe(topic, vec![]).await?;
    let (s1, mut rx1) = t1.split();

    let ep1_addr = ep1.addr();
    let mem = iroh::address_lookup::MemoryLookup::new();
    mem.add_endpoint_info(ep1_addr);
    ep2.address_lookup()?.add(mem);
    let t2 = g2.subscribe_and_join(topic, vec![ep1.id()]).await?;
    let (s2, mut rx2) = t2.split();

    let b1 = Bytes::from(serde_json::to_vec(&PresenceBeat {
        peer_id: "peer-1".into(),
        status: "searching".into(),
    })?);
    let b2 = Bytes::from(serde_json::to_vec(&PresenceBeat {
        peer_id: "peer-2".into(),
        status: "lobby".into(),
    })?);
    s1.broadcast(b1).await?;
    s2.broadcast(b2).await?;

    let mut seen_on_1 = 1u32;
    let mut seen_on_2 = 1u32;
    let _ = tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(Ok(ev)) = rx1.next().await {
            if let Event::Received(m) = ev {
                if let Ok(beat) = serde_json::from_slice::<PresenceBeat>(&m.content) {
                    if beat.peer_id == "peer-2" {
                        seen_on_1 += 1;
                        break;
                    }
                }
            }
        }
    })
    .await;
    let _ = tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(Ok(ev)) = rx2.next().await {
            if let Event::Received(m) = ev {
                if let Ok(beat) = serde_json::from_slice::<PresenceBeat>(&m.content) {
                    if beat.peer_id == "peer-1" {
                        seen_on_2 += 1;
                        break;
                    }
                }
            }
        }
    })
    .await;

    let _ = r1.shutdown().await;
    let _ = r2.shutdown().await;
    Ok((seen_on_1, seen_on_2))
}
