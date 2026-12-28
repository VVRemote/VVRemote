use super::*;
use crate::fleet_discovery::FleetRouteBadge;
use vibe_quic_core::endpoint::{HostBootstrapSnapshot, VibeQuicServer};
use vibe_quic_core::protocol::PERM_ALL_DEFAULT;

#[test]
fn stale_network_results_cannot_repopulate_cleared_caches() {
    let peers = PeerCache::default();
    let nat = crate::SharedNatCache::default();
    let report = crate::fleet_discovery::build_nat_diagnostics_report("");
    let generation = peers.generation();
    peers.invalidate();
    peers.note_easytier_probe(generation, serde_json::json!({"peers": []}));
    peers.remember_nat(generation, &nat, &report);
    assert!(peers.cache.lock().unwrap().et_probe.is_none());
    assert!(nat.lock().unwrap().is_none());
    peers.remember_nat(peers.generation(), &nat, &report);
    assert!(nat.lock().unwrap().is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_paired_peers_can_be_warmed_and_hints_are_one_use() {
    let host = VibeIdentity::generate("server").unwrap();
    let id = VibeIdentity::generate("test").unwrap();
    let boot = HostBootstrapSnapshot {
        server_uuid: "loopback".into(),
        host_name: "offline fixture".into(),
        running_app_id: 7,
        running_app_title: "test".into(),
        active_width: 1280,
        active_height: 720,
        active_fps_x100: 6000,
        applist_etag: String::new(),
        capabilities: Default::default(),
        apps: vec![],
    };
    let listener =
        VibeQuicServer::bind("127.0.0.1:0".parse().unwrap(), host.clone(), boot).unwrap();
    listener.authorize_ed25519_pubkey(id.ed25519_pubkey, PERM_ALL_DEFAULT);
    let mut card = FleetDeviceCard {
        device_id: "controller".into(),
        display_name: "test".into(),
        os_family: "windows".into(),
        endpoint: listener.local_addr().to_string(),
        ed25519_pubkey_hex: host.ed25519_pubkey_hex(),
        route_badge: FleetRouteBadge::LanDirect,
        rtt_ms: 0,
        gpu_encoder: String::new(),
        max_resolution: String::new(),
        max_fps: 60,
        hdr10_capable: false,
        paired: false,
        is_self_host: false,
        connectable: true,
        apps: vec![],
    };
    let cache = Arc::new(PeerCache::default());
    let route = ControllerRoute::System;
    assert!(
        cache
            .prepare(vec![card.clone()], &id, 0, route)
            .await
            .is_empty()
    );
    card.paired = true;
    let proxy = ControllerRoute::Socks5 {
        server: "127.0.0.1:7890".parse().unwrap(),
        bypass_private: true,
    };
    assert!(
        cache
            .prepare(vec![card.clone()], &id, 0, proxy)
            .await
            .is_empty()
    );
    let warmed = cache.prepare(vec![card.clone()], &id, 0, route).await;
    assert!(warmed[&card.device_id] > 0);
    let catalog = cache.catalogs(&[card.clone()], &id, 0, route).await;
    assert_eq!(catalog[&card.device_id].running_app_id, 7);
    assert!(!listener.active_client_ed25519_status().0);
    assert!(
        cache
            .take(&card.ed25519_pubkey_hex, &card.endpoint)
            .is_some()
    );
    assert!(
        cache
            .take(&card.ed25519_pubkey_hex, &card.endpoint)
            .is_none()
    );
    cache.invalidate();
    assert!(
        cache
            .prepare(vec![card.clone()], &id, 0, route)
            .await
            .is_empty()
    );
    assert!(cache.catalogs(&[card], &id, 0, route).await.is_empty());
}

#[test]
fn easytier_and_lan_deduplicate_by_ed25519_with_lan_priority_and_off_lan_failover() {
    use serde_json::json;
    use vibe_quic_core::lan_discovery::LanHostAnnouncement;

    let remote_fp = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";
    let self_fp = "f0e1d2c3b4a5968778695a4b3c2d1e0ff0e1d2c3b4a5968778695a4b3c2d1e0f";
    let ctrl_fp = "11223344556677889900aabbccddeeff11223344556677889900aabbccddeeff";

    let lan_hit = DiscoveredLanHost {
        source_ip: "192.168.1.20".parse().unwrap(),
        endpoint: "192.168.1.20:47999".into(),
        rtt_ms: 1,
        announcement: LanHostAnnouncement {
            magic: "VSPD1".into(),
            host_name: "Studio-PC".into(),
            ed25519_pubkey_hex: remote_fp.into(),
            quic_port: 47999,
            os_family: "windows".into(),
            gpu_encoder: "NVENC AV1".into(),
            max_resolution: "3840x2160".into(),
            max_fps: 120,
            hdr10_capable: true,
            virtual_display_capable: true,
            virtual_display_driver_ready: true,
        },
    };
    let saved_paired = FleetDeviceCard {
        device_id: format!("paired-{}", &remote_fp[..12]),
        display_name: "Studio-PC".into(),
        os_family: "windows".into(),
        endpoint: "192.168.1.20:47999".into(),
        ed25519_pubkey_hex: remote_fp.into(),
        route_badge: FleetRouteBadge::LanDirect,
        rtt_ms: 1,
        gpu_encoder: "NVENC AV1".into(),
        max_resolution: "3840x2160".into(),
        max_fps: 120,
        hdr10_capable: true,
        paired: true,
        is_self_host: false,
        connectable: true,
        apps: vec![],
    };

    let cache = PeerCache::default();
    let mut mac_beacon = lan_hit.clone();
    mac_beacon.announcement.os_family = "macos".into();
    mac_beacon.endpoint = "192.168.1.99:47999".into();
    cache.cache.lock().unwrap().lan = vec![mac_beacon];
    cache.cache.lock().unwrap().scanned_at = Some(Instant::now());
    let mut enrollment = saved_paired.clone();
    cache.apply_discovered_platform(&mut enrollment);
    assert_eq!(enrollment.os_family, "macos");
    assert_eq!(enrollment.endpoint, saved_paired.endpoint);
    enrollment.ed25519_pubkey_hex = "f".repeat(64);
    enrollment.os_family = "unknown".into();
    cache.apply_discovered_platform(&mut enrollment);
    assert_eq!(enrollment.os_family, "unknown");

    let et_probe = json!({
        "ok": true,
        "local_virtual_ipv4": "10.144.0.1",
        "peers": [
            {
                "hostname": "Studio-PC",
                "virtual_ipv4": "10.144.0.2",
                "endpoint": "10.144.0.2:47999",
                "ed25519_pubkey_hex": remote_fp,
                "link_kind": "PunchedP2p",
                "rtt_ms": 18,
                "vsp_reachable": true
            },
            {
                "hostname": "Self-Loopback",
                "virtual_ipv4": "10.144.0.9",
                "endpoint": "10.144.0.9:47999",
                "ed25519_pubkey_hex": self_fp,
                "link_kind": "PunchedP2p",
                "rtt_ms": 1,
                "vsp_reachable": true
            }
        ]
    });

    // 1. Same LAN + EasyTier reachable simultaneously -> 1 card, LAN wins!
    let mut on_lan_cards = vec![saved_paired.clone()];
    merge_easytier_probed_peers(
        &mut on_lan_cards,
        &et_probe,
        std::slice::from_ref(&lan_hit),
        self_fp,
        ctrl_fp,
    );
    assert_eq!(on_lan_cards.len(), 1);
    assert_eq!(on_lan_cards[0].endpoint, "192.168.1.20:47999");
    assert_eq!(on_lan_cards[0].route_badge, FleetRouteBadge::LanDirect);
    assert!(on_lan_cards[0].paired && on_lan_cards[0].connectable);

    // 2. Off-LAN (`live_lan` empty) + EasyTier reachable -> 1 card, fails over to EasyTier IP!
    let mut off_lan_cards = vec![saved_paired];
    let ep_map = merge_easytier_probed_peers(&mut off_lan_cards, &et_probe, &[], self_fp, ctrl_fp);
    assert_eq!(off_lan_cards.len(), 1);
    assert_eq!(off_lan_cards[0].endpoint, "10.144.0.2:47999");
    assert_eq!(off_lan_cards[0].rtt_ms, 18);
    assert_eq!(
        off_lan_cards[0].route_badge,
        FleetRouteBadge::P2pHolePunched
    );
    assert!(off_lan_cards[0].paired && off_lan_cards[0].connectable);
    assert_eq!(
        ep_map.get("10.144.0.2:47999").map(String::as_str),
        Some(remote_fp)
    );

    // A reassigned virtual IP is not proof that two PCs share an identity.
    let mut changed = et_probe.clone();
    changed["peers"][0]["ed25519_pubkey_hex"] = json!("ab".repeat(32));
    merge_easytier_probed_peers(&mut off_lan_cards, &changed, &[], self_fp, ctrl_fp);
    assert_eq!(off_lan_cards.len(), 2);
    assert!(off_lan_cards[0].paired && !off_lan_cards[1].paired);
    let peers = PeerCache::default();
    peers.note_easytier_probe(0, et_probe);
    peers.cache.lock().unwrap().et_endpoint_keys = ep_map;
    assert!(
        peers
            .resolve_known_pubkey_by_endpoint("10.144.0.2:47999")
            .is_some()
    );
    peers.note_easytier_probe(0, changed);
    assert!(
        peers
            .resolve_known_pubkey_by_endpoint("10.144.0.2:47999")
            .is_none()
    );
    peers.invalidate();
    assert!(
        peers
            .resolve_known_pubkey_by_endpoint("10.144.0.2:47999")
            .is_none()
    );
}
