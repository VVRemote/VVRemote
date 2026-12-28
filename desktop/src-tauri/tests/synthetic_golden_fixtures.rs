//! Regression tests with synthetic fleet, URI, WOL, and IPC payloads.

use serde_json::json;
use vibe_desktop_lib::fleet_discovery::{
    build_wake_on_lan_magic_packet, merge_discovered_and_saved_fleet,
    validate_easytier_bootstrap_uris, FleetDeviceCard, FleetRouteBadge,
};
use vibe_desktop_lib::host_ipc_client::HostIpcClient;
use vibe_desktop_lib::ssot_constants::VSP_PERM_RESERVED;
use vibe_desktop_lib::stage_supervisor::{
    StageLaunchRequest, StageLifecyclePhase, StageSupervisor,
};

#[test]
fn multi_nic_fleet_folds_self_host_aliases() {
    let local_fp = "7f4e9c12a8b03561d4e72890ab12cd34ef560123456789abcdef0123456789ab";
    let custom_hosts = vec![
        FleetDeviceCard {
            device_id: "syn-self-wifi".into(),
            display_name: "My-PC (Wi-Fi)".into(),
            os_family: "windows".into(),
            endpoint: "192.168.31.10:47999".into(),
            ed25519_pubkey_hex: local_fp.to_ascii_uppercase(),
            route_badge: FleetRouteBadge::LanDirect,
            rtt_ms: 0,
            gpu_encoder: "NVENC AV1".into(),
            max_resolution: "3840x2160".into(),
            max_fps: 240,
            hdr10_capable: true,
            paired: true,
            is_self_host: false,
            connectable: true,
            apps: vec![],
        },
        FleetDeviceCard {
            device_id: "syn-relay-unpaired".into(),
            display_name: "Cloud-GPU-Relay".into(),
            os_family: "linux".into(),
            endpoint: "198.51.100.200:47999".into(),
            ed25519_pubkey_hex: "11".repeat(32),
            route_badge: FleetRouteBadge::RelayPendingAuth,
            rtt_ms: 48,
            gpu_encoder: "VAAPI HEVC".into(),
            max_resolution: "2560x1440".into(),
            max_fps: 120,
            hdr10_capable: false,
            paired: false,
            is_self_host: false,
            connectable: true,
            apps: vec![],
        },
        FleetDeviceCard {
            device_id: "syn-p2p-paired".into(),
            display_name: "Office-Workstation".into(),
            os_family: "windows".into(),
            endpoint: "203.0.113.99:47999".into(),
            ed25519_pubkey_hex: "22".repeat(32),
            route_badge: FleetRouteBadge::P2pHolePunched,
            rtt_ms: 11,
            gpu_encoder: "NVENC HEVC 4:4:4".into(),
            max_resolution: "3840x2160".into(),
            max_fps: 144,
            hdr10_capable: true,
            paired: true,
            is_self_host: false,
            connectable: false,
            apps: vec![],
        },
    ];

    let merged = merge_discovered_and_saved_fleet(local_fp, "Local-Studio", &custom_hosts);
    let self_folded: Vec<_> = merged.iter().filter(|c| c.is_self_host).collect();
    assert_eq!(self_folded.len(), 2);
    assert!(self_folded
        .iter()
        .all(|c| !c.connectable && c.route_badge == FleetRouteBadge::SelfLocalHost));

    let relay = merged
        .iter()
        .find(|c| c.device_id == "syn-relay-unpaired")
        .unwrap();
    assert!(!relay.connectable);

    let p2p = merged
        .iter()
        .find(|c| c.device_id == "syn-p2p-paired")
        .unwrap();
    assert!(p2p.connectable && !p2p.is_self_host);
}

#[test]
fn easytier_uri_and_wol_validation() {
    let corpus = [
        "tcp://public.easytier.top:11010",
        "wss://mesh.vsp.example.com",
        "https://boot.vsp.example.com:8443",
        "txt://_easytier._udp.example.org",
        "srv://mesh.example.org",
        "udp://198.18.0.10:11010",
        "tcp://localhost:11010",
        "udp://127.0.0.1:11010",
        "udp://[::1]:11010",
        "udp://[::ffff:127.0.0.9]:11010",
        "udp://[64:ff9b::7f00:1]:11010",
        "udp://198.19.254.42:11010",
        "udp://[fd56:5350:0100::99]:11010",
        "gopher://legacy.invalid:70",
        "tcp:// privileged.example.com:22",
        "udp://overflow.example.com:65535",
    ]
    .join("\n");

    let report = validate_easytier_bootstrap_uris(&corpus);
    assert_eq!(report.valid_uris.len(), 6);
    assert!(report
        .valid_uris
        .contains(&"udp://198.18.0.10:11010".to_string()));
    assert_eq!(report.stripped_loopback_or_synthetic.len(), 7);
    assert_eq!(report.rejected_entries.len(), 3);

    for bad_mac in ["", "AA:BB:CC:DD:EE", "GG:11:22:33:44:55", "112233445566"] {
        assert!(build_wake_on_lan_magic_packet(bad_mac).is_err());
    }
}

#[tokio::test]
async fn offline_mutations_are_not_acknowledged_and_loopback_is_blocked() {
    let ipc = HostIpcClient::new("/nonexistent/test-shadow.sock");
    let config = ipc.call_or_shadow("host.get_config", json!({})).await;
    let clients = ipc.call_or_shadow("host.list_clients", json!({})).await;

    // The C++ IPC roundtrip checks clamping and permission masks on a live
    // backend. Without a service the same writes must never appear successful.
    for (method, params) in [
        ("host.save_config", json!({
            "vsp_quic_port": -999,
            "easytier_listener_port": 99999,
            "vsp_vdd_disconnect_grace_sec": 86400
        })),
        ("host.update_client_permissions", json!({
            "ed25519_pubkey_hex": "33".repeat(32),
            "permissions_mask": 0xFFFFu32
        })),
        ("host.update_client_permissions", json!({
            "ed25519_pubkey_hex": "33".repeat(32),
            "permissions_mask": VSP_PERM_RESERVED
        })),
    ] {
        assert!(ipc.call_live_mutation(method, params.clone()).await.is_err());
        let unavailable = ipc.call_or_shadow(method, params).await;
        assert_eq!(unavailable["ipc_connected"], false);
        assert_eq!(unavailable["ok"], false);
        assert!(unavailable["error"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(unavailable.get("permissions_mask").is_none());
        assert!(unavailable.get("vsp_quic_port").is_none());
    }
    assert_eq!(ipc.call_or_shadow("host.get_config", json!({})).await, config);
    assert_eq!(ipc.call_or_shadow("host.list_clients", json!({})).await, clients);

    let sup = StageSupervisor::default();
    let st = sup
        .launch_stage_session(
            StageLaunchRequest {
                target_endpoint: "203.0.113.88:47999".into(),
                client_ed25519_pubkey_hex: "44".repeat(32),
                client_pkcs8_hex: String::new(),
                pinned_server_ed25519_hex: "44".repeat(32),
                app_id: 1,
                width: 3840,
                height: 2160,
                fps_x100: 24000,
                target_max_bitrate_kbps: 120000,
                display_index: 0,
                enable_hdr10: true,
                enable_duplex_mic: true,
                target_supports_vsp1: true,
                easytier_pipe_json: String::new(),
            },
            &"55".repeat(32),
            true,
            || {},
        )
        .await;
    assert_eq!(st.phase, StageLifecyclePhase::SelfLoopbackBlocked);
    assert_eq!(st.last_exit_code, -409);
}

#[tokio::test]
async fn multi_session_concurrent_dry_run_and_keep_workbench_open_policy() {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    let sup = Arc::new(StageSupervisor::new(Some(PathBuf::from(
        "/nonexistent/vv-stage-worker-golden",
    ))));
    let local_fp = "99".repeat(32);
    let host_a = "a1".repeat(32);
    let host_b = "b2".repeat(32);
    let req_for = |ep: &str, key: &str| StageLaunchRequest {
        target_endpoint: ep.into(),
        client_ed25519_pubkey_hex: "cc".repeat(32),
        client_pkcs8_hex: "secret".into(),
        pinned_server_ed25519_hex: key.into(),
        app_id: 1,
        width: 1920,
        height: 1080,
        fps_x100: 6000,
        target_max_bitrate_kbps: 40000,
        display_index: 0,
        enable_hdr10: false,
        enable_duplex_mic: false,
        target_supports_vsp1: true,
        easytier_pipe_json: String::new(),
    };

    let webview_closes = Arc::new(AtomicUsize::new(0));
    let c1 = Arc::clone(&webview_closes);
    let st1 = sup
        .start_stage_session(
            req_for("192.0.2.51:47999", &host_a),
            &local_fp,
            true,
            true,
            move |keep_open| {
                if !keep_open {
                    c1.fetch_add(1, Ordering::SeqCst);
                }
            },
            |_, _| {},
        )
        .await;
    assert_eq!(st1.active_sessions.len(), 1);
    assert_eq!(webview_closes.load(Ordering::SeqCst), 0);

    let st2 = sup
        .start_stage_session(
            req_for("192.0.2.52:47999", &host_b),
            &local_fp,
            true,
            true,
            |_| {},
            |_, _| {},
        )
        .await;
    assert_eq!(st2.active_sessions.len(), 2);

    // Duplicate host launch returns existing session set without adding a 3rd entry.
    let st_dup = sup
        .start_stage_session(
            req_for("192.0.2.51:47999", &host_a),
            &local_fp,
            true,
            true,
            |_| {},
            |_, _| {},
        )
        .await;
    assert_eq!(st_dup.active_sessions.len(), 2);

    // Teardown occurs only when keep_workbench_open is false.
    let c2 = Arc::clone(&webview_closes);
    let host_c = "c3".repeat(32);
    let st3 = sup
        .start_stage_session(
            req_for("192.0.2.53:47999", &host_c),
            &local_fp,
            true,
            false,
            move |keep_open| {
                if !keep_open {
                    c2.fetch_add(1, Ordering::SeqCst);
                }
            },
            |_, _| {},
        )
        .await;
    assert_eq!(st3.active_sessions.len(), 3);
    assert_eq!(webview_closes.load(Ordering::SeqCst), 1);

    assert_eq!(sup.disconnect_session(&host_a).active_sessions.len(), 2);
    assert_eq!(sup.disconnect_session(&host_b).active_sessions.len(), 1);
    assert!(sup.disconnect_session(&host_c).active_sessions.is_empty());
}
