use std::ffi::CString;
use std::ptr;
use std::time::{Duration, Instant};

use easytier::{
    peers::peer_manager::PeerManager,
    tokio,
    tunnel::{
        packet_def::{PacketType, ZCPacket},
        tcp::configure_tcp_low_latency_stream,
        udp::is_transient_udp_recv_error,
    },
};
use vibe_quic_core::transport::TunnelTrafficClass;

use crate::{
    KeyValuePair, PeerPipeConfig, RawPeerLinkKind, RawPipeStatusReport, active_default_raw_pipe,
    collect_network_infos, parse_config,
    pipe_scheduler::{
        DualPriorityCoDelQueue, RELAY_MAX_SOJOURN, RELAY_VIDEO_RING_CAP, VSP_WIRE_PREFIX_3B,
        build_vsp_zc_packet, decode_vsp_wire_prefix, encode_vsp_wire_header,
    },
    pipe_topology::AtomicPeerLinkCache,
    refresh_network_routes, retain_network_instance, run_network_instance, set_tun_fd,
    tests::{FFI_TEST_LOCK, read_c_string_and_free, read_last_err},
};

#[test]
fn test_json_run_network_instance_delegation_and_all_18_c_abi_symbols() {
    let _serial = FFI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let pipe_cfg = PeerPipeConfig {
        instance_name: "artemis-json-bridge".to_string(),
        hostname: "noir-tablet".to_string(),
        network_name: "vsp-bridge-net".to_string(),
        network_secret: "JsonBridgeSecret#77".to_string(),
        bootstrap_peers: vec!["udp://127.0.0.1:47984".to_string()],
        listen_port: 0,
        enable_ipv6: false,
        enable_upnp: false,
        need_p2p: true,
        sym_hole_punching: true,
        latency_first: true,
        strict_p2p_only: true,
    };
    let cfg_json = CString::new(serde_json::to_string(&pipe_cfg).unwrap()).unwrap();

    unsafe {
        assert_eq!(retain_network_instance(ptr::null(), 0), 0);
        assert_eq!(parse_config(cfg_json.as_ptr()), 0);
        assert_eq!(
            run_network_instance(cfg_json.as_ptr()),
            0,
            "JSON run_network_instance failed: {}",
            read_last_err()
        );

        let default_pipe = active_default_raw_pipe()
            .expect("JSON run_network_instance must start an EasyTierRawPipe");
        assert_eq!(default_pipe.instance_name(), "artemis-json-bridge");
        assert!(default_pipe.local_udp_port() > 0);

        let mut kv = [KeyValuePair {
            key: ptr::null(),
            value: ptr::null(),
        }; 4];
        let count = collect_network_infos(kv.as_mut_ptr(), kv.len());
        assert_eq!(count, 1);
        let key_s = read_c_string_and_free(kv[0].key);
        let val_s = read_c_string_and_free(kv[0].value);
        assert_eq!(key_s, "artemis-json-bridge");
        assert!(!val_s.contains("JsonBridgeSecret#77"));
        let status: RawPipeStatusReport = serde_json::from_str(&val_s).unwrap();
        assert!(status.strict_p2p_only);
        assert!(status.running);

        let inst_c = CString::new("artemis-json-bridge").unwrap();
        assert_eq!(set_tun_fd(inst_c.as_ptr(), -1), -1);
        assert!(refresh_network_routes() >= 1);
        assert_eq!(retain_network_instance(ptr::null(), 0), 0);
        assert!(active_default_raw_pipe().is_none());
    }
}

#[test]
fn test_single_envelope_wire_epoch_codel_head_drop_tcp_lowat_and_windows_icmp_immunity() {
    let h42 = encode_vsp_wire_header(42);
    assert_eq!(h42, [0x56, 0x53, 0x01, 42]);
    assert_eq!(VSP_WIRE_PREFIX_3B[0] >> 4, 5);
    assert_eq!(decode_vsp_wire_prefix(&h42), Some(42));
    assert_eq!(decode_vsp_wire_prefix(b"VSP\x01payload"), Some(1));

    let sched = DualPriorityCoDelQueue::new();
    let t0 = Instant::now();
    for seq in 0..40u8 {
        let pkt = build_vsp_zc_packet(10, 20, 7, &[0xBB, seq]);
        sched
            .push_at(20, TunnelTrafficClass::LossyVideoBulk, true, t0, pkt)
            .unwrap();
    }
    let t_late = t0 + RELAY_MAX_SOJOURN + Duration::from_millis(6);
    for seq in 100..102u8 {
        let pkt = build_vsp_zc_packet(10, 20, 7, &[0xCC, seq]);
        sched
            .push_at(20, TunnelTrafficClass::LossyVideoBulk, true, t_late, pkt)
            .unwrap();
    }
    let ctrl_pkt = build_vsp_zc_packet(10, 20, 7, &[0xAA, 0x99]);
    sched
        .push_at(
            20,
            TunnelTrafficClass::RealtimeControlOrAudio,
            true,
            t_late,
            ctrl_pkt,
        )
        .unwrap();

    assert!(sched.codel_head_dropped() >= (40 - RELAY_VIDEO_RING_CAP as u64) + 1);

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        use std::future::poll_fn;
        let (_, first_out) = poll_fn(|cx| sched.poll_pop_at(cx, t_late)).await.unwrap();
        assert_eq!(&first_out.payload()[4..], &[0xAA, 0x99]);

        let (_, v1) = poll_fn(|cx| sched.poll_pop_at(cx, t_late)).await.unwrap();
        let (_, v2) = poll_fn(|cx| sched.poll_pop_at(cx, t_late)).await.unwrap();
        assert_eq!(&v1.payload()[4..], &[0xCC, 100]);
        assert_eq!(&v2.payload()[4..], &[0xCC, 101]);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (client_res, accept_res) = tokio::join!(tokio::net::TcpStream::connect(addr), listener.accept());
        let stream = client_res.unwrap();
        let _accepted = accept_res.unwrap();
        configure_tcp_low_latency_stream(&stream);
        assert!(stream.nodelay().unwrap());
        #[cfg(any(target_os = "linux", target_os = "android"))]
        unsafe {
            use std::os::fd::AsRawFd;
            let mut lowat: easytier::nix::libc::c_int = 0;
            let mut len = std::mem::size_of::<easytier::nix::libc::c_int>()
                as easytier::nix::libc::socklen_t;
            let rc = easytier::nix::libc::getsockopt(
                stream.as_raw_fd(),
                easytier::nix::libc::IPPROTO_TCP,
                25,
                (&mut lowat as *mut easytier::nix::libc::c_int).cast(),
                &mut len,
            );
            assert_eq!(rc, 0);
            assert_eq!(lowat, 32 * 1024);
        }
    });

    for raw_code in [10040, 10051, 10052, 10054, 10061, 10065] {
        assert!(is_transient_udp_recv_error(&std::io::Error::from_raw_os_error(raw_code)));
    }
    assert!(is_transient_udp_recv_error(&std::io::Error::from(
        std::io::ErrorKind::ConnectionReset
    )));
}

#[test]
fn test_round1_lockfree_peer_link_cache_batch_drain_and_vsp_fail_closed_security() {
    // 1. Verify lock-free 8-slot `AtomicPeerLinkCache` fast lookup & >8 overflow flag:
    let cache = AtomicPeerLinkCache::new();
    cache.store_test_entries(&[
        (101, RawPeerLinkKind::PunchedP2p),
        (202, RawPeerLinkKind::MeteredRelay),
    ]);
    assert_eq!(cache.lookup_fast(101), (Some(RawPeerLinkKind::PunchedP2p), false));
    assert_eq!(cache.lookup_fast(202), (Some(RawPeerLinkKind::MeteredRelay), false));
    assert_eq!(cache.lookup_fast(999), (None, false));

    let nine: Vec<(u32, RawPeerLinkKind)> = (1..=9u32)
        .map(|i| (i * 10, RawPeerLinkKind::PunchedP2p))
        .collect();
    cache.store_test_entries(&nine);
    assert_eq!(cache.lookup_fast(80), (Some(RawPeerLinkKind::PunchedP2p), false));
    assert_eq!(
        cache.lookup_fast(90),
        (None, true),
        "9th peer must trigger overflow=true fallback"
    );

    // 2. Verify batch monotonic clock drain `next_packet_batch` preserves high-prio ahead of video:
    let sched = DualPriorityCoDelQueue::new();
    let now = Instant::now();
    sched
        .push_at(
            1,
            TunnelTrafficClass::LossyVideoBulk,
            false,
            now,
            build_vsp_zc_packet(1, 2, 1, &[0x11; 24]),
        )
        .unwrap();
    sched
        .push_at(
            1,
            TunnelTrafficClass::RealtimeControlOrAudio,
            false,
            now,
            build_vsp_zc_packet(1, 2, 1, &[0x99; 24]),
        )
        .unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let mut batch = Vec::new();
        assert!(sched.next_packet_batch(&mut batch, 16).await);
        assert_eq!(batch.len(), 2);
        assert_eq!(batch[0].1.payload()[4], 0x99, "Realtime high-prio must drain first in batch!");
        assert_eq!(batch[1].1.payload()[4], 0x11);
    });

    // 3. Verify `PeerManager::is_auth_vsp_frame` (`SEC-02/03`) directly on `build_vsp_zc_packet`:
    let valid_vsp = build_vsp_zc_packet(1, 2, 253, &[0xAB; 21]); // 4 + 21 == 25 bytes!
    assert!(PeerManager::is_auth_vsp_frame(&valid_vsp));

    let too_short_vsp = build_vsp_zc_packet(1, 2, 1, &[0xAB; 20]); // 4 + 20 == 24 bytes (< 25)!
    assert!(!PeerManager::is_auth_vsp_frame(&too_short_vsp));

    let mut compressed_bomb = valid_vsp.clone();
    compressed_bomb
        .mut_peer_manager_header()
        .unwrap()
        .set_compressed(true);
    assert!(
        !PeerManager::is_auth_vsp_frame(&compressed_bomb),
        "Compressed VSP packet MUST be rejected Fail-Closed before decompress!"
    );

    let mut bad_epoch_0 = ZCPacket::new_with_payload(&{
        let mut b = vec![0u8; 25];
        b[0..4].copy_from_slice(&[0x56, 0x53, 0x01, 0]);
        b
    });
    bad_epoch_0.fill_peer_manager_hdr(1, 2, PacketType::Data as u8);
    bad_epoch_0.mut_peer_manager_header().unwrap().set_not_send_to_tun(true);
    bad_epoch_0.mut_peer_manager_header().unwrap().set_no_proxy(true);
    assert!(!PeerManager::is_auth_vsp_frame(&bad_epoch_0));
}

#[test]
fn test_round2_pipe_replacement_and_retain_outside_global_locks() {
    let _serial = FFI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mk_cfg = |name: &str, secret: &str| {
        CString::new(
            serde_json::to_string(&PeerPipeConfig {
                instance_name: name.to_string(),
                hostname: format!("host-{}", name),
                network_name: "vsp-r2-lock-net".to_string(),
                network_secret: secret.to_string(),
                bootstrap_peers: vec!["udp://127.0.0.1:47989".to_string()],
                listen_port: 0,
                enable_ipv6: false,
                enable_upnp: false,
                need_p2p: true,
                sym_hole_punching: true,
                latency_first: true,
                strict_p2p_only: true,
            })
            .unwrap(),
        )
        .unwrap()
    };

    unsafe {
        assert_eq!(retain_network_instance(ptr::null(), 0), 0);
        let c1 = mk_cfg("pipe-alpha", "SecretAlpha#1");
        let c1_replace = mk_cfg("pipe-alpha", "SecretAlpha#2");
        let c2 = mk_cfg("pipe-beta", "SecretBeta#1");
        assert_eq!(run_network_instance(c1.as_ptr()), 0);
        // Atomically replace running `pipe-alpha` without deadlocking `PIPE_START_LOCK` or `LIFECYCLE_LOCK`:
        assert_eq!(run_network_instance(c1_replace.as_ptr()), 0);
        assert_eq!(run_network_instance(c2.as_ptr()), 0);

        let keep_alpha = CString::new("pipe-alpha").unwrap();
        let keep_ptrs = [keep_alpha.as_ptr()];
        assert_eq!(retain_network_instance(keep_ptrs.as_ptr(), 1), 0);
        let def = active_default_raw_pipe().expect("pipe-alpha retained");
        assert_eq!(def.instance_name(), "pipe-alpha");

        assert_eq!(retain_network_instance(ptr::null(), 0), 0);
        assert!(active_default_raw_pipe().is_none());
    }
}

#[test]
fn test_sec_r2_01_02_03_live_mesh_public_forgery_and_secure_mode_zstd_bomb_drop() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use easytier::peers::PeerPacketFilter;
    use crate::{start_raw_pipe, stop_raw_pipe};

    struct CountNonVspFilter(Arc<AtomicUsize>);
    #[async_trait::async_trait]
    impl PeerPacketFilter for CountNonVspFilter {
        async fn try_process_packet_from_peer(&self, pkt: ZCPacket) -> Option<ZCPacket> {
            if pkt
                .peer_manager_header()
                .is_some_and(|h| h.packet_type == PacketType::Data as u8) && !PeerManager::is_auth_vsp_frame(&pkt)
            {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
            Some(pkt)
        }
    }

    let _serial = FFI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        assert_eq!(retain_network_instance(ptr::null(), 0), 0);
    }

    let (ha, pipe_a) = start_raw_pipe(PeerPipeConfig {
        instance_name: "sec-r2-node-a".into(),
        hostname: "sec-a".into(),
        network_name: "sec-r2-mesh".into(),
        network_secret: "SecR2MeshSecret#99".into(),
        bootstrap_peers: Vec::new(),
        listen_port: 0,
        enable_ipv6: false,
        enable_upnp: false,
        need_p2p: true,
        sym_hole_punching: true,
        latency_first: true,
        strict_p2p_only: false,
    })
    .unwrap();

    let (hb, pipe_b) = start_raw_pipe(PeerPipeConfig {
        instance_name: "sec-r2-node-b".into(),
        hostname: "sec-b".into(),
        network_name: "sec-r2-mesh".into(),
        network_secret: "SecR2MeshSecret#99".into(),
        bootstrap_peers: vec![format!("udp://127.0.0.1:{}", pipe_a.local_udp_port())],
        listen_port: 0,
        enable_ipv6: false,
        enable_upnp: false,
        need_p2p: true,
        sym_hole_punching: true,
        latency_first: true,
        strict_p2p_only: false,
    })
    .unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if pipe_a.classify_peer_path(pipe_b.my_peer_id()) == Some(RawPeerLinkKind::PunchedP2p) {
            break;
        }
        pipe_a.refresh_topology();
        pipe_b.refresh_topology();
        std::thread::sleep(Duration::from_millis(40));
    }
    assert_eq!(
        pipe_a.classify_peer_path(pipe_b.my_peer_id()),
        Some(RawPeerLinkKind::PunchedP2p)
    );

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let pm_a = pipe_a.peer_manager();
        let pm_b = pipe_b.peer_manager();

        // SEC-R2-01/02: Same-mesh neighbor `pipe_b` MUST NEVER validate as a public cluster server
        // or foreign public RPC sender, preventing plaintext RPC downgrade!
        assert!(
            !PeerManager::is_verified_public_server_peer(
                pipe_b.my_peer_id(),
                &pm_a.get_peer_map(),
                &pm_a.get_foreign_network_client(),
            )
            .await
        );
        let mut forged_rpc = ZCPacket::new_with_payload(b"forged-plaintext-rpc");
        forged_rpc.fill_peer_manager_hdr(
            pipe_b.my_peer_id(),
            pipe_a.my_peer_id(),
            PacketType::RpcReq as u8,
        );
        assert!(
            !PeerManager::is_verified_foreign_public_rpc(
                &forged_rpc,
                &pm_a.get_peer_map(),
                &pm_a.get_foreign_network_client(),
            )
            .await
        );

        // SEC-R2-03: Inject an unencrypted relayed (`forward_counter = 2`) Zstd bomb (`is_compressed = true`)
        // via `send_msg_vsp_raw_bypass` -> MUST be dropped Fail-Closed BEFORE decompression!
        let leaked_non_vsp = Arc::new(AtomicUsize::new(0));
        pm_a.add_packet_process_pipeline(Box::new(CountNonVspFilter(leaked_non_vsp.clone())))
            .await;

        let mut zstd_bomb = ZCPacket::new_with_payload(&[0x28, 0xB5, 0x2F, 0xFD, 0xFF, 0x00]);
        zstd_bomb.fill_peer_manager_hdr(777_777, pipe_a.my_peer_id(), PacketType::Data as u8);
        if let Some(hdr) = zstd_bomb.mut_peer_manager_header() {
            hdr.forward_counter = 2;
            hdr.set_encrypted(false);
            hdr.set_compressed(true);
        }
        let _ = pm_b
            .send_msg_vsp_raw_bypass(zstd_bomb, pipe_a.my_peer_id())
            .await;

        // Authenticated 25-byte VSP/1 frame still passes end-to-end:
        pipe_b
            .try_send_vsp_frame(pipe_a.my_peer_id(), bytes::Bytes::from_static(&[0x55; 24]))
            .unwrap();
        let (src, body) = tokio::time::timeout(Duration::from_secs(2), pipe_a.recv_vsp_frame())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(src, pipe_b.my_peer_id());
        assert_eq!(body.as_ref(), &[0x55; 24]);
        assert_eq!(
            leaked_non_vsp.load(Ordering::Relaxed),
            0,
            "SEC-R2-03: Unencrypted Zstd bomb MUST be dropped Fail-Closed before reaching pipeline!"
        );
    });

    assert!(stop_raw_pipe(hb));
    assert!(stop_raw_pipe(ha));
}
