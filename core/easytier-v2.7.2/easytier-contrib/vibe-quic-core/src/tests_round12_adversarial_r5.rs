//! Round 5..8 Cross-Boundary Adversarial Audit & Convergence Hardening Tests (`< 665` lines):
//! 1. `[R5-D1]` Linux/Android network-byte-order `IP_UNICAST_IF`/`IPV6_UNICAST_IF` vs Win32 IPv4/IPv6
//!    asymmetry vs Apple `IP_BOUND_IF`, TUN/VPN interface rejection, and unprivileged live STUN probing.
//! 2. `[R5-D3]` Rapid reconnect `SessionTeardownGuard` isolation (delayed old-session `Drop` never
//!    wipes live reconnected session's permissions, relay authorization, Ed25519 status, or privacy curtain).
//! 3. `[R5-D4]` Idempotent `0 ms` `Condvar` port-switch wakeup in `start_global_gateway_port_mapper`,
//!    `WANIPConnection:2|1` / `WANPPPConnection:1` UPnP-IGD XML selection, & strict CGNAT/Fake-IP rejection.
//! 4. `[R5-D5..D9]` Domain-name endpoint resolution (`localhost:port`), `240Hz` (`4,167 µs`) E2E frame
//!    budget stall detection, overflow-proof `RoiQpMapBuilder` (`u32::MAX` radius / `i32::MIN` cursor),
//!    and stray-UDP-proof `probe_stun_binding_sync` bounded timeout.

use std::ffi::{CStr, CString};
use std::net::{Ipv4Addr, UdpSocket};
use std::ptr;
use std::time::{Duration, Instant};

use crate::desktop_abr::{RoiDirtyRect, RoiQpMapBuilder};
use crate::ffi::{
    vibe_client_set_privacy_curtain, vibe_probe_direct_stun_endpoint,
    vibe_server_active_client_ed25519_hex, vibe_server_active_client_permissions,
    vibe_server_pop_privacy_curtain_event, vibe_server_start_gateway_port_mapper,
};
use crate::net_policy::VspTraversalPolicy;
use crate::observability::{BottleneckOrigin, E2eBottleneckAnalyzer, VideoE2eTimingExt};
use crate::phys_net::{
    bind_physical_udp_socket, encode_apple_bound_if_optval, encode_linux_unicast_if_optval,
    encode_win32_unicast_if_optval, is_tunnel_or_vpn_interface_name, resolve_first_endpoint_addr,
};
use crate::portmap_gateway::{
    is_globally_routable_wan_ipv4, select_upnp_igd_service_and_control_url,
};
use crate::protocol::PERM_ALL_DEFAULT;
use crate::stun_mux::{
    PrflxProbeFilter, StunRateLimiter, probe_stun_binding_sync, try_handle_inbound_stun_packet,
};
use crate::{
    vibe_client_close, vibe_client_connect_and_launch, vibe_free_string, vibe_identity_destroy,
    vibe_identity_generate, vibe_server_authorize_ed25519, vibe_server_start, vibe_server_stop,
};

#[test]
fn test_r5_d1_os_unicast_if_byte_order_tun_guard_and_unprivileged_stun_probe() {
    // Linux/Android ip(7): BOTH IP_UNICAST_IF (50) and IPV6_UNICAST_IF (76) require network byte order!
    assert_eq!(encode_linux_unicast_if_optval(2), (2u32.to_be()) as i32);
    assert_eq!(encode_linux_unicast_if_optval(19), (19u32.to_be()) as i32);
    #[cfg(target_endian = "little")]
    assert_eq!(encode_linux_unicast_if_optval(2) as u32, 0x0200_0000);

    // Win32 ws2ipdef.h: IPv4 IP_UNICAST_IF (31) is network byte order; IPv6 IPV6_UNICAST_IF (31) is host order!
    assert_eq!(encode_win32_unicast_if_optval(7, false), 7u32.to_be());
    assert_eq!(encode_win32_unicast_if_optval(7, true), 7u32);

    // Apple XNU: IP_BOUND_IF (25) & IPV6_BOUND_IF (125) are host byte order!
    assert_eq!(encode_apple_bound_if_optval(7), 7u32);

    for vpn_if in [
        "tun0",
        "utun4",
        "wg0",
        "ppp0",
        "tap0",
        "ipsec0",
        "pptp1",
        "l2tp0",
        "tailscale0",
        "easytier0",
        "clash0",
        "vti0",
    ] {
        assert!(
            is_tunnel_or_vpn_interface_name(vpn_if),
            "{} must be rejected",
            vpn_if
        );
    }
    for phys_if in [
        "wlan0",
        "eth0",
        "en0",
        "rmnet_data0",
        "ccmni0",
        "p2p-wlan0-0",
    ] {
        assert!(
            !is_tunnel_or_vpn_interface_name(phys_if),
            "{} must be allowed",
            phys_if
        );
    }

    // Stale/vanished interface index must gracefully degrade instead of hard-aborting STUN probes.
    let degraded_sock = bind_physical_udp_socket(false, Some(999_999))
        .expect("vanished if_index must fall back to default OS routing");
    drop(degraded_sock);

    // Live unprivileged physical-if STUN probe (`lo` index 1 on Linux/Android, without CAP_NET_RAW):
    let srv_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let srv_addr = srv_sock.local_addr().unwrap();
    let handle = std::thread::spawn(move || {
        let limiter = StunRateLimiter::default();
        let prflx = PrflxProbeFilter::new();
        let mut rbuf = [0u8; 256];
        let mut out_resp = [0u8; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
        if let Ok((n, peer)) = srv_sock.recv_from(&mut rbuf)
            && let Some(Some(resp_len)) =
                try_handle_inbound_stun_packet(&rbuf[..n], peer, &limiter, &prflx, &mut out_resp)
        {
            let _ = srv_sock.send_to(&out_resp[..resp_len], peer);
        }
    });

    let target_c = CString::new(srv_addr.to_string()).unwrap();
    let mut mapped_buf = [0 as std::ffi::c_char; 64];
    let rtt_us = unsafe {
        vibe_probe_direct_stun_endpoint(
            target_c.as_ptr(),
            1, // loopback if_index = 1 (exercises SO_BINDTODEVICE EPERM -> IP_UNICAST_IF net-order!)
            500,
            mapped_buf.as_mut_ptr(),
            mapped_buf.len(),
        )
    };
    handle.join().unwrap();
    assert!(
        rtt_us >= 1,
        "unprivileged physical-if STUN probe must succeed, got {}",
        rtt_us
    );
    let mapped_str = unsafe { CStr::from_ptr(mapped_buf.as_ptr()).to_str().unwrap() };
    assert!(
        mapped_str.starts_with("127.0.0.1:"),
        "unexpected mapped addr '{}'",
        mapped_str
    );
}

#[test]
fn test_r5_d4_gateway_portmapper_wakeup_upnp_services_and_cgnat_rejection() {
    assert_eq!(vibe_server_start_gateway_port_mapper(0, 1800), -1);
    let t0 = Instant::now();
    assert_eq!(vibe_server_start_gateway_port_mapper(47_999, 1800), 0);
    assert_eq!(vibe_server_start_gateway_port_mapper(48_001, 1800), 0);
    assert_eq!(vibe_server_start_gateway_port_mapper(47_999, 1800), 0);
    assert!(
        t0.elapsed() < Duration::from_millis(200),
        "idempotent port-mapper updates must wake worker in 0ms without blocking"
    );

    let ppp_xml = r#"
        <root><device><serviceList>
          <service>
            <serviceType>urn:schemas-upnp-org:service:WANPPPConnection:1</serviceType>
            <controlURL id="ppp">http://192.168.1.1:5000/ctl/PPPoE</controlURL>
          </service>
        </serviceList></device></root>
    "#;
    assert_eq!(
        select_upnp_igd_service_and_control_url(ppp_xml),
        Some((
            "urn:schemas-upnp-org:service:WANPPPConnection:1",
            "/ctl/PPPoE".to_string()
        ))
    );

    let igdv2_xml = r#"
        <serviceList>
          <service>
            <serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType>
            <controlURL>ctl/IPConn1</controlURL>
          </service>
          <service>
            <serviceType>urn:schemas-upnp-org:service:WANIPConnection:2</serviceType>
            <controlURL>/ctl/IPConn2</controlURL>
          </service>
        </serviceList>
    "#;
    assert_eq!(
        select_upnp_igd_service_and_control_url(igdv2_xml),
        Some((
            "urn:schemas-upnp-org:service:WANIPConnection:2",
            "/ctl/IPConn2".to_string()
        ))
    );

    for bad_ip in [
        Ipv4Addr::new(100, 64, 0, 1),
        Ipv4Addr::new(100, 127, 255, 254),
        Ipv4Addr::new(198, 18, 0, 15),
        Ipv4Addr::new(198, 19, 255, 1),
        Ipv4Addr::new(10, 0, 0, 1),
        Ipv4Addr::new(172, 31, 255, 1),
        Ipv4Addr::new(192, 168, 1, 1),
        Ipv4Addr::new(169, 254, 1, 1),
        Ipv4Addr::new(192, 0, 2, 1),
        Ipv4Addr::new(198, 51, 100, 1),
        Ipv4Addr::new(203, 0, 113, 1),
        Ipv4Addr::new(127, 0, 0, 1),
        Ipv4Addr::new(224, 0, 0, 1),
    ] {
        assert!(
            !is_globally_routable_wan_ipv4(bad_ip),
            "{} must be rejected",
            bad_ip
        );
    }
    assert!(is_globally_routable_wan_ipv4(Ipv4Addr::new(
        100, 63, 255, 254
    )));
    assert!(is_globally_routable_wan_ipv4(Ipv4Addr::new(100, 128, 0, 1)));
    assert!(is_globally_routable_wan_ipv4(Ipv4Addr::new(8, 8, 8, 8)));
}

#[test]
fn test_r5_d3_d5_rapid_reconnect_does_not_clobber_permissions_or_privacy_curtain() {
    let srv_cn = CString::new("r5-srv").unwrap();
    let cli1_cn = CString::new("r5-cli-1").unwrap();
    let cli2_cn = CString::new("r5-cli-2").unwrap();
    let (mut srv_pub, mut cli1_pub, mut cli2_pub) =
        (ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
    let srv_id = unsafe { vibe_identity_generate(srv_cn.as_ptr(), &mut srv_pub) };
    let cli1_id = unsafe { vibe_identity_generate(cli1_cn.as_ptr(), &mut cli1_pub) };
    let cli2_id = unsafe { vibe_identity_generate(cli2_cn.as_ptr(), &mut cli2_pub) };
    let srv_hex = unsafe { CStr::from_ptr(srv_pub).to_str().unwrap().to_owned() };
    let cli1_hex = unsafe { CStr::from_ptr(cli1_pub).to_str().unwrap().to_owned() };
    let cli2_hex = unsafe { CStr::from_ptr(cli2_pub).to_str().unwrap().to_owned() };
    vibe_free_string(srv_pub);
    vibe_free_string(cli1_pub);
    vibe_free_string(cli2_pub);

    let bind_c = CString::new("127.0.0.1:0").unwrap();
    let host_c = CString::new("R5-Host").unwrap();
    let mut port = 0u16;
    let srv_h = unsafe { vibe_server_start(bind_c.as_ptr(), srv_id, host_c.as_ptr(), &mut port) };
    assert!(srv_h > 0 && port > 0);
    crate::tests_v12::simulate_virtual_display(srv_h);

    let cli1_hex_c = CString::new(cli1_hex).unwrap();
    let cli2_hex_c = CString::new(cli2_hex.clone()).unwrap();
    unsafe {
        assert_eq!(
            vibe_server_authorize_ed25519(srv_h, cli1_hex_c.as_ptr(), PERM_ALL_DEFAULT),
            0
        );
        assert_eq!(
            vibe_server_authorize_ed25519(srv_h, cli2_hex_c.as_ptr(), PERM_ALL_DEFAULT),
            0
        );
    }

    // Exercise [R5-D5] hostname resolution (`localhost:<port>`) if IPv4 localhost resolves to 127.0.0.1:
    let localhost_ep = format!("localhost:{}", port);
    let connect_ep = match resolve_first_endpoint_addr(&localhost_ep) {
        Ok(sa) if sa.is_ipv4() => localhost_ep,
        _ => format!("127.0.0.1:{}", port),
    };
    let addr_c = CString::new(connect_ep).unwrap();
    let srv_hex_c = CString::new(srv_hex).unwrap();
    let mut init_kbps = 0u32;

    let c1 = unsafe {
        vibe_client_connect_and_launch(
            addr_c.as_ptr(),
            cli1_id,
            srv_hex_c.as_ptr(),
            1,
            1920,
            1080,
            6000,
            20_000,
            &mut init_kbps,
        )
    };
    assert!(c1 > 0);
    assert_eq!(vibe_client_set_privacy_curtain(c1, true), 0);
    let mut curtain_ev = 99u8;
    for _ in 0..30 {
        if unsafe { vibe_server_pop_privacy_curtain_event(srv_h, &mut curtain_ev) } == 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(curtain_ev, 1);

    // Connect Client 2 BEFORE Client 1 closes (superseding Client 1 on the server):
    let c2 = unsafe {
        vibe_client_connect_and_launch(
            addr_c.as_ptr(),
            cli2_id,
            srv_hex_c.as_ptr(),
            1,
            1920,
            1080,
            6000,
            20_000,
            &mut init_kbps,
        )
    };
    assert!(c2 > 0);
    assert_eq!(vibe_client_set_privacy_curtain(c2, true), 0);
    let mut c2_enable = 99u8;
    for _ in 0..30 {
        if unsafe { vibe_server_pop_privacy_curtain_event(srv_h, &mut c2_enable) } == 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(c2_enable, 1);

    // Now close superseded Client 1 and wait for its server task & SessionTeardownGuard::drop:
    vibe_client_close(c1);
    std::thread::sleep(Duration::from_millis(45));

    // Client 2 MUST remain active with intact permissions, Ed25519 hex, and UNCLOBBERED privacy curtain!
    let mut perms = 0u32;
    assert_eq!(
        unsafe { vibe_server_active_client_permissions(srv_h, &mut perms) },
        1
    );
    assert_eq!(perms, PERM_ALL_DEFAULT);

    let mut hex65 = [0 as std::ffi::c_char; 65];
    let mut graceful = 0u8;
    assert_eq!(
        unsafe { vibe_server_active_client_ed25519_hex(srv_h, hex65.as_mut_ptr(), &mut graceful) },
        1
    );
    let active_hex = unsafe { CStr::from_ptr(hex65.as_ptr()).to_str().unwrap() };
    assert_eq!(active_hex, cli2_hex);

    let mut spurious_curtain = 99u8;
    assert_eq!(
        unsafe { vibe_server_pop_privacy_curtain_event(srv_h, &mut spurious_curtain) },
        0,
        "superseded Client 1 teardown must NOT emit privacy_curtain_event(0) while Client 2 is live!"
    );

    // Gracefully close live Client 2 -> MUST transition to disconnected (0), graceful = 1, and dismiss curtain (0)!
    // A hung reconfigure/telemetry RPC cannot hold the display hostage.
    let busy_client = crate::get_client(c2).unwrap();
    let busy_rpc = busy_client.persistent_ctrl_bi.try_lock().unwrap();
    vibe_client_close(c2);
    assert!(
        matches!(
            busy_client.connection.close_reason(),
            Some(quinn::ConnectionError::ApplicationClosed(ref ac)) if ac.reason == b"client-teardown"[..]
        ),
        "peer close was {:?}",
        busy_client.connection.close_reason()
    );
    drop(busy_rpc);
    let mut c2_dismiss = 99u8;
    for _ in 0..40 {
        if unsafe { vibe_server_pop_privacy_curtain_event(srv_h, &mut c2_dismiss) } == 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(c2_dismiss, 0);
    assert_eq!(
        unsafe { vibe_server_active_client_ed25519_hex(srv_h, hex65.as_mut_ptr(), &mut graceful) },
        0
    );
    assert_eq!(graceful, 1);

    // Connect once more and simulate an abrupt non-zero peer crash (error_code = 500 != 0) -> graceful MUST be 0!
    let c3 = unsafe {
        vibe_client_connect_and_launch(
            addr_c.as_ptr(),
            cli2_id,
            srv_hex_c.as_ptr(),
            1,
            1920,
            1080,
            6000,
            20_000,
            &mut init_kbps,
        )
    };
    assert!(c3 > 0);
    assert_eq!(vibe_client_set_privacy_curtain(c3, true), 0);
    let mut c3_enable = 99u8;
    for _ in 0..30 {
        if unsafe { vibe_server_pop_privacy_curtain_event(srv_h, &mut c3_enable) } == 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(c3_enable, 1);
    if let Some((_, raw_c3)) = crate::CLIENTS.remove(&c3) {
        raw_c3
            .connection
            .close(quinn::VarInt::from_u32(500), b"simulated-abrupt-crash");
        std::thread::sleep(Duration::from_millis(10));
        raw_c3
            .endpoint
            .close(quinn::VarInt::from_u32(500), b"simulated-abrupt-crash");
    }
    let mut c3_dismiss = 99u8;
    for _ in 0..40 {
        if unsafe { vibe_server_pop_privacy_curtain_event(srv_h, &mut c3_dismiss) } == 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(c3_dismiss, 0);
    let mut crash_graceful = 1u8;
    assert_eq!(
        unsafe {
            vibe_server_active_client_ed25519_hex(srv_h, hex65.as_mut_ptr(), &mut crash_graceful)
        },
        0
    );
    assert_eq!(
        crash_graceful, 0,
        "abrupt/error close MUST report out_last_disconnect_was_graceful = 0"
    );

    vibe_server_stop(srv_h);
    vibe_identity_destroy(srv_id);
    vibe_identity_destroy(cli1_id);
    vibe_identity_destroy(cli2_id);
}

#[test]
fn test_r5_d6_d7_d9_240hz_budget_roi_overflow_safety_and_stray_stun_deadline() {
    // [R5-D6] At 240Hz (`target_frame_budget_us = 4,167 us`), a 6,500 us decode backlog MUST flag ClientDecoderBacklog!
    let mut analyzer = E2eBottleneckAnalyzer::new();
    let diag = analyzer.analyze_frame(
        1,
        100_000,
        102_000,
        102_200,
        VideoE2eTimingExt {
            host_capture_dur_us: 800,
            host_encode_queue_us: 200,
            host_encode_dur_us: 1_500,
            host_pacer_hold_us: 100,
        },
        1_500,
        5_000, // decode_stage = 6,500 us (> 4,167 us 240Hz budget, though < 8,333 us 120Hz budget!)
        4_167,
    );
    assert_eq!(diag.bottleneck, BottleneckOrigin::ClientDecoderBacklog);

    // [R5-D7] Extreme FFI cursor values (`cx = i32::MIN`, `cursor_radius_px = u32::MAX`) must never panic or overflow!
    let mut qp_buf = vec![0i8; 16 * 16];
    let written = RoiQpMapBuilder::write_qp_map(
        256,
        256,
        16,
        Some((i32::MIN, i32::MAX)),
        u32::MAX,
        &[RoiDirtyRect {
            x: u32::MAX,
            y: 0,
            width: 100,
            height: 100,
        }],
        &mut qp_buf,
    )
    .expect("extreme cursor/rect bounds must not panic or fail");
    assert_eq!(written, 256);

    // [R5-D9] Stray non-STUN UDP packets arriving every 25ms must NOT extend `probe_stun_binding_sync` past timeout!
    let dummy_srv = UdpSocket::bind("127.0.0.1:0").unwrap();
    let dummy_addr = dummy_srv.local_addr().unwrap();
    let spam_thread = std::thread::spawn(move || {
        let mut buf = [0u8; 64];
        if let Ok((_, client_sa)) = dummy_srv.recv_from(&mut buf) {
            for _ in 0..5 {
                let _ = dummy_srv.send_to(b"not-a-valid-stun-packet", client_sa);
                std::thread::sleep(Duration::from_millis(18));
            }
        }
    });
    let t0 = Instant::now();
    let res = probe_stun_binding_sync(&dummy_addr.to_string(), None, Duration::from_millis(60));
    spam_thread.join().unwrap();
    assert!(res.is_err());
    assert!(
        t0.elapsed() < Duration::from_millis(250),
        "stray packets must not extend STUN deadline unboundedly (took {:?})",
        t0.elapsed()
    );
}

#[tokio::test]
async fn test_r6_d1_d2_d3_d4_pause_e1_extended_e0_reentrant_close_historical_stun_and_dual_dns() {
    use crate::dgram_input::{InputEdgeEvent, KEY_EDGE_EXTENDED_E0, KEY_EDGE_PAUSE_E1, VK_PAUSE};
    use crate::ffi::{
        VibeCKeyStateSync, VibeCServerInputEvent, vibe_client_send_pointer_key_and_wheel,
        vibe_server_pop_input_event, vibe_server_pop_key_sync,
    };
    use crate::phys_net::{encode_rfc1035_dns_query, query_dns_dual_stack_on_socket};
    use crate::protocol::KeyStateSyncMessage;
    use std::net::{IpAddr, Ipv6Addr, SocketAddr};

    // [R6-D1] Byte-for-byte canonicalization & unmasked preservation of 0x0213, bare 0x0200 -> 0x0213, 0x010D, 0x012E:
    assert_eq!(
        InputEdgeEvent::normalize_vk_code(KEY_EDGE_PAUSE_E1),
        KEY_EDGE_PAUSE_E1 | VK_PAUSE
    );
    assert_eq!(InputEdgeEvent::normalize_vk_code(0x0213), 0x0213);
    assert_eq!(InputEdgeEvent::normalize_vk_code(0x010D), 0x010D);
    assert_eq!(InputEdgeEvent::normalize_vk_code(0x012E), 0x012E);
    let ev_bare_pause = InputEdgeEvent::new(true, 1, KEY_EDGE_PAUSE_E1);
    assert!(ev_bare_pause.is_valid() && ev_bare_pause.is_pause_e1());
    assert_eq!(ev_bare_pause.vk_code, 0x0213);
    assert_eq!(ev_bare_pause.base_vk(), 0x13);

    // [R6-D4] Mock dual-stack UDP DNS server replying with stray UDP + delayed AAAA before A:
    let mock_dns = UdpSocket::bind("127.0.0.1:0").unwrap();
    let dns_addr = mock_dns.local_addr().unwrap();
    let dns_worker = std::thread::spawn(move || {
        let mut q1 = [0u8; 256];
        let mut q2 = [0u8; 256];
        let (n1, c_sa) = mock_dns.recv_from(&mut q1).unwrap();
        let (n2, _) = mock_dns.recv_from(&mut q2).unwrap();
        let _ = mock_dns.send_to(b"stray-short", c_sa);
        // Reply to AAAA (q2) FIRST, then delayed A (q1) SECOND:
        let mut r_aaaa = q2[..n2].to_vec();
        r_aaaa[2] = 0x81;
        r_aaaa[3] = 0x80;
        r_aaaa[6..8].copy_from_slice(&1u16.to_be_bytes());
        r_aaaa.extend_from_slice(&[0xC0, 0x0C, 0, 28, 0, 1, 0, 0, 0, 60, 0, 16]);
        r_aaaa.extend_from_slice(&Ipv6Addr::new(0x240e, 0x3b7, 0, 1, 0, 0, 0, 9).octets());
        let _ = mock_dns.send_to(&r_aaaa, c_sa);

        let mut r_a = q1[..n1].to_vec();
        r_a[2] = 0x81;
        r_a[3] = 0x80;
        r_a[6..8].copy_from_slice(&2u16.to_be_bytes());
        r_a.extend_from_slice(&[0xC0, 0x0C, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 198, 18, 0, 9]);
        r_a.extend_from_slice(&[0xC0, 0x0C, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 58, 213, 44, 9]);
        let _ = mock_dns.send_to(&r_a, c_sa);
    });
    let _ = encode_rfc1035_dns_query(1, "vsp.example", 1).unwrap();
    let cli_dns_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut resolved = Vec::new();
    query_dns_dual_stack_on_socket(
        &cli_dns_sock,
        dns_addr,
        "vsp.example",
        47_999,
        0x3100,
        Duration::from_millis(200),
        &mut resolved,
    );
    dns_worker.join().unwrap();
    assert_eq!(
        resolved.len(),
        2,
        "must collect both out-of-order AAAA and non-Fake-IP A"
    );
    assert!(resolved.contains(&SocketAddr::new(
        IpAddr::V4(Ipv4Addr::new(58, 213, 44, 9)),
        47_999
    )));

    // [R6-D1 + R6-D2 + R6-D3] End-to-end live QUIC trace inside current_thread #[tokio::test] + VIBE_RUNTIME re-entrancy:
    let srv_cn = CString::new("r6-srv").unwrap();
    let cli_cn = CString::new("r6-cli").unwrap();
    let (mut sp, mut cp) = (ptr::null_mut(), ptr::null_mut());
    let sid = unsafe { vibe_identity_generate(srv_cn.as_ptr(), &mut sp) };
    let cid = unsafe { vibe_identity_generate(cli_cn.as_ptr(), &mut cp) };
    let srv_hex = unsafe { CStr::from_ptr(sp).to_str().unwrap().to_owned() };
    let cli_hex = unsafe { CStr::from_ptr(cp).to_str().unwrap().to_owned() };
    vibe_free_string(sp);
    vibe_free_string(cp);

    // Bind ephemeral port 0 so we can ALSO exercise [R6-D3] historical-socket STUN port preservation after rebind!
    let bind_c = CString::new("127.0.0.1:0").unwrap();
    let mut port = 0u16;
    let sh = unsafe { vibe_server_start(bind_c.as_ptr(), sid, srv_cn.as_ptr(), &mut port) };
    let cli_hex_c = CString::new(cli_hex).unwrap();
    assert_eq!(
        unsafe { vibe_server_authorize_ed25519(sh, cli_hex_c.as_ptr(), PERM_ALL_DEFAULT) },
        0
    );

    // [R6-D8 + R6-D3] Rebind server's physical OS socket (`port` -> `new_port`) from a foreign
    // current_thread runtime, connect QUIC to `new_port` FIRST (while `old_addr` receives zero packets,
    // proving pinned `io_runtime` + `IoPollerWakers::wake_all()`), then probe STUN on `old_addr`:
    let srv_arc = crate::get_server(sh).unwrap();
    let old_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let new_addr = srv_arc.hybrid_socket().rebind_physical_sockets().unwrap();
    assert_ne!(old_addr.port(), new_addr.port());

    let addr_c = CString::new(format!("127.0.0.1:{}", new_addr.port())).unwrap();
    let srv_hex_c = CString::new(srv_hex).unwrap();
    let mut init_kbps = 0u32;
    let ch = unsafe {
        vibe_client_connect_and_launch(
            addr_c.as_ptr(),
            cid,
            srv_hex_c.as_ptr(),
            1,
            1920,
            1080,
            6000,
            20_000,
            &mut init_kbps,
        )
    };
    assert!(
        ch > 0,
        "[R6-D8] QUIC handshake on rebound socket must succeed without old-socket traffic!"
    );

    let cli_ident = crate::IDENTITIES.get(&cid).unwrap().value().clone();
    let pair_secret = cli_ident
        .derive_static_pair_punch_secret(&srv_arc.state.identity.ed25519_pubkey)
        .expect("Curve25519 static ECDH pair_punch_secret must succeed");
    let paired_tok = crate::stun_mux::derive_current_prflx_punch_token(&pair_secret);
    let hist_stun = crate::stun_mux::probe_stun_binding_sync_with_token(
        &old_addr.to_string(),
        None,
        paired_tok,
        Duration::from_millis(300),
    )
    .expect(
        "[R6-D3] Historical OS socket must reply to paired-secret VP01 from its own queried port!",
    );
    assert!(hist_stun.mapped_addr.ip().is_loopback());

    // Send 0x0213 (Pause E1), bare 0x0200 (Pause E1 -> 0x0213), 0x010D (Numpad Enter E0), 0x012E (Delete E0):
    for (seq, vk) in [
        (1u32, KEY_EDGE_PAUSE_E1 | VK_PAUSE),
        (2, KEY_EDGE_PAUSE_E1),
        (3, KEY_EDGE_EXTENDED_E0 | 0x0D),
        (4, KEY_EDGE_EXTENDED_E0 | 0x2E),
    ] {
        assert_eq!(
            vibe_client_send_pointer_key_and_wheel(
                ch, 0, seq, 0, 0, 0, 0, 0, 0, 1, 1, seq as u8, vk
            ),
            0
        );
    }
    let cli_arc = crate::get_client(ch).unwrap();
    cli_arc
        .send_key_state_sync(&KeyStateSyncMessage {
            track_id: 0,
            sync_seq: 9,
            all_keys_up: false,
            modifiers_mask: 0,
            pressed_vk_codes: vec![0x0213, 0x010D, 0x012E],
        })
        .await
        .unwrap();

    let mut got_vks = Vec::new();
    let mut ks_meta = VibeCKeyStateSync::default();
    let mut ks_vks = [0u32; 8];
    let mut got_ks = false;
    let dl = Instant::now() + Duration::from_millis(400);
    while Instant::now() < dl && (got_vks.len() < 4 || !got_ks) {
        let mut ev = VibeCServerInputEvent::default();
        while unsafe { vibe_server_pop_input_event(sh, &mut ev) } == 1 {
            if ev.has_key_edge != 0 {
                got_vks.push(ev.edge_vk_code);
            }
        }
        if !got_ks
            && unsafe { vibe_server_pop_key_sync(sh, &mut ks_meta, ks_vks.as_mut_ptr(), 8) } == 1
        {
            got_ks = true;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(got_vks, vec![0x0213, 0x0213, 0x010D, 0x012E]);
    assert!(got_ks && ks_meta.pressed_vk_count == 3);
    assert_eq!(&ks_vks[..3], &[0x0213, 0x010D, 0x012E]);
    // A short tap followed by a high-rate mouse must never be replayed.
    for seq in 5..=260u32 {
        let edge = u8::from(seq <= 6);
        assert_eq!(
            vibe_client_send_pointer_key_and_wheel(
                ch,
                0,
                seq,
                seq as i32,
                0,
                0,
                0,
                0,
                0,
                edge,
                u8::from(seq == 5),
                seq as u8,
                0x41
            ),
            0
        );
    }
    tokio::time::sleep(Duration::from_millis(330)).await;
    let mut ev = VibeCServerInputEvent::default();
    let mut edges = vec![];
    while unsafe { vibe_server_pop_input_event(sh, &mut ev) } == 1 {
        if ev.has_key_edge != 0 {
            edges.push((ev.edge_vk_code, ev.edge_is_down));
        }
    }
    assert_eq!(
        edges,
        vec![(0x41, 1), (0x41, 0)],
        "tap replayed or legitimate hold expired"
    );
    let last = srv_arc
        .state
        .recent_inputs
        .lock()
        .unwrap()
        .back()
        .copied()
        .unwrap();
    assert_eq!(
        (last.input_seq, last.accum_mouse_x),
        (260, 260),
        "motion stopped mid-burst"
    );
    cli_arc.keyboard.release_all();
    tokio::time::sleep(Duration::from_millis(55)).await;
    let mut released = vec![];
    while unsafe { vibe_server_pop_input_event(sh, &mut ev) } == 1 {
        if ev.has_key_edge != 0 && ev.edge_is_down == 0 {
            released.push(ev.edge_vk_code);
        }
    }
    released.sort_unstable();
    assert_eq!(released, vec![0x010D, 0x012E, 0x0213]);

    // Lose the controller's network after DOWN and half an UP. The watchdog
    // releases the key before the first Windows repeat and preserves framing.
    let mut keyboard = cli_arc.connection.open_uni().await.unwrap();
    crate::channels::write_channel_open_header(&mut keyboard, crate::keyboard_stream::CHANNEL, 0)
        .await
        .unwrap();
    keyboard.write_all(&[0, 1, 0x58, 0, 0, 0]).await.unwrap();
    tokio::time::sleep(Duration::from_millis(330)).await;
    let mut transitions = vec![];
    while unsafe { vibe_server_pop_input_event(sh, &mut ev) } == 1 {
        if ev.has_key_edge != 0 {
            transitions.push((ev.edge_vk_code, ev.edge_is_down));
        }
    }
    assert_eq!(transitions, vec![(0x58, 1), (0x58, 0)]);
    keyboard
        .write_all(&[0x58, 0, 0, 1, 0x59, 0, 0, 0, 0x59, 0])
        .await
        .unwrap();
    keyboard.finish().unwrap();
    tokio::time::sleep(Duration::from_millis(60)).await;
    let mut next = vec![];
    while unsafe { vibe_server_pop_input_event(sh, &mut ev) } == 1 {
        if ev.has_key_edge != 0 && ev.edge_vk_code == 0x59 {
            next.push(ev.edge_is_down);
        }
    }
    assert_eq!(next, vec![1, 0]);

    // [R6-D2] Concurrent re-entrant `ffi_block_on` across BOTH workers of 2-thread `VIBE_RUNTIME`,
    // plus `vibe_client_close` directly inside `current_thread` `#[tokio::test]`:
    let (j1, j2) = tokio::join!(
        crate::vibe_runtime().spawn(async {
            crate::ffi_block_on(async {
                tokio::time::sleep(Duration::from_millis(8)).await;
                41u32
            })
        }),
        crate::vibe_runtime().spawn(async {
            crate::ffi_block_on(async {
                tokio::time::sleep(Duration::from_millis(8)).await;
                42u32
            })
        })
    );
    assert_eq!((j1.unwrap(), j2.unwrap()), (41, 42));

    vibe_client_close(ch);
    let mut hex65 = [0 as std::ffi::c_char; 65];
    let mut graceful = 0u8;
    for _ in 0..30 {
        if unsafe { vibe_server_active_client_ed25519_hex(sh, hex65.as_mut_ptr(), &mut graceful) }
            == 0
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(
        graceful, 1,
        "vibe_client_close inside #[tokio::test] must flush graceful teardown!"
    );

    vibe_server_stop(sh);
    vibe_identity_destroy(cid);
    vibe_identity_destroy(sid);
}

#[test]
fn test_r7_d1_d2_stun_probe_c_abi_u32_timeout_parity_and_fake_ip_ssot() {
    use crate::net_policy::VspSyntheticFirewallPolicy;
    use crate::phys_net::is_fake_ip_range;
    use std::ffi::{c_char, c_int};

    // [R7-D1] Compile-time C-ABI signature lock matching Vibepollo `vibe_quic_ffi.h:306` (`uint32_t timeout_ms`):
    let c_abi_fn: unsafe extern "C" fn(*const c_char, c_int, u32, *mut c_char, usize) -> c_int =
        vibe_probe_direct_stun_endpoint;
    assert_eq!(
        unsafe { c_abi_fn(ptr::null(), 0, u32::MAX, ptr::null_mut(), 0) },
        -1
    );

    // [R7-D2] Verify single-source-of-truth Fake-IP parity across IPv4, IPv4-mapped IPv6, and RFC 6052 NAT64:
    for fake in [
        "198.18.0.1",
        "198.19.255.254",
        "::ffff:198.18.42.9",
        "64:ff9b::198.19.1.2",
    ] {
        let ip: std::net::IpAddr = fake.parse().unwrap();
        assert!(VspSyntheticFirewallPolicy::is_rfc2544_fake_ip(ip));
        assert!(is_fake_ip_range(ip));
    }
    for real in [
        "198.17.255.255",
        "198.20.0.1",
        "64:ff9b::1.1.1.1",
        "2001:4860:4860::8888",
    ] {
        let ip: std::net::IpAddr = real.parse().unwrap();
        assert!(!VspSyntheticFirewallPolicy::is_rfc2544_fake_ip(ip));
        assert!(!is_fake_ip_range(ip));
    }
}

#[test]
fn test_r8_d1_vk_rshift_0xa1_and_vk_pause_0x13_never_carry_extended_e0_parity() {
    use crate::dgram_input::{
        InputEdgeEvent, KEY_EDGE_EXTENDED_E0, KEY_EDGE_PAUSE_E1, VK_PAUSE, VK_RSHIFT,
    };

    assert_eq!(VK_RSHIFT, 0x00A1);
    // VK_RSHIFT (0xA1, PS/2 Set-1 0x36) MUST NEVER carry KEY_EDGE_EXTENDED_E0 (0x0100):
    assert_eq!(InputEdgeEvent::normalize_vk_code(VK_RSHIFT), 0x00A1);
    assert_eq!(
        InputEdgeEvent::normalize_vk_code(VK_RSHIFT | KEY_EDGE_EXTENDED_E0),
        0x00A1
    );
    assert_eq!(InputEdgeEvent::normalize_vk_code(0xFFA1), 0x00A1);
    let rshift_ev = InputEdgeEvent::with_extended(true, 3, 0xA1, true, false);
    assert_eq!(rshift_ev.vk_code, 0x00A1);
    assert!(!rshift_ev.is_extended_e0());

    // VK_PAUSE (0x13, PS/2 Set-1 E1 1D 45) MUST ALWAYS normalize to 0x0213 without KEY_EDGE_EXTENDED_E0:
    for raw_pause in [VK_PAUSE, KEY_EDGE_PAUSE_E1, 0x0213, 0x0113, 0x0313, 0xE113] {
        assert_eq!(
            InputEdgeEvent::normalize_vk_code(raw_pause),
            VK_PAUSE | KEY_EDGE_PAUSE_E1,
            "raw={:#06x}",
            raw_pause
        );
    }
    // Extended non-RShift / non-Pause keys preserve 0x0100 while legacy 0x80xx strips stray bit 15:
    assert_eq!(InputEdgeEvent::normalize_vk_code(0x01A3), 0x01A3);
    assert_eq!(InputEdgeEvent::normalize_vk_code(0x8090), 0x0090);
}

#[test]
fn test_r9_d1_d2_d4_key_edge_0x8300_stun_clamp_25_5000_and_vibe_c_type_parity() {
    use crate::dgram_input::{InputEdgeEvent, KEY_EDGE_CLEAN_HIGH_MASK};
    use crate::ffi_abr::{VibeCIdleGateDecision, VibeCRoiDirtyRect, VibeCSpsVuiLowLatencyParams};
    use crate::net_traversal_policy::VspTraversalPolicy;

    // [R9-D1] 0x8300 clean high-bit mask parity with Android Round-8 `WindowsVkConstants.java`:
    assert_eq!(KEY_EDGE_CLEAN_HIGH_MASK, 0x8300);
    assert_eq!(InputEdgeEvent::normalize_vk_code(0x810D), 0x010D);
    assert_eq!(InputEdgeEvent::normalize_vk_code(0x812E), 0x012E);
    assert_eq!(InputEdgeEvent::normalize_vk_code(0x8200), 0x0213);
    assert_eq!(InputEdgeEvent::normalize_vk_code(0x8213), 0x0213);
    assert_eq!(InputEdgeEvent::normalize_vk_code(0x81A1), 0x00A1);
    assert_eq!(InputEdgeEvent::normalize_vk_code(0xE00D), 0x010D);
    assert_eq!(InputEdgeEvent::normalize_vk_code(0xE025), 0x0125);
    assert_eq!(InputEdgeEvent::normalize_vk_code(0xE0A1), 0x00A1);
    assert_eq!(InputEdgeEvent::normalize_vk_code(0xE100), 0x0213);
    assert_eq!(InputEdgeEvent::normalize_vk_code(0xFF00), 0x0000);
    assert_eq!(InputEdgeEvent::normalize_vk_code(0xFF0D), 0x000D);
    assert_eq!(InputEdgeEvent::normalize_vk_code(0xFF25), 0x0025);

    // [R9-D2] [25..=5000] ms STUN direct-probe timeout SSOT parity with Android `VibePhysicalNicStunProber`:
    assert_eq!(VspTraversalPolicy::MIN_STUN_PROBE_TIMEOUT_MS, 25);
    assert_eq!(VspTraversalPolicy::MAX_STUN_PROBE_TIMEOUT_MS, 5_000);
    assert_eq!(VspTraversalPolicy::clamp_stun_probe_timeout_ms(0), 25);
    assert_eq!(VspTraversalPolicy::clamp_stun_probe_timeout_ms(20), 25);
    assert_eq!(VspTraversalPolicy::clamp_stun_probe_timeout_ms(220), 220);
    assert_eq!(
        VspTraversalPolicy::clamp_stun_probe_timeout_ms(60_000),
        5_000
    );
    assert_eq!(
        VspTraversalPolicy::clamp_stun_probe_timeout(Duration::from_millis(5)),
        Duration::from_millis(25)
    );
    assert_eq!(
        VspTraversalPolicy::clamp_stun_probe_timeout(Duration::from_secs(30)),
        Duration::from_millis(5_000)
    );

    // [R9-D4] Gateway lease SSOT (`0 -> 3600`, `[120..=86400]`) & 13/13 `VibeC*` struct layout parity:
    assert_eq!(VspTraversalPolicy::clamp_gateway_lease_secs(0), 3_600);
    assert_eq!(VspTraversalPolicy::clamp_gateway_lease_secs(30), 120);
    assert_eq!(VspTraversalPolicy::clamp_gateway_lease_secs(7_200), 7_200);
    assert_eq!(
        VspTraversalPolicy::clamp_gateway_lease_secs(999_999),
        86_400
    );
    assert_eq!(std::mem::size_of::<VibeCRoiDirtyRect>(), 16);
    assert_eq!(std::mem::size_of::<VibeCSpsVuiLowLatencyParams>(), 8);
    assert_eq!(std::mem::size_of::<VibeCIdleGateDecision>(), 16);
}

#[test]
fn test_r10_d1_d2_whatwg_octal_hex_dword_ipv4_alias_rejection_and_vsp_constant_parity() {
    use crate::channels::{
        VSP_IME_ACTION_CLEAR_COMPOSITION, VSP_IME_ACTION_COMMIT_UTF8,
        VSP_IME_ACTION_DELETE_SURROUNDING, VSP_IME_ACTION_PREEDIT_COMPOSITION,
    };
    use crate::dgram_input::{
        KEY_EDGE_PS2_EXTENDED_E0, KEY_EDGE_PS2_PAUSE_E1, POINTER_MODE_CUMULATIVE_REL,
    };
    use crate::net_policy::VspSyntheticFirewallPolicy;
    use crate::phys_net::resolve_host_bypassing_fake_ip;

    // [R10-D1] All non-canonical WHATWG / POSIX `inet_aton` IPv4 aliases rejected identically to Android `NetHelper`:
    for alias in [
        "0177.0.0.1",
        "012.0.0.1",
        "192.168.01.1",
        "0x7f.0.0.1",
        "0x7f000001",
        "2130706433",
        "127.1",
        "0xc612fe01",
        "999.999.999.999",
    ] {
        assert!(
            VspSyntheticFirewallPolicy::is_non_canonical_whatwg_ipv4_alias(alias),
            "expected WHATWG alias detected: {}",
            alias
        );
        assert!(
            resolve_host_bypassing_fake_ip(&format!("{}:47999", alias), None).is_err(),
            "phys_net resolver must reject non-canonical IPv4 alias: {}",
            alias
        );
    }

    // Valid canonical IPv4, IPv6, and numeric-prefixed or hex-looking DNS domains are NEVER falsely flagged:
    for valid in [
        "0.0.0.0",
        "10.0.0.1",
        "198.18.0.42",
        "[::1]",
        "2001:db8::1",
        "7950x-pc",
        "3d-rig.local",
        "dead.beef",
        "host.123",
        "public.easytier.cn",
    ] {
        assert!(
            !VspSyntheticFirewallPolicy::is_non_canonical_whatwg_ipv4_alias(valid),
            "must not falsely flag valid literal/domain: {}",
            valid
        );
    }

    // [R10-D2] 100% named constant parity with Vibepollo `vibe_quic_ffi.h`:
    assert_eq!(KEY_EDGE_PS2_EXTENDED_E0, 0xE000);
    assert_eq!(KEY_EDGE_PS2_PAUSE_E1, 0xE100);
    assert_eq!(POINTER_MODE_CUMULATIVE_REL, 0x00);
    assert_eq!(VSP_IME_ACTION_PREEDIT_COMPOSITION, 1);
    assert_eq!(VSP_IME_ACTION_COMMIT_UTF8, 2);
    assert_eq!(VSP_IME_ACTION_DELETE_SURROUNDING, 3);
    assert_eq!(VSP_IME_ACTION_CLEAR_COMPOSITION, 4);
}

#[test]
fn test_r12_d1_phys_net_trailing_dot_ipv4_fast_path_and_empty_label_rejection() {
    use crate::phys_net::resolve_host_bypassing_fake_ip;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};

    let resolved = resolve_host_bypassing_fake_ip("203.0.113.10.:47999", None)
        .expect("single trailing-dot canonical IPv4 must resolve without external DNS");
    assert_eq!(
        resolved,
        vec![SocketAddr::new(
            IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10)),
            47999
        )]
    );

    for malformed in [
        "203.0.113.10..:47999",
        ".example.com:47999",
        "foo..bar.example.com:47999",
    ] {
        assert!(
            resolve_host_bypassing_fake_ip(malformed, None).is_err(),
            "expected malformed empty-label host rejected: {}",
            malformed
        );
    }
}

#[test]
fn test_r14_d2_stun_prober_rejects_synthetic_ula_overlay_bus_and_fake_ip_in_zero_packets() {
    use crate::stun_mux::probe_stun_binding_sync;
    use std::time::{Duration, Instant};

    let t0 = Instant::now();
    for forbidden_target in [
        "[fd56:5350:0100:1::1]:47999",
        "198.19.254.1:47999",
        "198.19.254.1.:47999",
        "198.18.0.42:47999",
        "198.19.10.20.:47999",
        "[::ffff:198.18.0.42]:47999",
        "[64:ff9b::198.18.0.42]:47999",
        "0.0.0.0:47999",
        "203.0.113.10:0",
    ] {
        assert!(
            probe_stun_binding_sync(forbidden_target, None, Duration::from_millis(500)).is_err(),
            "STUN prober must reject synthetic/Fake-IP/unspecified target immediately: {}",
            forbidden_target
        );
    }
    assert!(
        t0.elapsed() < Duration::from_millis(50),
        "all 9 synthetic/Fake-IP STUN rejections must fail closed without socket timeout wait"
    );
}

#[test]
fn test_r16_d1_stun_prober_and_policy_reject_mapped_unspecified_0_slash_8_and_multicast_parity() {
    use crate::net_policy::VspSyntheticFirewallPolicy;
    use crate::stun_mux::probe_stun_binding_sync;
    use std::time::{Duration, Instant};

    assert!(!VspSyntheticFirewallPolicy::is_forbidden_physical_stun_ip(
        "127.0.0.1".parse().unwrap()
    ));
    assert!(!VspSyntheticFirewallPolicy::is_forbidden_physical_stun_ip(
        "203.0.113.10".parse().unwrap()
    ));
    assert!(!VspSyntheticFirewallPolicy::is_forbidden_physical_stun_ip(
        "2001:db8::1".parse().unwrap()
    ));

    let t0 = Instant::now();
    for forbidden in [
        "[::]:47999",
        "[::ffff:0.0.0.0]:47999",
        "[64:ff9b::0.0.0.0]:47999",
        "0.1.2.3:47999",
        "224.0.0.1:47999",
        "240.0.0.1:47999",
        "255.255.255.255:47999",
        "[::ffff:224.0.0.1]:47999",
        "[ff02::1]:47999",
        "[2001:db8::1]:0",
        "203.0.113.10:99999",
    ] {
        assert!(
            probe_stun_binding_sync(forbidden, None, Duration::from_millis(500)).is_err(),
            "expected mapped-unspecified / 0/8 / multicast / bad-port STUN target rejected: {}",
            forbidden
        );
    }
    assert!(
        t0.elapsed() < Duration::from_millis(50),
        "all 11 R16 STUN firewall rejections must fail closed without socket timeout wait"
    );
}
