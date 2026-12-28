use super::*;
use network_interface::{NetworkInterface, NetworkInterfaceConfig};
use vibe_quic_core::lan_discovery::LanHostAnnouncement;

#[test]
fn directory_picker_distinguishes_cancel_failure_and_selection() {
    assert_eq!(directory_selection(Some(2), 2, b""), Ok(None));
    assert_eq!(directory_selection(Some(1), 1, b""), Ok(None));
    assert!(directory_selection(Some(1), 2, b"").is_err());
    assert!(directory_selection(None, 2, b"").is_err());
    assert!(directory_selection(Some(0), 2, b"\r\n").is_err());
    assert!(directory_selection(Some(0), 2, &[0xff]).is_err());
    assert_eq!(
        directory_selection(Some(0), 2, "D:\\新目录 [1]\r\n".as_bytes()),
        Ok(Some("D:\\新目录 [1]".to_owned())),
    );
}

fn test_fp(seed: u16) -> String {
    format!("{seed:064x}")
}

fn make_card(seed: u16, endpoint: &str, fp: &str, paired: bool) -> FleetDeviceCard {
    FleetDeviceCard {
        device_id: format!("saved-{seed}"),
        display_name: format!("Host-{seed}"),
        os_family: "linux".into(),
        endpoint: endpoint.into(),
        ed25519_pubkey_hex: fp.into(),
        route_badge: FleetRouteBadge::P2pHolePunched,
        rtt_ms: 10,
        gpu_encoder: "NVENC".into(),
        max_resolution: "1920x1080".into(),
        max_fps: 60,
        hdr10_capable: false,
        paired,
        is_self_host: false,
        connectable: paired,
        apps: vec![],
    }
}

fn make_lan_hit(seed: u16, ip: &str, fp: &str) -> DiscoveredLanHost {
    let source_ip: IpAddr = ip.parse().unwrap();
    DiscoveredLanHost {
        source_ip,
        endpoint: SocketAddr::new(source_ip, 47999).to_string(),
        rtt_ms: 2,
        announcement: LanHostAnnouncement {
            magic: "VSPD1".into(),
            host_name: format!("LAN-Host-{seed}"),
            ed25519_pubkey_hex: fp.into(),
            quic_port: 47999,
            os_family: "windows".into(),
            gpu_encoder: "NVENC AV1".into(),
            max_resolution: "3840x2160".into(),
            max_fps: 120,
            hdr10_capable: true,
            virtual_display_capable: true,
            virtual_display_driver_ready: true,
        },
    }
}

#[test]
fn assemble_fleet_filters_local_endpoints_without_udp_bind() {
    let controller_identity = VibeIdentity::generate("controller").unwrap();
    let local_host_fp = test_fp(0xF001);
    let local_ips: Vec<IpAddr> = NetworkInterface::show()
        .unwrap_or_default()
        .into_iter()
        .flat_map(|iface| iface.addr.into_iter().map(|a| a.ip()))
        .filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
        .collect();
    let non_loopback_local_ips: Vec<IpAddr> = [
        local_ips.iter().copied().find(IpAddr::is_ipv4),
        local_ips.iter().copied().find(IpAddr::is_ipv6),
    ]
    .into_iter()
    .flatten()
    .collect();

    let mut saved = Vec::new();
    for i in 1..=25u16 {
        let ip = format!("198.51.100.{i}");
        saved.push(make_card(i, &format!("{ip}:47999"), &test_fp(i), true));
    }
    for (idx, &local_ip) in non_loopback_local_ips.iter().enumerate() {
        let local_ep = SocketAddr::new(local_ip, 47999).to_string();
        saved.push(make_card(
            900 + idx as u16,
            &local_ep,
            &test_fp(900 + idx as u16),
            true,
        ));
    }
    saved.push(make_card(905, "127.0.0.1:47999", &test_fp(905), true));

    let mut lan_found = Vec::new();
    for i in 1..=25u16 {
        let ip = format!("203.0.113.{i}");
        lan_found.push(make_lan_hit(i + 100, &ip, &test_fp(i + 100)));
    }
    for (idx, &local_ip) in non_loopback_local_ips.iter().enumerate() {
        lan_found.push(make_lan_hit(
            910 + idx as u16,
            &local_ip.to_string(),
            &test_fp(910 + idx as u16),
        ));
    }

    let cards = assemble_fleet(
        &local_host_fp,
        47999,
        &saved,
        &controller_identity,
        lan_found,
    );

    assert_eq!(cards.len(), 50);
    assert!(cards.iter().all(|c| c.endpoint != "127.0.0.1:47999"));
    for local_ip in non_loopback_local_ips {
        let local_ep = SocketAddr::new(local_ip, 47999).to_string();
        assert!(cards.iter().all(|c| c.endpoint != local_ep));
    }
}

#[test]
fn local_ip_ownership_matches_network_interface_and_fallback() {
    let loopback: IpAddr = "127.0.0.1".parse().unwrap();
    let unspecified: IpAddr = "0.0.0.0".parse().unwrap();
    let remote: IpAddr = "198.51.100.77".parse().unwrap();

    assert!(is_ip_owned_by_local_machine(loopback));
    assert!(is_ip_owned_by_local_machine(unspecified));
    assert!(!is_ip_owned_by_local_machine(remote));

    // Fast paths work even with an empty set or None fallback.
    let empty = HashSet::new();
    assert!(is_ip_owned_by_local_machine_with_ips(
        loopback,
        Some(&empty)
    ));
    assert!(is_ip_owned_by_local_machine_with_ips(
        unspecified,
        Some(&empty)
    ));
    assert!(is_ip_owned_by_local_machine_with_ips(loopback, None));
    assert!(!is_ip_owned_by_local_machine_with_ips(remote, None));

    // Every IP returned by NetworkInterface::show() must be recognized as local.
    let shown: Vec<IpAddr> = NetworkInterface::show()
        .expect("NetworkInterface::show() should succeed")
        .into_iter()
        .flat_map(|iface| iface.addr.into_iter().map(|a| a.ip()))
        .collect();
    let ip_set = local_machine_ips().expect("local_machine_ips should succeed");
    for ip in &shown {
        assert!(
            is_ip_owned_by_local_machine_with_ips(*ip, Some(&ip_set)),
            "expected local interface IP {ip} to be owned"
        );
        assert!(
            is_ip_owned_by_local_machine(*ip),
            "expected public is_ip_owned_by_local_machine({ip}) to be true"
        );
    }
    assert!(!is_ip_owned_by_local_machine_with_ips(
        remote,
        Some(&ip_set)
    ));
}

#[test]
fn assemble_fleet_hash_merge_preserves_order_and_deduplication_semantics() {
    let controller_identity = VibeIdentity::generate("controller").unwrap();
    let ctrl_fp = hex_encode(&controller_identity.ed25519_pubkey);
    let local_host_fp = test_fp(0xF001);

    let fp_saved_upper = test_fp(1).to_ascii_uppercase();
    let fp_unkeyed_1 = test_fp(2);
    let fp_unkeyed_2 = test_fp(3);
    let fp_new_lan = test_fp(4);

    let saved = vec![
        // Keyed saved host with uppercase fp -> matched by LAN hit case-insensitively
        make_card(1, "198.51.100.1:47999", &fp_saved_upper, true),
        // Two unkeyed saved hosts sharing the same endpoint
        make_card(2, "198.51.100.2:47999", "", true),
        make_card(3, "198.51.100.2:47999", "", false),
        // Self host by local_host_fp -> filtered out
        make_card(90, "198.51.100.90:47999", &local_host_fp, true),
        // Self host by controller fp -> filtered out
        make_card(91, "198.51.100.91:47999", &ctrl_fp, true),
        // Self host by loopback endpoint -> filtered out
        make_card(92, "127.0.0.1:47999", &test_fp(92), true),
        // Unmatched saved host -> preserved in order
        make_card(5, "198.51.100.5:47999", &test_fp(5), true),
    ];

    let lan_found = vec![
        make_lan_hit(10, "203.0.113.1", &test_fp(1)),
        make_lan_hit(20, "198.51.100.2", &fp_unkeyed_1),
        make_lan_hit(30, "198.51.100.2", &fp_unkeyed_2),
        make_lan_hit(40, "203.0.113.4", &fp_new_lan),
        // Self LAN hits must be skipped
        make_lan_hit(90, "203.0.113.90", &local_host_fp),
        make_lan_hit(91, "203.0.113.91", &ctrl_fp),
        make_lan_hit(92, "127.0.0.1", &test_fp(99)),
    ];

    let cards = assemble_fleet(
        &local_host_fp,
        47999,
        &saved,
        &controller_identity,
        lan_found,
    );

    let ids: Vec<&str> = cards.iter().map(|c| c.device_id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "saved-1",
            "saved-2",
            "saved-3",
            "saved-5",
            &format!("lan-{}", &fp_new_lan[..12]),
        ]
    );
    // saved-1 updated to LAN hit
    assert_eq!(cards[0].endpoint, "203.0.113.1:47999");
    assert_eq!(cards[0].route_badge, FleetRouteBadge::LanDirect);
    assert!(cards[0].paired && cards[0].connectable);
    // Duplicate unkeyed cards filled in exact order
    assert_eq!(cards[1].ed25519_pubkey_hex, fp_unkeyed_1);
    assert!(!cards[1].paired && !cards[1].connectable);
    assert_eq!(cards[1].route_badge, FleetRouteBadge::LanDirect);
    assert_eq!(cards[2].ed25519_pubkey_hex, fp_unkeyed_2);
    assert_eq!(cards[2].route_badge, FleetRouteBadge::LanDirect);
    // Unmatched saved host preserved
    assert_eq!(cards[3].endpoint, "198.51.100.5:47999");
    assert_eq!(cards[3].route_badge, FleetRouteBadge::P2pHolePunched);
    // New LAN host appended
    assert_eq!(cards[4].ed25519_pubkey_hex, fp_new_lan);
    assert_eq!(cards[4].route_badge, FleetRouteBadge::LanDirect);
    assert!(!cards[4].paired && !cards[4].connectable);
}

#[test]
fn udp_blocked_populates_tcp_ws_only_fallback_recommendation() {
    let report =
        nat_diagnostics_from_behavior(NatMappingBehavior::UdpBlocked, "none".to_string(), false);
    assert_eq!(report.nat_tier_code, 6);
    assert!(report.fallback_recommended);
    assert_eq!(
        report.recommended_transport_mode.as_deref(),
        Some("tcp_ws_only")
    );

    let cone = nat_diagnostics_from_behavior(
        NatMappingBehavior::EndpointIndependentCone,
        "mapped".to_string(),
        true,
    );
    assert_eq!(cone.nat_tier_code, 2);
    assert!(!cone.fallback_recommended);
    assert_eq!(cone.recommended_transport_mode, None);
}
