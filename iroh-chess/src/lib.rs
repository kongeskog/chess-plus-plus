pub mod presence;
pub mod protocol;
pub mod session;

use crate::protocol::{generate_room_code, WireMessage};
use crate::session::ChessP2pManager;
use anyhow::Result;
use iroh::{RelayConfig, RelayMap, RelayMode, RelayUrl};
use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jint, jstring};
use jni::JNIEnv;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::runtime::Runtime;

/// Default Atlify-hosted Iroh relay servers (US West + EU Central).
/// Override with `ATLIFY_RELAYS` (comma-separated HTTPS relay URLs) for testing or custom relays.
pub const ATLIFY_RELAY_URLS: &[&str] = &[
    "https://relay-us-west.atlify.com",
    "https://relay-eu-central.atlify.com",
];

fn build_atlify_relay_mode(custom_urls: Option<Vec<RelayUrl>>, token: Option<&str>) -> RelayMode {
    let urls: Vec<RelayUrl> = match (custom_urls, token) {
        (Some(u), _) if !u.is_empty() => u,
        (_, Some(_)) => ATLIFY_RELAY_URLS
            .iter()
            .map(|u| u.parse::<RelayUrl>().expect("valid built-in Atlify relay URL"))
            .collect(),
        _ => return RelayMode::Default,
    };

    let configs = urls.into_iter().map(|url| {
        let cfg = RelayConfig::new(url, None);
        match token {
            Some(t) => cfg.with_auth_token(t),
            None => cfg,
        }
    });
    RelayMode::Custom(RelayMap::from_iter(configs))
}

/// Returns a `RelayMode::Custom` using the Atlify relay cluster when `ATLIFY_RELAY_TOKEN`
/// is present (at runtime or compile time) or `ATLIFY_RELAYS` is explicitly set.
/// Source builds without a relay token fall back cleanly to `RelayMode::Default`.
pub fn atlify_relay_mode() -> RelayMode {
    let token = std::env::var("ATLIFY_RELAY_TOKEN")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            option_env!("ATLIFY_RELAY_TOKEN")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
        });

    let custom_urls = std::env::var("ATLIFY_RELAYS")
        .ok()
        .map(|raw| {
            raw.split(',')
                .filter_map(|s| s.trim().parse::<RelayUrl>().ok())
                .collect::<Vec<_>>()
        })
        .filter(|v| !v.is_empty());

    build_atlify_relay_mode(custom_urls, token.as_deref())
}

static RUNTIME: OnceLock<Runtime> = OnceLock::new();
static MANAGER: OnceLock<ChessP2pManager> = OnceLock::new();

fn rt() -> &'static Runtime {
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("tokio runtime")
    })
}

fn mgr() -> &'static ChessP2pManager {
    MANAGER.get_or_init(ChessP2pManager::new)
}

fn to_jstring(env: &mut JNIEnv, s: &str) -> jstring {
    env.new_string(s).expect("new_string").into_raw()
}

fn get_str(env: &mut JNIEnv, js: &JString) -> Result<String> {
    Ok(env.get_string(js)?.into())
}

#[no_mangle]
pub extern "system" fn Java_com_mudita_chess_p2p_IrohNativeBridge_nativeInit(
    mut env: JNIEnv,
    _class: JClass,
    key_dir: JString,
) -> jstring {
    let res = (|| -> Result<String> {
        let dir = get_str(&mut env, &key_dir)?;
        mgr().init(&dir)
    })();
    match res {
        Ok(id) => to_jstring(&mut env, &id),
        Err(e) => to_jstring(&mut env, &format!("ERR:{e:#}")),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_mudita_chess_p2p_IrohNativeBridge_nativeGenerateRoomCode(
    mut env: JNIEnv,
    _class: JClass,
) -> jstring {
    to_jstring(&mut env, &generate_room_code())
}

#[no_mangle]
pub extern "system" fn Java_com_mudita_chess_p2p_IrohNativeBridge_nativeHostRoom(
    mut env: JNIEnv,
    _class: JClass,
    code: JString,
    player_name: JString,
    color_pref: JString,
    clock_on: jboolean,
    clock_minutes: jint,
    clock_increment_sec: jint,
) -> jstring {
    let res = (|| -> Result<()> {
        let code = get_str(&mut env, &code)?;
        let name = get_str(&mut env, &player_name)?;
        let color = get_str(&mut env, &color_pref)?;
        mgr().start_host_room(
            rt().handle(),
            code,
            name,
            color,
            clock_on != 0,
            clock_minutes.max(1) as u32,
            clock_increment_sec.max(0) as u32,
        )
    })();
    match res {
        Ok(()) => to_jstring(&mut env, "OK"),
        Err(e) => to_jstring(&mut env, &format!("ERR:{e:#}")),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_mudita_chess_p2p_IrohNativeBridge_nativeJoinRoom(
    mut env: JNIEnv,
    _class: JClass,
    target: JString,
    player_name: JString,
) -> jstring {
    let res = (|| -> Result<()> {
        let target = get_str(&mut env, &target)?;
        let name = get_str(&mut env, &player_name)?;
        mgr().start_join_room(rt().handle(), target, name)
    })();
    match res {
        Ok(()) => to_jstring(&mut env, "OK"),
        Err(e) => to_jstring(&mut env, &format!("ERR:{e:#}")),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_mudita_chess_p2p_IrohNativeBridge_nativeQuickMatch(
    mut env: JNIEnv,
    _class: JClass,
    player_name: JString,
    clock_on: jboolean,
    clock_minutes: jint,
    clock_increment_sec: jint,
) -> jstring {
    let res = (|| -> Result<()> {
        let name = get_str(&mut env, &player_name)?;
        mgr().start_quick_match(
            rt().handle(),
            name,
            clock_on != 0,
            clock_minutes.max(1) as u32,
            clock_increment_sec.max(0) as u32,
        )
    })();
    match res {
        Ok(()) => to_jstring(&mut env, "OK"),
        Err(e) => to_jstring(&mut env, &format!("ERR:{e:#}")),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_mudita_chess_p2p_IrohNativeBridge_nativeSendJson(
    mut env: JNIEnv,
    _class: JClass,
    json: JString,
) -> jstring {
    let res = (|| -> Result<()> {
        let raw = get_str(&mut env, &json)?;
        let msg: WireMessage = serde_json::from_str(&raw)?;
        mgr().send(msg)
    })();
    match res {
        Ok(()) => to_jstring(&mut env, "OK"),
        Err(e) => to_jstring(&mut env, &format!("ERR:{e:#}")),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_mudita_chess_p2p_IrohNativeBridge_nativePollEvent(
    mut env: JNIEnv,
    _class: JClass,
    timeout_ms: jint,
) -> jstring {
    let ms = timeout_ms.clamp(10, 5000) as u64;
    let ev = rt().block_on(mgr().events.poll(Duration::from_millis(ms)));
    match ev {
        Some(event) => {
            let json = serde_json::to_string(&event).unwrap_or_default();
            to_jstring(&mut env, &json)
        }
        None => to_jstring(&mut env, ""),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_mudita_chess_p2p_IrohNativeBridge_nativeDisconnect(
    _env: JNIEnv,
    _class: JClass,
) {
    mgr().disconnect();
}

#[no_mangle]
pub extern "system" fn Java_com_mudita_chess_p2p_IrohNativeBridge_nativeNetworkChange(
    _env: JNIEnv,
    _class: JClass,
) {
    mgr().network_change();
}

#[no_mangle]
pub extern "system" fn Java_com_mudita_chess_p2p_IrohNativeBridge_nativeStartPresence(
    mut env: JNIEnv,
    _class: JClass,
    status: JString,
) -> jstring {
    let res = (|| -> Result<()> {
        let st = get_str(&mut env, &status)?;
        mgr().start_presence(rt().handle(), &st)
    })();
    match res {
        Ok(()) => to_jstring(&mut env, "OK"),
        Err(e) => to_jstring(&mut env, &format!("ERR:{e:#}")),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_mudita_chess_p2p_IrohNativeBridge_nativeSetPresenceStatus(
    mut env: JNIEnv,
    _class: JClass,
    status: JString,
) {
    if let Ok(st) = get_str(&mut env, &status) {
        mgr().set_presence_status(&st);
    }
}

#[no_mangle]
pub extern "system" fn Java_com_mudita_chess_p2p_IrohNativeBridge_nativeStopPresence(
    _env: JNIEnv,
    _class: JClass,
) {
    mgr().stop_presence();
}

#[cfg(test)]
mod tests {
    use crate::protocol::{
        derive_quickmatch_endpoint_id, derive_room_endpoint_id, format_room_code,
        generate_room_code, is_valid_room_code, normalize_room_code, resolve_target_endpoint_id,
        NativeEvent, WireMessage, ALPN,
    };
    use crate::session::{
        connect_direct_for_test, host_handshake, load_or_create_key, run_active_match, EventBus,
        HandshakeOutcome,
    };
    use iroh::endpoint::presets;
    use iroh::Endpoint;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use tokio::sync::oneshot;

    #[test]
    fn room_codes_are_deterministic_and_case_insensitive() {
        let code = generate_room_code();
        assert_eq!(code.len(), 6);
        assert!(is_valid_room_code(&code));
        let formatted = format_room_code(&code);
        assert_eq!(formatted.len(), 7);
        assert_eq!(&formatted[3..4], "-");

        let id1 = derive_room_endpoint_id(&code).unwrap();
        let id2 = derive_room_endpoint_id(&formatted.to_lowercase()).unwrap();
        assert_eq!(id1, id2);
        assert_eq!(resolve_target_endpoint_id(&formatted).unwrap(), id1);
        assert_eq!(resolve_target_endpoint_id(&id1.to_string()).unwrap(), id1);
        assert_eq!(normalize_room_code(" k7m - 4p2 "), "K7M4P2");
    }

    #[test]
    fn quickmatch_slots_vary_by_bucket_and_slot() {
        let a = derive_quickmatch_endpoint_id(100, 0);
        let b = derive_quickmatch_endpoint_id(100, 1);
        let c = derive_quickmatch_endpoint_id(101, 0);
        assert_ne!(a, b);
        assert_ne!(a, c);
        assert_ne!(b, c);
    }

    #[test]
    fn persistent_key_survives_reload() {
        let dir = std::env::temp_dir().join(format!("chesspp-iroh-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let k1 = load_or_create_key(dir.to_str().unwrap()).unwrap();
        let k2 = load_or_create_key(dir.to_str().unwrap()).unwrap();
        assert_eq!(k1.public(), k2.public());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn full_p2p_chess_game_over_iroh_quic() {
        let host_ep = Endpoint::builder(presets::Minimal)
            .alpns(vec![ALPN.to_vec()])
            .bind()
            .await
            .unwrap();
        let join_ep = Endpoint::builder(presets::Minimal)
            .alpns(vec![ALPN.to_vec()])
            .bind()
            .await
            .unwrap();

        let host_addr = host_ep.addr();
        let host_id = host_ep.id().to_string();
        let join_id = join_ep.id().to_string();

        let host_events = EventBus::new();
        let join_events = EventBus::new();
        let host_out = Arc::new(Mutex::new(None));
        let join_out = Arc::new(Mutex::new(None));
        let (host_cancel_tx, host_cancel_rx) = oneshot::channel();
        let (join_cancel_tx, join_cancel_rx) = oneshot::channel();

        let host_events_bg = host_events.clone();
        let host_out_bg = host_out.clone();
        let host_ep_bg = host_ep.clone();
        let host_task = tokio::spawn(async move {
            let inc = host_ep_bg.accept().await.unwrap();
            let conn = inc.await.unwrap();
            let matched = host_handshake(conn, &host_id, "Alice", "white", true, 10, 5)
                .await
                .unwrap();
            run_active_match(matched, host_out_bg, host_events_bg, host_cancel_rx).await;
        });

        let join_events_bg = join_events.clone();
        let join_out_bg = join_out.clone();
        let join_ep_bg = join_ep.clone();
        let join_task = tokio::spawn(async move {
            let HandshakeOutcome::Matched(matched) =
                connect_direct_for_test(&join_ep_bg, host_addr, &join_id, "Bob")
                    .await
                    .unwrap()
            else {
                panic!("expected Matched");
            };
            run_active_match(matched, join_out_bg, join_events_bg, join_cancel_rx).await;
        });

        // Verify both peers receive Matched with opposite colors and clock config.
        let h_ev = host_events.poll(Duration::from_secs(5)).await.unwrap();
        let j_ev = join_events.poll(Duration::from_secs(5)).await.unwrap();
        match h_ev {
            NativeEvent::Matched {
                local_side,
                opponent_name,
                clock_on,
                clock_minutes,
                clock_increment_sec,
                ..
            } => {
                assert_eq!(local_side, "white");
                assert_eq!(opponent_name, "Bob");
                assert!(clock_on);
                assert_eq!(clock_minutes, 10);
                assert_eq!(clock_increment_sec, 5);
            }
            other => panic!("unexpected host event: {other:?}"),
        }
        match j_ev {
            NativeEvent::Matched {
                local_side,
                opponent_name,
                ..
            } => {
                assert_eq!(local_side, "black");
                assert_eq!(opponent_name, "Alice");
            }
            other => panic!("unexpected joiner event: {other:?}"),
        }

        // Alice plays e2e4 -> Bob receives MoveReceived and auto-acks.
        host_out
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .send(WireMessage::Move {
                seq: 1,
                lan: "e2e4".into(),
                white_ms: Some(600_000),
                black_ms: Some(600_000),
            })
            .unwrap();

        let bob_move = join_events.poll(Duration::from_secs(5)).await.unwrap();
        assert_eq!(
            bob_move,
            NativeEvent::MoveReceived {
                seq: 1,
                lan: "e2e4".into(),
                white_ms: Some(600_000),
                black_ms: Some(600_000),
            }
        );

        let alice_ack = host_events.poll(Duration::from_secs(5)).await.unwrap();
        assert_eq!(alice_ack, NativeEvent::MoveAck { seq: 1 });

        // Bob replies e7e5 -> Alice receives it.
        join_out
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .send(WireMessage::Move {
                seq: 2,
                lan: "e7e5".into(),
                white_ms: Some(600_000),
                black_ms: Some(598_000),
            })
            .unwrap();

        let alice_move = host_events.poll(Duration::from_secs(5)).await.unwrap();
        assert_eq!(
            alice_move,
            NativeEvent::MoveReceived {
                seq: 2,
                lan: "e7e5".into(),
                white_ms: Some(600_000),
                black_ms: Some(598_000),
            }
        );
        let _bob_ack = join_events.poll(Duration::from_secs(5)).await.unwrap();

        // Draw offer + accept
        host_out
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .send(WireMessage::DrawOffer)
            .unwrap();
        assert_eq!(
            join_events.poll(Duration::from_secs(5)).await.unwrap(),
            NativeEvent::DrawOffered
        );

        join_out
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .send(WireMessage::DrawAccept)
            .unwrap();
        assert_eq!(
            host_events.poll(Duration::from_secs(5)).await.unwrap(),
            NativeEvent::DrawAccepted
        );

        let _ = host_cancel_tx.send(());
        let _ = join_cancel_tx.send(());
        let _ = host_task.await;
        let _ = join_task.await;
        host_ep.close().await;
        join_ep.close().await;
    }

    #[tokio::test]
    async fn two_nodes_exchange_gossip_presence() {
        let (seen1, seen2) = crate::presence::test_two_node_presence().await.unwrap();
        assert_eq!(seen1, 2);
        assert_eq!(seen2, 2);
    }

    #[test]
    fn atlify_relay_mode_uses_both_regions_with_token_and_falls_back_without() {
        let iroh::RelayMode::Custom(map) =
            crate::build_atlify_relay_mode(None, Some("test-token"))
        else {
            panic!("expected RelayMode::Custom when token is set");
        };
        let urls: Vec<String> = map
            .urls::<Vec<_>>()
            .into_iter()
            .map(|u| u.to_string())
            .collect();
        assert!(urls.iter().any(|u| u.contains("relay-us-west.atlify.com")));
        assert!(urls.iter().any(|u| u.contains("relay-eu-central.atlify.com")));
        assert!(matches!(
            crate::build_atlify_relay_mode(None, None),
            iroh::RelayMode::Default
        ));
    }

    #[tokio::test]
    async fn peer_filter_rejects_ignored_peer_on_host_and_notifies() {
        let host_ep = Endpoint::builder(presets::Minimal)
            .alpns(vec![ALPN.to_vec()])
            .bind()
            .await
            .unwrap();
        let join_ep = Endpoint::builder(presets::Minimal)
            .alpns(vec![ALPN.to_vec()])
            .bind()
            .await
            .unwrap();

        let host_addr = host_ep.addr();
        let host_id = host_ep.id().to_string();
        let join_id = join_ep.id().to_string();

        let filter = crate::session::PeerFilter::new();
        filter.add_ignored(join_id.clone());
        let (hit_tx, mut hit_rx) = tokio::sync::mpsc::unbounded_channel();
        filter.set_on_ignored(hit_tx);

        let host_ep_bg = host_ep.clone();
        let filter_bg = filter.clone();
        let host_task = tokio::spawn(async move {
            let inc = host_ep_bg.accept().await.unwrap();
            let conn = inc.await.unwrap();
            crate::session::host_handshake_with_filter(
                conn,
                &host_id,
                "Pawn 0.94M",
                "random",
                true,
                3,
                0,
                Some(&filter_bg),
            )
            .await
        });

        let join_res = connect_direct_for_test(&join_ep, host_addr, &join_id, "KongeSkog")
            .await
            .unwrap();
        assert!(matches!(join_res, HandshakeOutcome::SlotBusy));
        assert!(host_task.await.unwrap().is_err());
        let notified = tokio::time::timeout(Duration::from_secs(2), hit_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(notified, join_id.to_ascii_lowercase());

        host_ep.close().await;
        join_ep.close().await;
    }
}
