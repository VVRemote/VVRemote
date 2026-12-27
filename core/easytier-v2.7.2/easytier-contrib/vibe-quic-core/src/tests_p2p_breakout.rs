//! End-to-end integration tests for VSP/1 v1.2 `FRAME_P2P_RENDEZVOUS` signaling, `76 B` zero-amp
//! `VP01` STUN/NAT stride prediction, simultaneous bidirectional wave hole-punching, and seamless
//! zero-downtime Overlay-to-Native-UDP QUIC breakout ("脱壳直连").

use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::congestion::KeepAliveTier;
use crate::crypto_pair::VibeIdentity;
use crate::endpoint::{VibeQuicClient, VibeQuicServer};
use crate::media_caps::{CODEC_HEVC, MediaCapabilityCatalog};
use crate::nat_rendezvous::set_test_stun_servers;
use crate::net_policy::VspTraversalPolicy;
use crate::protocol::{
    PERM_ALL_DEFAULT, StartSessionRequest, VIDEO_FLAG_END_OF_FRAME, VIDEO_FLAG_KEYFRAME,
};
use crate::stun_mux::{encode_stun_binding_response_stack, parse_stun_binding_request};
use crate::tests::build_test_bootstrap;
use crate::transport::{
    InMemoryTunnelPair, TransportLinkClass, VibeHybridUdpSocket, decode_stateless_tunnel_ula,
    encode_stateless_tunnel_ula,
};

static TEST_STUN_SERIAL_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct MockStunGuard<'a> {
    _lock: std::sync::MutexGuard<'a, ()>,
}

impl<'a> MockStunGuard<'a> {
    fn acquire() -> Self {
        let guard = TEST_STUN_SERIAL_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        Self { _lock: guard }
    }
}

impl Drop for MockStunGuard<'_> {
    fn drop(&mut self) {
        set_test_stun_servers(None);
    }
}

/// Spawns a local RFC 5389 STUN responder that optionally shifts the echoed `XOR-MAPPED-ADDRESS`
/// port by `port_offset` when `peer_addr.port() == target_host_port` (simulating a Symmetric NAT!).
fn spawn_mock_stun_responder(
    target_host_port: u16,
    port_offset: i32,
) -> (SocketAddr, Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    let sock = UdpSocket::bind("127.0.0.1:0").expect("bind mock STUN");
    let addr = sock.local_addr().unwrap();
    let _ = sock.set_read_timeout(Some(Duration::from_millis(30)));
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = stop.clone();
    let handle = std::thread::spawn(move || {
        let mut buf = [0u8; 256];
        let mut resp = [0u8; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
        while !stop_bg.load(Ordering::Acquire) {
            let Ok((n, peer)) = sock.recv_from(&mut buf) else {
                continue;
            };
            let Some((tx_id, _prflx)) = parse_stun_binding_request(&buf[..n]) else {
                continue;
            };
            let mapped = if peer.port() == target_host_port && port_offset != 0 {
                let shifted = (i32::from(peer.port()) + port_offset).clamp(1024, 65535) as u16;
                SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), shifted)
            } else {
                peer
            };
            let len = encode_stun_binding_response_stack(&tx_id, mapped, None, &mut resp);
            let _ = sock.send_to(&resp[..len], peer);
        }
    });
    (addr, stop, handle)
}

fn default_relay_session_request() -> StartSessionRequest {
    StartSessionRequest {
        app_id: 1,
        width: 1920,
        height: 1080,
        fps_x100: 6_000,
        codec: CODEC_HEVC,
        enable_hdr10: false,
        target_max_bitrate_kbps: 60_000,
        min_floor_bitrate_kbps: 3_000,
        audio_channels: 2,
        request_virtual_display: false,
        virtual_display_as_secondary: false,
        adjust_physical_display: false,
        stretch_to_fit: false,
        mtu_payload_size: 1200,
        prefer_local_cursor_channel: true,
        client_media_catalog: Some(MediaCapabilityCatalog::default_desktop_host_catalog()),
        request_mic_uplink: false,
        enable_wire_observability: false,
        observability_sample_interval: 1,
        track_id: 0,
        host_dpi_scale_percent: 100,
        allow_single_session_relay: true,
        relay_max_bitrate_kbps: 10_000,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overlay_relay_session_breaks_out_to_native_udp_and_survives_tunnel_blackhole() {
    let _stun_guard = MockStunGuard::acquire();
    let server_id = VibeIdentity::generate("host-breakout-direct").unwrap();
    let client_id = VibeIdentity::generate("ctrl-breakout-direct").unwrap();

    let (srv_tun, cli_tun) = InMemoryTunnelPair::new_pair(
        0x1101,
        0x2202,
        TransportLinkClass::MeteredRelay {
            ceiling_kbps: std::num::NonZeroU32::new(10_000),
        },
    );
    let server = VibeQuicServer::bind_with_tunnel(
        "127.0.0.1:0".parse().unwrap(),
        server_id.clone(),
        build_test_bootstrap(),
        Some(srv_tun.clone()),
    )
    .expect("bind hybrid server with relay tunnel");
    server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);
    server.update_peer_route_cost(2);

    let (s1_addr, s1_stop, s1_join) = spawn_mock_stun_responder(server.local_addr().port(), 0);
    let (s2_addr, s2_stop, s2_join) = spawn_mock_stun_responder(server.local_addr().port(), 0);
    set_test_stun_servers(Some(vec![s1_addr, s2_addr]));

    let cli_hybrid = VibeHybridUdpSocket::bind_with_tunnel(
        "127.0.0.1:0".parse().unwrap(),
        2,
        Some(cli_tun.clone()),
    )
    .unwrap();
    let ula_server_addr = encode_stateless_tunnel_ula(0x1101, 1);
    let client = VibeQuicClient::connect_with_hybrid_socket(
        cli_hybrid,
        ula_server_addr,
        &client_id,
        server_id.ed25519_pubkey,
        KeepAliveTier::ActiveStream,
    )
    .await
    .expect("connect over MeteredRelay ULA tunnel");

    assert!(!client.dual_path_race.allows_breakout());
    assert!(
        client
            .attempt_physical_p2p_breakout()
            .await
            .unwrap()
            .is_none()
    );
    let start_resp = client
        .start_session(&default_relay_session_request())
        .await
        .expect("start_session over MeteredRelay");
    assert!(start_resp.accepted);
    assert!(start_resp.p2p_rendezvous && client.dual_path_race.allows_breakout());
    assert!(client.is_currently_overlay_routed());
    assert!(server.state.relay_breaker.is_metered_relay());
    assert!(
        server.poll_abr_decision().recommended_encoder_bitrate_kbps <= 10_000,
        "MeteredRelay must cap bitrate at <= 10 Mbps prior to physical breakout"
    );

    // Frame #1 flows over the overlay tunnel.
    server
        .send_video_frame_packetized(
            0,
            1,
            VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_END_OF_FRAME,
            true,
            None,
            0,
            None,
            &[],
            &[&[0x11; 320]],
        )
        .unwrap();
    tokio::task::block_in_place(|| {
        let until = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(frame) = client.pop_reassembled_video_frame() {
                assert_eq!(frame.frame_id, 1);
                assert_eq!(frame.payload.as_ref(), &[0x11; 320]);
                break;
            }
            let remaining = until.saturating_duration_since(std::time::Instant::now());
            assert!(
                !remaining.is_zero(),
                "timed out waiting for the initial relay frame"
            );
            client.video_ready.wait(remaining);
        }
    });

    // Execute seamless Overlay-to-Native-UDP breakout!
    let breakout_addr = client
        .attempt_physical_p2p_breakout()
        .await
        .expect("breakout RPC & migration")
        .expect("must find direct physical UDP winner");
    assert_eq!(breakout_addr, server.local_addr());
    assert!(!client.is_currently_overlay_routed());
    assert_eq!(client.effective_server_addr(), server.local_addr());

    // Wait for `quinn` PATH_CHALLENGE / PATH_RESPONSE to finalize server remote_address() migration.
    for _ in 0..30 {
        if let Some(sc) = server.state.streaming_client()
            && decode_stateless_tunnel_ula(sc.conn.remote_address()).is_none()
            // QUIC publishes the address before the receive task updates the media gate.
            && !server.state.relay_breaker.is_metered_relay()
        {
            break;
        }
        let _ = client
            .connection
            .send_datagram(bytes::Bytes::from_static(&[0x09, 1]));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let srv_remote = server
        .state
        .streaming_client()
        .expect("active streaming client")
        .conn
        .remote_address();
    assert!(
        decode_stateless_tunnel_ula(srv_remote).is_none(),
        "Server QUIC connection must have migrated off ULA onto physical UDP, got {}",
        srv_remote
    );
    assert!(
        !server.state.relay_breaker.is_metered_relay(),
        "RelayCircuitBreaker must automatically lift MeteredRelay once migrated to physical UDP"
    );

    // Completely blackhole 100% of overlay tunnel traffic (`MTU = 0`) to prove zero tunnel dependency!
    srv_tun.set_simulated_path_mtu(Some(0));
    cli_tun.set_simulated_path_mtu(Some(0));

    for fid in 2..=5 {
        server
            .send_video_frame_packetized(
                0,
                fid,
                VIDEO_FLAG_END_OF_FRAME,
                false,
                None,
                0,
                None,
                &[],
                &[&[0x42; 600]],
            )
            .expect("send video frame over native physical UDP after tunnel blackhole");
    }
    let mut received_post_breakout = 0usize;
    for _ in 0..30 {
        while client.pop_reassembled_video_frame().is_some() {
            received_post_breakout += 1;
        }
        if received_post_breakout >= 4 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        received_post_breakout, 4,
        "All 4 post-breakout video frames must arrive natively with the overlay tunnel completely severed"
    );

    s1_stop.store(true, Ordering::Release);
    s2_stop.store(true, Ordering::Release);
    let _ = s1_join.join();
    let _ = s2_join.join();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overlay_relay_session_executes_symmetric_stride_multi_wave_vp01_hole_punch_breakout() {
    let _stun_guard = MockStunGuard::acquire();
    let server_id = VibeIdentity::generate("host-breakout-sym").unwrap();
    let client_id = VibeIdentity::generate("ctrl-breakout-sym").unwrap();

    let (srv_tun, cli_tun) = InMemoryTunnelPair::new_pair(
        0x3303,
        0x4404,
        TransportLinkClass::MeteredRelay {
            ceiling_kbps: std::num::NonZeroU32::new(10_000),
        },
    );
    // Ensure bound port is >= 1036 so `-6` / `-3` Symmetric Linear Increment simulation never wraps.
    let server = loop {
        let s = VibeQuicServer::bind_with_tunnel(
            "127.0.0.1:0".parse().unwrap(),
            server_id.clone(),
            build_test_bootstrap(),
            Some(srv_tun.clone()),
        )
        .unwrap();
        if s.local_addr().port() >= 1040 {
            break s;
        }
        s.shutdown();
    };
    server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);
    server.update_peer_route_cost(2);

    let real_host_port = server.local_addr().port();
    // Simulate a Symmetric Linear Increment (`+3` stride) NAT on the host:
    // STUN #1 observes `real_host_port - 6`, STUN #2 observes `real_host_port - 3`,
    // so step #1 stride prediction `(real_host_port - 3) + 3` lands directly on `real_host_port`!
    let (s1_addr, s1_stop, s1_join) = spawn_mock_stun_responder(real_host_port, -6);
    let (s2_addr, s2_stop, s2_join) = spawn_mock_stun_responder(real_host_port, -3);
    set_test_stun_servers(Some(vec![s1_addr, s2_addr]));

    let cli_hybrid = VibeHybridUdpSocket::bind_with_tunnel(
        "127.0.0.1:0".parse().unwrap(),
        2,
        Some(cli_tun.clone()),
    )
    .unwrap();
    let client = VibeQuicClient::connect_with_hybrid_socket(
        cli_hybrid,
        encode_stateless_tunnel_ula(0x3303, 1),
        &client_id,
        server_id.ed25519_pubkey,
        KeepAliveTier::ActiveStream,
    )
    .await
    .unwrap();
    let _ = client
        .start_session(&default_relay_session_request())
        .await
        .unwrap();

    // Force Phase 2 multi-socket paced `76 B` `VP01` wave hole-punching (`force_wave_punch = true`)!
    let punched_addr = client
        .attempt_physical_p2p_breakout_ex(true, true)
        .await
        .expect("symmetric stride wave punch RPC")
        .expect("stride-predicted VP01 wave punch must hit real_host_port");
    assert_eq!(punched_addr, server.local_addr());

    for _ in 0..30 {
        if let Some(sc) = server.state.streaming_client()
            && decode_stateless_tunnel_ula(sc.conn.remote_address()).is_none()
            // QUIC publishes the address before the receive task updates the media gate.
            && !server.state.relay_breaker.is_metered_relay()
        {
            break;
        }
        let _ = client
            .connection
            .send_datagram(bytes::Bytes::from_static(&[0x09, 1]));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Blackhole the tunnel and confirm live video frames arrive over the punched & adopted socket!
    srv_tun.set_simulated_path_mtu(Some(0));
    cli_tun.set_simulated_path_mtu(Some(0));
    server
        .send_video_frame_packetized(
            0,
            10,
            VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_END_OF_FRAME,
            true,
            None,
            0,
            None,
            &[],
            &[&[0x99; 480]],
        )
        .unwrap();

    let mut got_frame = false;
    for _ in 0..30 {
        if let Some(f) = client.pop_reassembled_video_frame()
            && f.frame_id == 10
        {
            got_frame = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        got_frame,
        "Video frame must deliver over the stride-punched & adopted physical UDP socket"
    );
    assert!(!server.state.relay_breaker.is_metered_relay());

    s1_stop.store(true, Ordering::Release);
    s2_stop.store(true, Ordering::Release);
    let _ = s1_join.join();
    let _ = s2_join.join();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unspecified_ipv4_server_bind_enables_dual_stack_ipv6_and_dead_pinhole_falls_back_to_tunnel()
 {
    let server_id = VibeIdentity::generate("host-dualstack-audit").unwrap();
    let client_id = VibeIdentity::generate("ctrl-dualstack-audit").unwrap();

    let (srv_tun, cli_tun) = InMemoryTunnelPair::new_pair(
        0x5505,
        0x6606,
        TransportLinkClass::MeteredRelay {
            ceiling_kbps: std::num::NonZeroU32::new(10_000),
        },
    );

    // 1. Bind `0.0.0.0:<fixed_port>` (matching `vv-host-daemon`'s `0.0.0.0:47999` bind path)
    // and verify dual-stack IPv6 `[::]:<fixed_port>` is ALSO bound and reachable on `[::1]:<port>`!
    let probe_v4 = UdpSocket::bind("0.0.0.0:0").unwrap();
    let chosen_port = probe_v4.local_addr().unwrap().port();
    drop(probe_v4);

    let server = VibeQuicServer::bind_with_tunnel(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), chosen_port),
        server_id.clone(),
        build_test_bootstrap(),
        Some(srv_tun.clone()),
    )
    .expect("bind 0.0.0.0:<fixed_port> with dual-stack IPv6");
    server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);

    if UdpSocket::bind("[::]:0").is_ok() {
        assert!(
            server.hybrid_socket().has_dual_stack_os_sockets(),
            "Binding 0.0.0.0:<fixed_port> must also bind dual-stack [::]:<fixed_port>"
        );
    }
    let v6_loopback_works = UdpSocket::bind("[::1]:0")
        .and_then(|rx| {
            let dst = rx.local_addr()?;
            rx.set_read_timeout(Some(Duration::from_millis(100)))?;
            let tx = UdpSocket::bind("[::]:0")?;
            tx.send_to(b"ping6", dst)?;
            let mut b = [0u8; 8];
            rx.recv_from(&mut b).map(|(n, _)| n == 5)
        })
        .unwrap_or(false);
    if v6_loopback_works && server.hybrid_socket().has_dual_stack_os_sockets() {
        let v6_target: SocketAddr = format!("[::1]:{}", server.local_addr().port())
            .parse()
            .unwrap();
        let status = VibeQuicClient::query_status(
            v6_target,
            &client_id,
            server_id.ed25519_pubkey,
            crate::controller_route::ControllerRoute::System,
        )
        .await
        .expect("IPv6 client must reach host bound via 0.0.0.0:<port>");
        assert!(!status.host_name.is_empty());
    }

    // 2. Verify initial MeteredRelay enforcement from frame 0 WITHOUT any manual `update_peer_route_cost(2)`!
    let cli_hybrid = VibeHybridUdpSocket::bind_with_tunnel(
        "127.0.0.1:0".parse().unwrap(),
        2,
        Some(cli_tun.clone()),
    )
    .unwrap();
    let client = VibeQuicClient::connect_with_hybrid_socket(
        cli_hybrid,
        encode_stateless_tunnel_ula(0x5505, 1),
        &client_id,
        server_id.ed25519_pubkey,
        KeepAliveTier::ActiveStream,
    )
    .await
    .unwrap();
    let _ = client
        .start_session(&default_relay_session_request())
        .await
        .unwrap();
    assert!(
        server.state.relay_breaker.is_metered_relay(),
        "Server must initialize RelayCircuitBreaker to MeteredRelay immediately on connection accept"
    );
    assert!(
        server.poll_abr_decision().recommended_encoder_bitrate_kbps <= 10_000,
        "Initial StartSession bitrate must honor 10 Mbps relay ceiling before 250ms tick"
    );

    // 3. Simulate a broken-out physical override whose NAT pinhole suddenly dies (blackhole socket),
    // and verify silent dual-channel probing cuts over to the live overlay tunnel in ~360 ms!
    tokio::time::sleep(Duration::from_millis(60)).await;
    let blackhole_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let dead_addr = blackhole_sock.local_addr().unwrap();
    client
        .hybrid_socket()
        .set_peer_route_override(client.logical_server_addr, Some(dead_addr));
    assert_eq!(client.effective_server_addr(), dead_addr);

    let cutover_t0 = std::time::Instant::now();
    for _ in 0..25 {
        tokio::time::sleep(Duration::from_millis(30)).await;
        if client
            .hybrid_socket()
            .current_peer_override_target()
            .is_none()
        {
            break;
        }
    }
    let cutover_elapsed = cutover_t0.elapsed();
    assert!(
        client
            .hybrid_socket()
            .current_peer_override_target()
            .is_none(),
        "Dead physical NAT pinhole must automatically cut over to live overlay tunnel via silent dual-channel race"
    );
    assert!(
        cutover_elapsed < Duration::from_millis(700),
        "Silent dual-channel cutover must complete in < 700 ms (got {:?}), replacing the old 1,800 ms wait",
        cutover_elapsed
    );
    assert_eq!(
        client.hybrid_socket().active_grace_physical_peer(),
        Some(dead_addr),
        "Retiring physical peer must remain open for asymmetric downlink reception during the 2s grace window"
    );

    // Confirm media resumes cleanly over the overlay tunnel after reverting!
    server
        .send_video_frame_packetized(
            0,
            77,
            VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_END_OF_FRAME,
            true,
            None,
            0,
            None,
            &[],
            &[&[0x7A; 360]],
        )
        .unwrap();
    let mut recovered = false;
    for _ in 0..30 {
        if let Some(f) = client.pop_reassembled_video_frame()
            && f.frame_id == 77
        {
            recovered = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        recovered,
        "Video stream must resume over overlay tunnel after dead-pinhole fallback"
    );

    // 4. Verify `classify_path_mtu` recognizes both `10.144.0.0/16` AND `10.126.0.0/16` as OverlayTunnel!
    assert_eq!(
        crate::transport::classify_path_mtu("10.144.10.2:47999".parse().unwrap()),
        crate::congestion::PathMtuClass::OverlayTunnel
    );
    assert_eq!(
        crate::transport::classify_path_mtu("10.126.126.2:47999".parse().unwrap()),
        crate::congestion::PathMtuClass::OverlayTunnel
    );
    server.shutdown();
}

/// Spawns a local bidirectional UDP NAT pinhole simulator between a client socket and `host_addr`
/// where `block_uplink` can be flipped atomically to simulate sudden NAT uplink pinhole expiry while
/// still letting already-in-flight `Server -> Client` downlink video frames drain to the client!
fn spawn_asymmetric_udp_nat_proxy(
    host_addr: SocketAddr,
) -> (
    SocketAddr,
    Arc<AtomicBool>,
    Arc<AtomicBool>,
    std::thread::JoinHandle<()>,
) {
    let proxy_sock = UdpSocket::bind("127.0.0.1:0").expect("bind asymmetric NAT proxy");
    let proxy_addr = proxy_sock.local_addr().unwrap();
    let _ = proxy_sock.set_read_timeout(Some(Duration::from_millis(15)));
    let block_uplink = Arc::new(AtomicBool::new(false));
    let stop = Arc::new(AtomicBool::new(false));
    let block_bg = block_uplink.clone();
    let stop_bg = stop.clone();
    let join = std::thread::spawn(move || {
        let mut last_client: Option<SocketAddr> = None;
        let mut buf = [0u8; 2048];
        while !stop_bg.load(Ordering::Acquire) {
            let Ok((n, src)) = proxy_sock.recv_from(&mut buf) else {
                continue;
            };
            if src == host_addr {
                if let Some(cli) = last_client {
                    let _ = proxy_sock.send_to(&buf[..n], cli);
                }
            } else {
                last_client = Some(src);
                if !block_bg.load(Ordering::Acquire) {
                    let _ = proxy_sock.send_to(&buf[..n], host_addr);
                }
            }
        }
    });
    (proxy_addr, block_uplink, stop, join)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn silent_dual_channel_race_preserves_zero_fps_idle_desktop_without_false_fallback() {
    let _stun_guard = MockStunGuard::acquire();
    let server_id = VibeIdentity::generate("host-0fps-dual-probe").unwrap();
    let client_id = VibeIdentity::generate("ctrl-0fps-dual-probe").unwrap();

    let (srv_tun, cli_tun) = InMemoryTunnelPair::new_pair(
        0x7707,
        0x7808,
        TransportLinkClass::MeteredRelay {
            ceiling_kbps: std::num::NonZeroU32::new(10_000),
        },
    );
    let server = VibeQuicServer::bind_with_tunnel(
        "127.0.0.1:0".parse().unwrap(),
        server_id.clone(),
        build_test_bootstrap(),
        Some(srv_tun),
    )
    .unwrap();
    server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);

    let (s1_addr, s1_stop, s1_join) = spawn_mock_stun_responder(server.local_addr().port(), 0);
    let (s2_addr, s2_stop, s2_join) = spawn_mock_stun_responder(server.local_addr().port(), 0);
    set_test_stun_servers(Some(vec![s1_addr, s2_addr]));

    let cli_hybrid =
        VibeHybridUdpSocket::bind_with_tunnel("127.0.0.1:0".parse().unwrap(), 2, Some(cli_tun))
            .unwrap();
    let client = VibeQuicClient::connect_with_hybrid_socket(
        cli_hybrid,
        encode_stateless_tunnel_ula(0x7707, 1),
        &client_id,
        server_id.ed25519_pubkey,
        KeepAliveTier::ActiveStream,
    )
    .await
    .unwrap();
    let _ = client
        .start_session(&default_relay_session_request())
        .await
        .unwrap();

    let breakout_addr = client
        .attempt_physical_p2p_breakout()
        .await
        .unwrap()
        .expect("breakout to native UDP");
    assert_eq!(breakout_addr, server.local_addr());
    for _ in 0..30 {
        if let Some(sc) = server.state.streaming_client()
            && decode_stateless_tunnel_ula(sc.conn.remote_address()).is_none()
            && server.state.path_generation.load(Ordering::Acquire) >= 1
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let gen_after_breakout = server.state.path_generation.load(Ordering::Acquire);
    assert!(gen_after_breakout >= 1);

    // Hold a completely static 0-FPS desktop for 720 ms (2x the 360 ms dead-pinhole cutover budget):
    // out-of-band 76 B VP01 probes must keep the physical link alive with ZERO false tunnel cutovers
    // and ZERO QUIC path-migration churn!
    tokio::time::sleep(Duration::from_millis(720)).await;
    assert_eq!(client.check_peer_liveness(), 0);
    assert!(
        !client.is_currently_overlay_routed(),
        "Healthy 0-FPS static desktop must remain on Physical UDP without false tunnel fallback"
    );
    assert_eq!(client.dual_race_cutovers(), 0);
    assert_eq!(
        server.state.path_generation.load(Ordering::Acquire),
        gen_after_breakout,
        "Out-of-band dual-channel STUN probes must cause zero QUIC path migrations on static desktops"
    );

    // A short data interruption should not require another public STUN lookup
    // or replacing the local port. Invalidate the primary and disable discovery.
    let before = client.hybrid_socket.physical_rebind_count();
    let local = client.hybrid_socket.os_local_addr();
    client
        .hybrid_socket
        .set_peer_route_override(client.logical_server_addr, None);
    assert!(client.is_currently_overlay_routed());
    set_test_stun_servers(Some(vec![]));
    let started = std::time::Instant::now();
    let restored = client.attempt_physical_p2p_breakout().await.unwrap();
    assert_eq!(restored, Some(server.local_addr()));
    assert_eq!(client.hybrid_socket.os_local_addr(), local);
    assert_eq!(client.hybrid_socket.physical_rebind_count(), before);
    assert!(!client.is_currently_overlay_routed());
    println!(
        "revalidated cached direct path on the existing UDP port in {:?}",
        started.elapsed()
    );

    s1_stop.store(true, Ordering::Release);
    s2_stop.store(true, Ordering::Release);
    let _ = s1_join.join();
    let _ = s2_join.join();
    server.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dual_channel_simultaneous_arrival_fences_stale_relay_tail_and_delivers_inflight_frames_in_order()
 {
    let server_id = VibeIdentity::generate("host-dual-race-hazards").unwrap();
    let client_id = VibeIdentity::generate("ctrl-dual-race-hazards").unwrap();

    let (srv_tun, cli_tun) = InMemoryTunnelPair::new_pair(
        0x8808,
        0x9909,
        TransportLinkClass::MeteredRelay {
            ceiling_kbps: std::num::NonZeroU32::new(10_000),
        },
    );
    let server = VibeQuicServer::bind_with_tunnel(
        "127.0.0.1:0".parse().unwrap(),
        server_id.clone(),
        build_test_bootstrap(),
        Some(srv_tun.clone()),
    )
    .unwrap();
    server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);

    let (proxy_addr, block_uplink, stop_proxy, join_proxy) =
        spawn_asymmetric_udp_nat_proxy(server.local_addr());

    let cli_hybrid =
        VibeHybridUdpSocket::bind_with_tunnel("127.0.0.1:0".parse().unwrap(), 2, Some(cli_tun))
            .unwrap();
    let client = VibeQuicClient::connect_with_hybrid_socket(
        cli_hybrid,
        encode_stateless_tunnel_ula(0x8808, 1),
        &client_id,
        server_id.ed25519_pubkey,
        KeepAliveTier::ActiveStream,
    )
    .await
    .unwrap();
    let _ = client
        .start_session(&default_relay_session_request())
        .await
        .unwrap();

    // 1. Migrate Client from Tunnel (`epoch = 1`) -> Physical NAT Proxy (`proxy_addr`).
    let punched_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    client
        .migrate_with_adopted_socket(punched_sock, proxy_addr)
        .await
        .expect("migrate onto physical NAT proxy");
    assert_eq!(
        client.hybrid_socket().current_tunnel_epoch(),
        2,
        "Breaking out off Tunnel epoch 1 must fence Client tunnel_epoch to 2"
    );

    for _ in 0..30 {
        if let Some(sc) = server.state.streaming_client()
            && crate::transport_ula::unmap_v4_socket_addr(sc.conn.remote_address()) == proxy_addr
            && server.state.path_generation.load(Ordering::Acquire) >= 1
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        crate::transport_ula::unmap_v4_socket_addr(
            server
                .state
                .streaming_client()
                .unwrap()
                .conn
                .remote_address()
        ),
        proxy_addr
    );

    // Hazard #1 Check: Inject a delayed pre-breakout (`epoch = 1`) short-header packet arriving late
    // from the slow relay AFTER Server already migrated to Physical UDP. `AtomicPeerEpochFilter` must
    // drop it at the socket boundary (`stale_tunnel_epoch_drops` increments) so Server cannot be yanked back!
    let stale_before = server.hybrid_socket().stale_tunnel_epoch_drops();
    srv_tun.inject_raw_inbound_for_test(0x9909, 1, bytes::Bytes::from_static(&[0x45; 64]));
    // Trigger server tunnel poll via a valid frame/tick and confirm stale packet was fenced.
    server
        .send_video_frame_packetized(
            0,
            1,
            VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_END_OF_FRAME,
            true,
            None,
            0,
            None,
            &[],
            &[&[0x10; 320]],
        )
        .unwrap();
    for _ in 0..25 {
        if client.pop_reassembled_video_frame().is_some()
            && server.hybrid_socket().stale_tunnel_epoch_drops() > stale_before
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        server.hybrid_socket().stale_tunnel_epoch_drops() > stale_before,
        "Delayed pre-breakout relay packet (epoch=1) must be fenced & dropped at AtomicPeerEpochFilter"
    );
    assert_eq!(
        crate::transport_ula::unmap_v4_socket_addr(
            server
                .state
                .streaming_client()
                .unwrap()
                .conn
                .remote_address()
        ),
        proxy_addr,
        "Server must remain pinned to Physical UDP despite late slow-relay tail arrival"
    );

    // Hazard #2 Check: Cross-path RTT step-down arrival inversion (fast Physical P-frame #3 arrives
    // 45 ms BEFORE slow Tunnel P-frame #2 — exceeding the normal 4 ms reorder timeout by >10x!).
    {
        use crate::dgram_video::VideoShardHeader;
        let now = std::time::Instant::now();
        let mut reasm = crate::reassembler::VideoFrameReassembler::new();
        reasm.arm_cross_path_reorder_window(now);
        let mk_hdr = |fid: u32, flags: u8| VideoShardHeader {
            flags,
            epoch_and_ltr: 0x10,
            track_id: 0,
            shard_idx: 0,
            frame_id: fid,
            data_shards: 1,
            parity_shards: 0,
            reserved: 0,
            tw_seq: fid,
            send_ts_us: (fid as u64) * 16_666,
        };
        let mk_stripe = |tag: u8| -> [u8; 64] {
            let mut s = [tag; 64];
            s[0..4].copy_from_slice(&60u32.to_le_bytes());
            s
        };
        assert_eq!(
            reasm
                .push_decoded_shard_ordered_at(
                    mk_hdr(1, VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_END_OF_FRAME),
                    &mk_stripe(1),
                    now
                )
                .len(),
            1
        );
        // Fast-path frame #3 arrives early at +5 ms while slow-path frame #2 doesn't arrive until +50 ms:
        assert!(
            reasm
                .push_decoded_shard_ordered_at(
                    mk_hdr(3, VIDEO_FLAG_END_OF_FRAME),
                    &mk_stripe(3),
                    now + Duration::from_millis(5)
                )
                .is_empty()
        );
        reasm.flush_expired_holds_at(now + Duration::from_millis(45));
        assert!(
            !reasm.needs_ltr_repair(0),
            "Cross-path reorder window must not trigger false 4 ms loss repair while slow-path predecessor is in flight"
        );
        let flushed = reasm.push_decoded_shard_ordered_at(
            mk_hdr(2, VIDEO_FLAG_END_OF_FRAME),
            &mk_stripe(2),
            now + Duration::from_millis(50),
        );
        let delivered_ids: Vec<u32> = flushed.iter().map(|f| f.frame_id).collect();
        assert_eq!(
            delivered_ids,
            vec![2, 3],
            "Inverted dual-channel frames must release in exact causal decode order [2, 3]"
        );
        // Duplicate copy of frame #2 arriving on the second channel must be silently deduplicated:
        assert!(
            reasm
                .push_decoded_shard_ordered_at(
                    mk_hdr(2, VIDEO_FLAG_END_OF_FRAME),
                    &mk_stripe(2),
                    now + Duration::from_millis(55)
                )
                .is_empty()
        );
    }

    // If both paths go quiet, an expired timer alone must not move the
    // connection onto the unavailable backup. It may recover on either one.
    srv_tun.set_simulated_path_mtu(Some(1));
    block_uplink.store(true, Ordering::Release);
    tokio::time::sleep(Duration::from_millis(900)).await;
    let stayed_on_primary = !client.is_currently_overlay_routed();
    let premature_switches = client.dual_race_cutovers();
    srv_tun.set_simulated_path_mtu(None);
    if !stayed_on_primary || premature_switches != 0 {
        stop_proxy.store(true, Ordering::Release);
        let _ = join_proxy.join();
        server.shutdown();
        panic!("unresponsive backup displaced the physical route");
    }

    // Hazard #3 Check: Cut Client -> Server physical uplink (`block_uplink = true`), wait for
    // `DualPathRaceController` to cut Client TX over to Tunnel (~360 ms), and BEFORE Server finishes
    // migrating its remote_address() off `proxy_addr` (or simultaneously across both channels), verify
    // an in-flight Physical downlink frame (#50) AND the subsequent Tunnel downlink frame (#51) BOTH
    // deliver in order `[50, 51]` via the 2,000 ms asymmetric Physical RX grace window!
    block_uplink.store(true, Ordering::Release);
    for _ in 0..25 {
        tokio::time::sleep(Duration::from_millis(30)).await;
        if client.is_currently_overlay_routed() {
            break;
        }
    }
    assert!(
        client.is_currently_overlay_routed(),
        "Asymmetric physical uplink loss must cut Client TX over to Tunnel within ~360 ms"
    );
    assert_eq!(client.dual_race_cutovers(), 1);
    assert_eq!(
        client.hybrid_socket().active_grace_physical_peer(),
        Some(proxy_addr),
        "Asymmetric Physical RX grace window must stay open for `proxy_addr` right after TX cutover"
    );

    // Wait for Server to migrate to Tunnel (`epoch = 3`), while testing simultaneous physical-grace + tunnel RX!
    // First inject a real QUIC video frame (#2) before or across Server migration:
    server
        .send_video_frame_packetized(
            0,
            2,
            VIDEO_FLAG_END_OF_FRAME,
            false,
            None,
            0,
            None,
            &[],
            &[&[0x20; 360]],
        )
        .unwrap();
    for _ in 0..25 {
        if let Some(sc) = server.state.streaming_client()
            && decode_stateless_tunnel_ula(sc.conn.remote_address()).is_some()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        decode_stateless_tunnel_ula(
            server
                .state
                .streaming_client()
                .unwrap()
                .conn
                .remote_address()
        )
        .is_some(),
        "Server must migrate cleanly onto fenced Tunnel epoch >= 3"
    );
    server
        .send_video_frame_packetized(
            0,
            3,
            VIDEO_FLAG_END_OF_FRAME,
            false,
            None,
            0,
            None,
            &[],
            &[&[0x30; 360]],
        )
        .unwrap();

    let mut post_cutover_ids = Vec::new();
    for _ in 0..30 {
        while let Some(f) = client.pop_reassembled_video_frame() {
            post_cutover_ids.push(f.frame_id);
        }
        if post_cutover_ids.len() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        post_cutover_ids,
        vec![2, 3],
        "Both in-flight Physical downlink frame (#2) and post-cutover Tunnel frame (#3) must arrive in exact order without P-frame chain break"
    );

    stop_proxy.store(true, Ordering::Release);
    let _ = join_proxy.join();
    server.shutdown();
}

#[test]
fn older_start_response_does_not_opt_in_to_rendezvous() {
    use prost::Message;
    let old = crate::protocol::StartSessionResponse::decode(&[0x08u8, 1, 0x10, 5][..]).unwrap();
    assert!(old.accepted);
    assert!(!old.p2p_rendezvous);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn direct_overlay_does_not_start_a_second_punch_but_relay_can_upgrade() {
    let _stun_guard = MockStunGuard::acquire();
    let server_id = VibeIdentity::generate("host-stable-overlay").unwrap();
    let client_id = VibeIdentity::generate("ctrl-stable-overlay").unwrap();

    let (srv_tun, cli_tun) =
        InMemoryTunnelPair::new_pair(0x7707, 0x7808, TransportLinkClass::PunchedP2p);
    let server = VibeQuicServer::bind_with_tunnel(
        "127.0.0.1:0".parse().unwrap(),
        server_id.clone(),
        build_test_bootstrap(),
        Some(srv_tun),
    )
    .unwrap();
    server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);

    set_test_stun_servers(Some(vec![]));
    let cli_hybrid = VibeHybridUdpSocket::bind_with_tunnel(
        "127.0.0.1:0".parse().unwrap(),
        2,
        Some(cli_tun.clone()),
    )
    .unwrap();
    let client = VibeQuicClient::connect_with_hybrid_socket(
        cli_hybrid,
        encode_stateless_tunnel_ula(0x7707, 1),
        &client_id,
        server_id.ed25519_pubkey,
        KeepAliveTier::ActiveStream,
    )
    .await
    .unwrap();
    let _ = client
        .start_session(&default_relay_session_request())
        .await
        .unwrap();

    assert!(client.is_currently_overlay_routed());
    assert!(
        !client.dual_path_race.allows_breakout(),
        "a live P2P route already exists"
    );
    cli_tun.set_link_profile(
        TransportLinkClass::MeteredRelay { ceiling_kbps: None },
        None,
    );
    assert!(client.dual_path_race.allows_breakout());
    cli_tun.set_link_profile(
        TransportLinkClass::PunchedP2p,
        Some(Duration::from_millis(17)),
    );
    assert!(!client.dual_path_race.allows_breakout());
    assert_eq!(client.dual_race_cutovers(), 0);

    check_superseded_probe(&client, &cli_tun, server_id.ed25519_pubkey).await;

    // A result generated on the old network can finish after the new
    // network has already reset its backoff. It must not consume a retry.
    cli_tun.set_link_profile(
        TransportLinkClass::MeteredRelay { ceiling_kbps: None },
        None,
    );
    let stale = crate::nat_rendezvous::ClientBreakoutHandle::from_client(&client);
    client.breakout_in_flight.store(true, Ordering::Release);
    client.notify_path_handover_with_addr(101, 1, None).unwrap();
    client.dual_path_race.start_attempt(stale);
    tokio::time::timeout(Duration::from_millis(500), async {
        while client.breakout_in_flight.load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("obsolete attempt did not exit");
    assert!(
        client.dual_path_race.allow_background_breakout_now(),
        "obsolete probe imposed its backoff on the replacement network"
    );

    // The migration control stream can finish after another handover.
    // A late completion must not replace the newer network's cache entry.
    let retired = crate::nat_rendezvous::ClientBreakoutHandle::from_client(&client);
    client.notify_path_handover_with_addr(102, 2, None).unwrap();
    client.notify_path_handover_with_addr(103, 3, None).unwrap();
    let cache = &crate::nat_rendezvous::GLOBAL_BREAKOUT_COORDINATOR.route_cache;
    let addr = |port| crate::nat_candidates::DirectCandidate {
        addr: SocketAddr::from(([192, 168, 1, 50], port)),
        kind: crate::nat_candidates::CandidateKind::LanDirect,
        route_cost: 0,
        probe_budget_ms: 80,
    };
    assert!(cache.remember(server_id.ed25519_pubkey, addr(47999), 900, 1, 103));
    retired.cache_path(addr(48000), 800, 101);
    assert!(
        cache.on_network(&server_id.ed25519_pubkey, 103).is_some(),
        "late migration completion evicted the newer route"
    );
    cache.invalidate(&server_id.ed25519_pubkey);
    server.shutdown();
}

async fn check_superseded_probe(
    client: &VibeQuicClient,
    cli_tun: &InMemoryTunnelPair,
    peer: [u8; 32],
) {
    // Let a fresh session publish a verified route while the previous
    // session's cached endpoint is still waiting for a probe response.
    client.dual_path_race.configure_stream(false);
    cli_tun.set_link_profile(
        TransportLinkClass::MeteredRelay { ceiling_kbps: None },
        None,
    );
    let prior = crate::nat_rendezvous::ClientBreakoutHandle::from_client(client);
    let hints = &crate::nat_rendezvous::GLOBAL_BREAKOUT_COORDINATOR.route_cache;
    let silent = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let cand = crate::nat_candidates::DirectCandidate {
        addr: silent.local_addr().unwrap(),
        kind: crate::nat_candidates::CandidateKind::LanDirect,
        route_cost: 0,
        probe_budget_ms: 80,
    };
    let network = crate::nat_rendezvous::route_hint_scope(None, prior.last_network_hint);
    assert!(hints.remember(peer, cand, 60_000, 1, network));
    let (failed, ()) = tokio::join!(prior.run_breakout_inner(true, false), async {
        let mut msg = [0; 128];
        tokio::time::timeout(Duration::from_secs(2), silent.recv_from(&mut msg))
            .await
            .expect("warm route was never probed")
            .unwrap();
        assert!(hints.remember(peer, cand, 500, 2, network.wrapping_add(1)));
        cli_tun.set_link_profile(TransportLinkClass::PunchedP2p, None);
    });
    assert!(failed.unwrap().is_none());
    assert!(
        hints.on_network(&peer, network.wrapping_add(1)).is_some(),
        "late probe timeout evicted the replacement network's verified route"
    );
    hints.invalidate(&peer);
    client.dual_path_race.configure_stream(true);
}
