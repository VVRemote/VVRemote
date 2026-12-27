use super::*;
use serde_json::json;
use vibe_quic_core::lan_discovery::LanHostAnnouncement;

fn synthetic_fp(seed: usize) -> String {
    format!("{seed:064x}")
}

fn build_synthetic_fleet_inputs(
    n: usize,
) -> (
    Vec<FleetDeviceCard>,
    Vec<DiscoveredLanHost>,
    serde_json::Value,
) {
    let mut saved = Vec::with_capacity(n);
    let mut lan = Vec::with_capacity(n);
    let mut et_peers = Vec::with_capacity(n);

    for i in 0..n {
        let octet3 = (i / 200) + 1;
        let octet4 = (i % 200) + 1;
        let saved_ip = format!("198.51.{octet3}.{octet4}");
        let saved_ep = format!("{saved_ip}:47999");
        // Mix keyed and unkeyed saved cards
        let fp = if i % 5 == 0 {
            String::new()
        } else {
            synthetic_fp(i + 1)
        };
        saved.push(FleetDeviceCard {
            device_id: format!("saved-{i}"),
            display_name: if i % 5 == 0 {
                saved_ep.clone()
            } else {
                format!("Saved-{i}")
            },
            os_family: "windows".into(),
            endpoint: saved_ep,
            ed25519_pubkey_hex: fp,
            route_badge: FleetRouteBadge::P2pHolePunched,
            rtt_ms: 15,
            gpu_encoder: "NVENC".into(),
            max_resolution: "3840x2160".into(),
            max_fps: 120,
            hdr10_capable: true,
            paired: true,
            is_self_host: false,
            connectable: true,
            apps: vec![],
        });

        // Half of LAN hits overlap saved hosts, half are newly discovered LAN hosts
        let lan_seed = if i < n / 2 { i + 1 } else { n + i + 1 };
        let lan_ip = format!("203.0.{}.{}", (i / 200) + 10, (i % 200) + 1);
        lan.push(DiscoveredLanHost {
            source_ip: lan_ip.parse().unwrap(),
            endpoint: format!("{lan_ip}:47999"),
            rtt_ms: 2,
            announcement: LanHostAnnouncement {
                magic: "VSPD1".into(),
                host_name: format!("Lan-{lan_seed}"),
                ed25519_pubkey_hex: synthetic_fp(lan_seed),
                quic_port: 47999,
                os_family: "linux".into(),
                gpu_encoder: "VAAPI".into(),
                max_resolution: "2560x1440".into(),
                max_fps: 60,
                hdr10_capable: false,
                virtual_display_capable: false,
                virtual_display_driver_ready: false,
            },
        });

        // Mix overlapping saved, overlapping LAN, and EasyTier-only peers
        let et_seed = if i < n / 3 {
            i + 1
        } else if i < (2 * n) / 3 {
            n + i + 1
        } else {
            2 * n + i + 1
        };
        let et_ip = format!("10.144.{}.{}", (i / 200) + 1, (i % 200) + 1);
        et_peers.push(json!({
            "hostname": format!("Mesh-{et_seed}"),
            "virtual_ipv4": et_ip,
            "endpoint": format!("{et_ip}:47999"),
            "ed25519_pubkey_hex": synthetic_fp(et_seed),
            "route_kind": if i % 2 == 0 { "Direct" } else { "Relay" },
            "rtt_ms": 20 + (i % 30),
            "vsp_reachable": true
        }));
    }

    let et_probe = json!({
        "ok": true,
        "local_virtual_ipv4": "10.144.250.1",
        "peers": et_peers
    });
    (saved, lan, et_probe)
}

#[test]
fn benchmark_peer_cache_fleet_scaling() {
    let identity = VibeIdentity::generate("bench-controller").unwrap();
    let local_fp = synthetic_fp(0xDEAD);

    for &size in &[10usize, 50, 200] {
        let (saved, lan, et_probe) = build_synthetic_fleet_inputs(size);
        let cache = PeerCache::default();
        cache.note_host(&local_fp, 47999);
        {
            let mut inner = cache.cache.lock().unwrap();
            inner.lan = lan;
            inner.scanned_at = Some(Instant::now());
            inner.et_probe = Some((Instant::now(), et_probe));
        }

        // Warmup
        let warm = cache.fleet(&saved, &identity);
        assert!(!warm.is_empty());

        let iters = 20u32;
        let start = Instant::now();
        let mut last_len = 0;
        for _ in 0..iters {
            let cards = cache.fleet(&saved, &identity);
            last_len = cards.len();
        }
        let elapsed = start.elapsed();
        let avg_us = elapsed.as_secs_f64() * 1_000_000.0 / f64::from(iters);
        println!(
            "fleet_bench size=(S={size}, L={size}, E={size}) cards={last_len} iters={iters} avg_us={avg_us:.1}"
        );
    }
}

#[test]
fn fleet_with_empty_local_key_reads_persisted_fallback_at_most_once() {
    let identity = VibeIdentity::generate("cold-cache-controller").unwrap();
    let cache = PeerCache::default();
    let et_probe = json!({
        "ok": true,
        "local_virtual_ipv4": "10.144.0.1",
        "peers": [
            {
                "hostname": "Mesh-Peer",
                "virtual_ipv4": "10.144.0.2",
                "endpoint": "10.144.0.2:47999",
                "ed25519_pubkey_hex": synthetic_fp(42),
                "route_kind": "Direct",
                "rtt_ms": 12,
                "vsp_reachable": true
            }
        ]
    });
    cache.note_easytier_probe(0, et_probe);

    // Cold cache (empty local key): fallback must run at most once per PeerCache::fleet call.
    crate::controller_net::reset_persisted_local_host_pubkey_fallback_calls();
    let cards = cache.fleet(&[], &identity);
    assert_eq!(cards.len(), 1);
    assert_eq!(
        crate::controller_net::persisted_local_host_pubkey_fallback_calls(),
        1
    );

    // Warm cache (valid 64-hex local key): fallback must not run at all.
    cache.note_host(&synthetic_fp(0xBEEF), 47999);
    crate::controller_net::reset_persisted_local_host_pubkey_fallback_calls();
    let cards = cache.fleet(&[], &identity);
    assert_eq!(cards.len(), 1);
    assert_eq!(
        crate::controller_net::persisted_local_host_pubkey_fallback_calls(),
        0
    );
}

#[test]
fn merge_easytier_probed_peers_preserves_order_tombstones_and_endpoint_keys() {
    let self_fp = synthetic_fp(0xF001);
    let ctrl_fp = synthetic_fp(0xF002);
    let fp_paired = synthetic_fp(10);
    let fp_unkeyed_match = synthetic_fp(20);
    let fp_new_mesh = synthetic_fp(30);

    let make_card = |id: &str, name: &str, ep: &str, fp: &str, paired: bool| FleetDeviceCard {
        device_id: id.into(),
        display_name: name.into(),
        os_family: "windows".into(),
        endpoint: ep.into(),
        ed25519_pubkey_hex: fp.into(),
        route_badge: FleetRouteBadge::LanDirect,
        rtt_ms: 5,
        gpu_encoder: "NVENC".into(),
        max_resolution: "3840x2160".into(),
        max_fps: 120,
        hdr10_capable: true,
        paired,
        is_self_host: false,
        connectable: paired,
        apps: vec![],
    };

    let mut cards = vec![
        // Paired card that fails over to EasyTier IP 10.144.0.10:47999
        make_card(
            "paired-10",
            "Workstation",
            "192.168.1.10:47999",
            &fp_paired,
            true,
        ),
        // Two unkeyed duplicates sharing endpoint 10.144.0.20:47999 (first unnamed, second duplicate)
        make_card(
            "unkeyed-20a",
            "10.144.0.20:47999",
            "10.144.0.20:47999",
            "",
            false,
        ),
        make_card("unkeyed-20b", "Dup-20", "10.144.0.20:47999", "", false),
        // Unkeyed duplicate at paired-10's EasyTier endpoint -> must be tombstoned when paired-10 updates
        make_card("unkeyed-10-dup", "Dup-10", "10.144.0.10:47999", "", false),
        // Keyed card live on LAN -> LAN must win
        make_card(
            "lan-40",
            "Studio",
            "192.168.1.40:47999",
            &synthetic_fp(40),
            true,
        ),
    ];

    let live_lan = vec![DiscoveredLanHost {
        source_ip: "192.168.1.40".parse().unwrap(),
        endpoint: "192.168.1.40:47999".into(),
        rtt_ms: 1,
        announcement: LanHostAnnouncement {
            magic: "VSPD1".into(),
            host_name: "Studio".into(),
            ed25519_pubkey_hex: synthetic_fp(40),
            quic_port: 47999,
            os_family: "windows".into(),
            gpu_encoder: "NVENC".into(),
            max_resolution: "3840x2160".into(),
            max_fps: 120,
            hdr10_capable: true,
            virtual_display_capable: true,
            virtual_display_driver_ready: true,
        },
    }];

    let et_probe = json!({
        "ok": true,
        "local_virtual_ipv4": "10.144.0.1",
        "peers": [
            {
                "hostname": "Workstation-ET",
                "virtual_ipv4": "10.144.0.10",
                "endpoint": "10.144.0.10:47999",
                "ed25519_pubkey_hex": fp_paired,
                "route_kind": "Direct",
                "rtt_ms": 14,
                "vsp_reachable": true
            },
            {
                "hostname": "Named-From-Mesh",
                "virtual_ipv4": "10.144.0.20",
                "endpoint": "10.144.0.20:47999",
                "ed25519_pubkey_hex": fp_unkeyed_match,
                "route_kind": "Relay",
                "rtt_ms": 42,
                "vsp_reachable": true
            },
            {
                "hostname": "Studio-ET",
                "virtual_ipv4": "10.144.0.40",
                "endpoint": "10.144.0.40:47999",
                "ed25519_pubkey_hex": synthetic_fp(40),
                "route_kind": "Direct",
                "rtt_ms": 9,
                "vsp_reachable": true
            },
            {
                "hostname": "New-Mesh",
                "virtual_ipv4": "10.144.0.30",
                "endpoint": "10.144.0.30:47999",
                "ed25519_pubkey_hex": fp_new_mesh,
                "route_kind": "Direct",
                "rtt_ms": 22,
                "vsp_reachable": true
            },
            {
                "hostname": "Unkeyed-Update-To-Paired",
                "virtual_ipv4": "10.144.0.10",
                "endpoint": "10.144.0.10:47999",
                "ed25519_pubkey_hex": "",
                "route_kind": "Relay",
                "rtt_ms": 33,
                "vsp_reachable": true
            },
            {
                "hostname": "Local-Self-VIP",
                "virtual_ipv4": "10.144.0.1",
                "endpoint": "10.144.0.1:47999",
                "ed25519_pubkey_hex": synthetic_fp(99),
                "route_kind": "Direct",
                "rtt_ms": 1,
                "vsp_reachable": true
            },
            {
                "hostname": "Local-Self-FP",
                "virtual_ipv4": "10.144.0.99",
                "endpoint": "10.144.0.99:47999",
                "ed25519_pubkey_hex": self_fp,
                "route_kind": "Direct",
                "rtt_ms": 1,
                "vsp_reachable": true
            }
        ]
    });

    let ep_map = merge_easytier_probed_peers(&mut cards, &et_probe, &live_lan, &self_fp, &ctrl_fp);

    let ids: Vec<&str> = cards.iter().map(|c| c.device_id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "paired-10",
            "unkeyed-20a",
            "lan-40",
            &format!("et-{}", &fp_new_mesh[..12]),
        ]
    );
    // paired-10 failed over to 10.144.0.10:47999, then matched by the unkeyed peer at 10.144.0.10:47999
    assert_eq!(cards[0].endpoint, "10.144.0.10:47999");
    assert_eq!(cards[0].rtt_ms, 33);
    assert_eq!(cards[0].route_badge, FleetRouteBadge::RelayPendingAuth);
    assert!(cards[0].paired && cards[0].connectable);
    // unkeyed-20a was unnamed -> renamed to Named-From-Mesh, keyed, and unkeyed-20b tombstoned
    assert_eq!(cards[1].display_name, "Named-From-Mesh");
    assert_eq!(cards[1].ed25519_pubkey_hex, fp_unkeyed_match);
    assert_eq!(cards[1].route_badge, FleetRouteBadge::RelayPendingAuth);
    // lan-40 stayed on LAN
    assert_eq!(cards[2].endpoint, "192.168.1.40:47999");
    assert_eq!(cards[2].route_badge, FleetRouteBadge::LanDirect);
    // et_endpoint_keys recorded all valid non-self peers
    assert_eq!(
        ep_map.get("10.144.0.10:47999").map(String::as_str),
        Some(fp_paired.as_str())
    );
    assert_eq!(
        ep_map.get("10.144.0.20:47999").map(String::as_str),
        Some(fp_unkeyed_match.as_str())
    );
    assert_eq!(
        ep_map.get("10.144.0.30:47999").map(String::as_str),
        Some(fp_new_mesh.as_str())
    );
    assert!(!ep_map.contains_key("10.144.0.1:47999"));
    assert!(!ep_map.contains_key("10.144.0.99:47999"));
}
