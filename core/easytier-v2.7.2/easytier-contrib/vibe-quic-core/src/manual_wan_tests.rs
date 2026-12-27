use super::*;

#[test]
fn manual_wan_rejects_cgnat_rfc1918_loopback_synthetic_and_non_global_v6() {
    let rejected = [
        "100.64.0.1",
        "100.127.255.254",
        "192.168.1.50",
        "10.0.0.5",
        "172.16.10.2",
        "127.0.0.1",
        "198.19.254.10",
        "fd56:5350:0100::1",
        "fe80::1",
        "fc00::1",
        "::1",
        "2001:db8::1",
    ];
    for ip in rejected {
        let mut st = ManualWanOverrideState::default();
        assert!(st.set(ip, 48001).is_ok(), "literal {ip} parses cleanly");
        assert_eq!(
            st.cached_endpoint(47999),
            None,
            "non-routable address {ip} must never be advertised"
        );
    }
    let mut ok_v4 = ManualWanOverrideState::default();
    assert_eq!(ok_v4.set("1.1.1.1", 48001), Ok(false));
    assert_eq!(
        ok_v4.cached_endpoint(47999),
        Some("1.1.1.1:48001".parse().unwrap())
    );

    let mut ok_v6 = ManualWanOverrideState::default();
    assert_eq!(ok_v6.set("[2606:4700:4700::1111]", 48002), Ok(false));
    assert_eq!(
        ok_v6.cached_endpoint(47999),
        Some("[2606:4700:4700::1111]:48002".parse().unwrap())
    );
}

#[test]
fn manual_wan_ddns_resolves_asymmetric_port_and_refreshes_after_ttl() {
    let slot = Mutex::new(ManualWanOverrideState::default());
    {
        let mut g = slot.lock().unwrap();
        assert_eq!(g.set("home.example.net", 48001), Ok(true));
    }
    let t0 = Instant::now();
    let mut calls = 0usize;
    let ep1 = resolve_manual_wan_state_with(&slot, 47999, t0, |host, port| {
        calls += 1;
        assert_eq!(host, "home.example.net");
        assert_eq!(port, 48001);
        // Mix a CGNAT IP first and a valid public IP second to verify filtering.
        Ok(vec![
            "100.64.10.2:48001".parse().unwrap(),
            "8.8.8.8:48001".parse().unwrap(),
        ])
    });
    assert_eq!(ep1, Some("8.8.8.8:48001".parse().unwrap()));
    assert_eq!(calls, 1);

    // Within TTL, cached value is reused without invoking DNS again.
    let ep2 = resolve_manual_wan_state_with(&slot, 47999, t0 + Duration::from_secs(30), |_, _| {
        calls += 1;
        Ok(vec!["9.9.9.9:48001".parse().unwrap()])
    });
    assert_eq!(ep2, Some("8.8.8.8:48001".parse().unwrap()));
    assert_eq!(calls, 1);

    // After TTL expiry, DDNS is refreshed to the updated public IP.
    let ep3 = resolve_manual_wan_state_with(
        &slot,
        47999,
        t0 + MANUAL_WAN_DDNS_REFRESH_TTL + Duration::from_secs(1),
        |_, _| {
            calls += 1;
            Ok(vec!["9.9.9.9:48001".parse().unwrap()])
        },
    );
    assert_eq!(ep3, Some("9.9.9.9:48001".parse().unwrap()));
    assert_eq!(calls, 2);
}

#[test]
fn manual_wan_external_port_zero_uses_bound_port_and_rejects_privileged_ports() {
    let mut st = ManualWanOverrideState::default();
    assert!(st.set("1.1.1.1", 80).is_err());
    assert!(st.set("1.1.1.1", 1023).is_err());
    assert_eq!(st.set("1.1.1.1", 0), Ok(false));
    assert_eq!(
        st.cached_endpoint(47999),
        Some("1.1.1.1:47999".parse().unwrap())
    );
    assert_eq!(
        st.cached_endpoint(48002),
        Some("1.1.1.1:48002".parse().unwrap())
    );
    // Clearing host restores empty state.
    assert_eq!(st.set("", 0), Ok(false));
    assert_eq!(st.cached_endpoint(47999), None);
}

#[test]
fn global_manual_override_works_with_upnp_disabled_and_clears_back_to_auto() {
    stop_global_gateway_port_mapper();
    assert_eq!(
        set_global_manual_wan_override("1.1.1.1", 48001, 47999),
        Ok(())
    );
    assert_eq!(
        query_global_effective_wan_endpoint(47999),
        Some("1.1.1.1:48001".parse().unwrap())
    );
    assert_eq!(
        query_global_mapped_wan_endpoint(),
        Some("1.1.1.1:48001".parse().unwrap())
    );

    // Invalid CGNAT override must fail closed (never fall back to stale mapping).
    assert_eq!(
        set_global_manual_wan_override("100.64.1.9", 48001, 47999),
        Ok(())
    );
    assert_eq!(query_global_effective_wan_endpoint(47999), None);

    // Clearing manual override restores empty/auto behavior.
    assert_eq!(set_global_manual_wan_override("", 0, 47999), Ok(()));
    assert_eq!(query_global_effective_wan_endpoint(47999), None);
}
