use super::*;
use crate::crypto_pair::VibeIdentity;
use crate::endpoint::VibeQuicServer;
use crate::media_caps::{CODEC_H264, CapabilityExtension, MediaCapabilityCatalog};
use crate::protocol::{PERM_ALL_DEFAULT, StartSessionRequest};

#[test]
fn next_launch_arm_is_explicit_cancelable_and_expires() {
    let log = HostDebug::default();
    let armed = || serde_json::from_str::<Value>(&log.report(false)).unwrap()["armed"] == true;
    assert!(!armed());
    assert!(log.arm_next(true) && armed());
    assert!(log.arm_next(false) && !armed());
    log.control.lock().unwrap().arm_until = Some(Instant::now() - Duration::from_secs(1));
    assert!(!armed());
}

#[test]
fn estimates_are_directional_and_missing_is_not_zero() {
    let mut a = Metrics {
        ip_version: Some(4),
        initial_ttl: Some(128),
        remaining_ttl: Some(55),
        ..Default::default()
    };
    let mut b = Metrics {
        ip_version: Some(4),
        initial_ttl: Some(64),
        remaining_ttl: Some(111),
        ..Default::default()
    };
    assert_eq!(hop_count(&a, &b), Some(17));
    assert_eq!(hop_count(&b, &a), Some(9));
    let mut j = Journal {
        session: 9,
        ..Default::default()
    };
    let req = |seq, a: Metrics| Envelope {
        enabled: true,
        session: 9,
        seq,
        metrics: Some(a),
        utc_ms: 0,
    };
    j.append(&req(1, a.clone()), Some(&b));
    b.remaining_ttl = Some(109);
    j.append(&req(2, a.clone()), Some(&b));
    assert_eq!(j.latest().unwrap()["down_change"], 2);
    j.append(&req(2, a.clone()), None);
    assert_eq!(j.rows.len(), 2);
    b.remaining_ttl = Some(129);
    assert_eq!(hop_count(&a, &b), None);
    a.ip_version = None;
    assert_eq!(hop_count(&b, &a), None);
    for i in 3..300 {
        j.append(&req(i, a.clone()), None);
    }
    assert!(j.export().len() <= HISTORY_BYTES && j.rows.len() <= HISTORY_ROWS);
    assert!(j.latest().unwrap()["controller"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_and_controller_get_independent_bounded_numeric_logs() {
    let server_id = VibeIdentity::generate("private-host-test").unwrap();
    let client_id = VibeIdentity::generate("private-client-test").unwrap();
    let server = VibeQuicServer::bind(
        "127.0.0.1:0".parse().unwrap(),
        server_id.clone(),
        crate::tests::build_test_bootstrap(),
    )
    .unwrap();
    server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);
    let client = Arc::new(
        VibeQuicClient::connect_pinned(server.local_addr(), &client_id, server_id.ed25519_pubkey)
            .await
            .unwrap(),
    );
    let _ = client.network_debug.owner.set(Arc::downgrade(&client));
    let mut caps = MediaCapabilityCatalog::default_desktop_host_catalog();
    caps.extensions.push(CapabilityExtension {
        namespace_uri: URI.into(),
        version: 1,
        critical: false,
        payload: Vec::new(),
    });
    let req = StartSessionRequest {
        app_id: 1,
        codec: CODEC_H264,
        width: 1920,
        height: 1080,
        fps_x100: 6000,
        target_max_bitrate_kbps: 50_000,
        audio_channels: 2,
        client_media_catalog: Some(caps),
        ..Default::default()
    };
    let accepted = client.start_session(&req).await.unwrap();
    assert!(accepted.accepted);
    let output =
        || serde_json::from_str::<Value>(&server.state.network_debug.report(true)).unwrap();
    assert_eq!(output()["available"], true);
    assert_eq!(output()["count"], 0);
    assert!(client.network_debug.output(false).is_none());
    server.set_observability_config(true, 1);
    let mut paired = false;
    for _ in 0..100 {
        let host = output();
        if host["count"].as_u64().unwrap() >= 3 && host["latest"]["controller"].is_object() {
            let log = client.network_debug.output(true).unwrap();
            assert!(
                log.lines()
                    .any(|line| serde_json::from_str::<Value>(line).unwrap() == host["latest"])
            );
            assert!(!log.contains("127.0.0.1") && !log.contains("private-client-test"));
            let sample = &host["latest"];
            println!(
                "paired seq {} hops down {} up {}",
                sample["sample"], sample["down_hops"], sample["up_hops"]
            );
            paired = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert!(paired);
    assert!(
        !server
            .state
            .network_debug
            .set(accepted.session_id.wrapping_add(1), true)
    );
    assert!(
        !client
            .set_observability_config(false, 0, false)
            .await
            .unwrap()
            .wire_timestamps_active
    );
    for _ in 0..60 {
        if client.network_debug.output(false).is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(client.network_debug.output(false).is_none());
    let old = output()["count"].as_u64().unwrap();
    assert!(
        client
            .set_observability_config(true, 1, false)
            .await
            .unwrap()
            .wire_timestamps_active
    );
    for _ in 0..60 {
        if output()["count"].as_u64().unwrap() > old {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(output()["count"].as_u64().unwrap() > old);
    server.set_observability_config(false, 0);
    client.close();
    for _ in 0..60 {
        if output()["available"] == false {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(output()["available"], false);
    assert!(output()["jsonl"].as_str().unwrap().lines().count() >= 3);
    server.shutdown();
}

#[test]
fn p2p_startup_timings_survive_wire_and_do_not_replace_live_route_metrics() {
    let timing = crate::peer_rendezvous::Startup {
        outcome: 1,
        race_us: 118_000,
        prepare_us: None,
        stun_us: Some(23),
        mapped_rpc_us: Some(55_000),
        remote_candidates: Some(1),
        mapping_source: Some(1),
        handshake_us: Some(62_000),
        warmed: true,
        network_retry: false,
    };
    let metrics = Metrics {
        route: 2,
        p2p_startup: Some(timing),
        ..Default::default()
    };
    let decoded = Metrics::decode(metrics.encode_to_vec().as_slice()).unwrap();
    assert_eq!(decoded.p2p_startup, Some(timing));
    let value = serde_json::to_value(decoded).unwrap();
    assert_eq!(value["route"], 2);
    assert_eq!(value["p2p_startup"]["handshake_us"], 62_000);
    assert!(value["p2p_startup"]["prepare_us"].is_null());
    assert!(
        serde_json::to_value(Metrics::default())
            .unwrap()
            .get("p2p_startup")
            .is_none()
    );
}

#[tokio::test]
async fn binding_waiter_requires_response_from_the_expected_server() {
    use crate::net_policy::VspTraversalPolicy;
    use crate::stun_mux::{
        PrflxProbeFilter, StunRateLimiter, encode_stun_binding_response_stack,
        try_handle_inbound_stun_packet,
    };
    let filter = PrflxProbeFilter::new();
    let limiter = StunRateLimiter::new(10);
    let id = [8; 12];
    let endpoint = "127.0.0.1:3478".parse().unwrap();
    let mut rx = filter.register_waiter(id, Some((endpoint, None)));
    let mut data = [0; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
    let mut reply = data;
    let mapped = "127.0.0.1:52435".parse().unwrap();
    let n = encode_stun_binding_response_stack(&id, mapped, None, &mut data);
    let _ = try_handle_inbound_stun_packet(
        &data[..n],
        "127.0.0.1:3479".parse().unwrap(),
        &limiter,
        &filter,
        &mut reply,
    );
    assert!(rx.try_recv().is_err());
    let _ = try_handle_inbound_stun_packet(&data[..n], endpoint, &limiter, &filter, &mut reply);
    assert_eq!(rx.try_recv().unwrap(), mapped);
}

#[test]
fn connect_error_kind_classifies_direct_only_timeout_and_resets_on_take() {
    use crate::ffi_abr::{
        CONNECT_ERR_KIND_DIRECT_ONLY_FAILED, CONNECT_ERR_KIND_NONE, CONNECT_ERR_KIND_OTHER,
        CONNECT_ERR_KIND_PRIVACY_UNAVAILABLE, CONNECT_ERR_KIND_REFUSED_OR_UNREACHABLE,
        CONNECT_ERR_KIND_SECURITY_REJECTED, CONNECT_ERR_KIND_SELF_LOOPBACK,
        CONNECT_ERR_KIND_TIMEOUT, classify_connect_error_kind, set_last_connect_error_kind,
        vibe_take_last_connect_error_kind,
    };
    assert_eq!(classify_connect_error_kind(""), CONNECT_ERR_KIND_NONE);
    assert_eq!(
        classify_connect_error_kind("P2P direct connection unavailable"),
        CONNECT_ERR_KIND_DIRECT_ONLY_FAILED
    );
    assert_eq!(
        classify_connect_error_kind("QUIC handshake timed out after 5s"),
        CONNECT_ERR_KIND_TIMEOUT
    );
    assert_eq!(
        classify_connect_error_kind("UDP socket network unreachable"),
        CONNECT_ERR_KIND_REFUSED_OR_UNREACHABLE
    );
    assert_eq!(
        classify_connect_error_kind("mTLS certificate Ed25519 mismatch"),
        CONNECT_ERR_KIND_SECURITY_REJECTED
    );
    assert_eq!(
        classify_connect_error_kind("self-loopback rejected (-409)"),
        CONNECT_ERR_KIND_SELF_LOOPBACK
    );
    assert_eq!(
        classify_connect_error_kind(crate::protocol::PRIVACY_UNAVAILABLE),
        CONNECT_ERR_KIND_PRIVACY_UNAVAILABLE
    );
    assert_eq!(
        classify_connect_error_kind("unexpected bootstrap failure"),
        CONNECT_ERR_KIND_OTHER
    );

    set_last_connect_error_kind(CONNECT_ERR_KIND_DIRECT_ONLY_FAILED);
    // SAFETY: FFI helper accesses only thread-local Cell<i32>.
    let first = unsafe { vibe_take_last_connect_error_kind() };
    let second = unsafe { vibe_take_last_connect_error_kind() };
    assert_eq!(first, CONNECT_ERR_KIND_DIRECT_ONLY_FAILED);
    assert_eq!(second, CONNECT_ERR_KIND_NONE);
}

#[test]
fn p2p_startup_failed_and_udp_blocked_serialize_cleanly() {
    let failed = crate::peer_rendezvous::Startup {
        outcome: crate::peer_rendezvous::telemetry::FAILED,
        race_us: 1_450_000,
        prepare_us: None,
        stun_us: Some(400_000),
        mapped_rpc_us: None,
        remote_candidates: Some(0),
        mapping_source: Some(0),
        handshake_us: None,
        warmed: false,
        network_retry: false,
    };
    let val = serde_json::to_value(failed).unwrap();
    assert_eq!(val["outcome"], 5);
    assert_eq!(val["mapping_source"], 0);
    assert_eq!(val["stun_us"], 400_000);
    assert!(val["handshake_us"].is_null());
}
