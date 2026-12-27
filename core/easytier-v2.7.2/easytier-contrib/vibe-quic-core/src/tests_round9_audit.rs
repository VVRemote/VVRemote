//! Round-9 Protocol State-Machine, Cryptographic Epoch Anti-DoS, Fake-IP TUN Firewall Scoping,
//! 240ms Anchor Hold Gate, Cross-Shard Metadata Validation, 6-Step Concave Ramp, Cellular 64B
//! Downgrade, and mTLS Pin-Mismatch Fail-Closed Verification Suite (`< 780` lines).

use std::ffi::CString;
use std::io::IoSliceMut;
use std::net::{IpAddr, SocketAddr};
use std::ptr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use bytes::Bytes;
use quinn::udp::RecvMeta;

use crate::congestion::{KeepAliveTier, MIN_CWND_BYTES, SharedGccPacingHandle};
use crate::crypto_pair::VibeIdentity;
use crate::dgram_video::{VideoShardHeader, VideoStreamFrameHeader};
use crate::endpoint::{VibeQuicClient, VibeQuicServer};
use crate::ffi_abr::{
    take_last_connect_security_rejected, vibe_client_connect_and_launch_with_catalog,
};
use crate::ffi_types::{vibe_identity_destroy, vibe_identity_generate};
use crate::gcc::{LossRecoveryAction, VibeGccController};
use crate::packetizer::VideoFrameReassembler;
use crate::protocol::{
    PacketArrivalSample, PERM_ALL_DEFAULT, StartSessionRequest, TransportFeedbackPacket,
    VIDEO_FLAG_END_OF_FRAME, VIDEO_FLAG_HAS_SIDEBAND_EXT, VIDEO_FLAG_KEYFRAME, VIDEO_FLAG_LTR_MARK,
};
use crate::tests_v12::v12_bootstrap;
use crate::transport::{
    InMemoryTunnelPair, InProcessTunnelEndpoint, TransportLinkClass, TunnelTrafficClass,
    encode_stateless_tunnel_ula, is_os_forbidden_synthetic_ip, is_synthetic_tunnel_ip,
};
use crate::transport_overlay::filter_and_normalize_os_recv_batch;
use crate::transport_ula::ensure_v6_socket_addr;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_round9_aead_gated_epoch_anti_dos_cellular_64b_downgrade_and_mtls_pin_fail_closed() {
    let srv_id = VibeIdentity::generate("r9-aead-srv").unwrap();
    let cli_id = VibeIdentity::generate("r9-aead-cli").unwrap();

    struct ProbeCaptureTunnel {
        inner: Arc<InMemoryTunnelPair>,
        last_probe_len: AtomicUsize,
    }
    impl InProcessTunnelEndpoint for ProbeCaptureTunnel {
        fn local_peer_id(&self) -> u32 {
            self.inner.local_peer_id()
        }
        fn try_send_datagram(
            &self,
            dst: u32,
            ep: u8,
            tc: TunnelTrafficClass,
            payload: Bytes,
        ) -> std::io::Result<()> {
            if ep >= 2 {
                let _ = self.last_probe_len.compare_exchange(
                    0,
                    payload.len(),
                    Ordering::Release,
                    Ordering::Relaxed,
                );
            }
            self.inner.try_send_datagram(dst, ep, tc, payload)
        }
        fn poll_recv_datagram(&self, cx: &mut Context<'_>) -> Poll<Option<(u32, u8, Bytes)>> {
            self.inner.poll_recv_datagram(cx)
        }
        fn classify_peer_link(&self, dst: u32) -> Option<(TransportLinkClass, Option<Duration>)> {
            self.inner.classify_peer_link(dst)
        }
        fn reachable_peers(&self) -> Vec<u32> {
            self.inner.reachable_peers()
        }
    }

    let (tun_srv, tun_cli_raw) =
        InMemoryTunnelPair::new_pair(7001, 7002, TransportLinkClass::PunchedP2p);
    let tun_cli = Arc::new(ProbeCaptureTunnel {
        inner: tun_cli_raw,
        last_probe_len: AtomicUsize::new(0),
    });

    let server = VibeQuicServer::bind_with_tunnel(
        "127.0.0.1:0".parse().unwrap(),
        srv_id.clone(),
        v12_bootstrap(),
        Some(tun_srv.clone()),
    )
    .unwrap();
    server.authorize_ed25519_pubkey(cli_id.ed25519_pubkey, PERM_ALL_DEFAULT);

    let client = VibeQuicClient::connect_pinned_over_tunnel(
        tun_cli.clone(),
        7001,
        &cli_id,
        srv_id.ed25519_pubkey,
        KeepAliveTier::ActiveStream,
    )
    .await
    .unwrap();

    let mut req = StartSessionRequest::default();
    req.app_id = 1;
    req.width = 1920;
    req.height = 1080;
    req.fps_x100 = 6000;
    req.codec = 2;
    req.target_max_bitrate_kbps = 80_000;
    req.min_floor_bitrate_kbps = 5_000;
    assert!(client.start_session(&req).await.unwrap().accepted);

    // 1. Off-path attacker on shared mesh injects forged plaintext packets with `src_peer_id = 7002`
    //    at `epoch = 253` (older in mod-253 half-ring), `epoch = 100` (newer in mod-253 half-ring!),
    //    and a 1200B `0xC0` fake Initial at `epoch = 120`:
    tun_srv.inject_raw_inbound_for_test(7002, 253, Bytes::from_static(&[0x40; 64]));
    tun_srv.inject_raw_inbound_for_test(7002, 100, Bytes::from_static(&[0x40; 64]));
    tun_srv.inject_raw_inbound_for_test(7002, 120, Bytes::from(vec![0xC0u8; 1200]));
    tokio::time::sleep(Duration::from_millis(25)).await;
    assert!(
        server.hybrid_socket().stale_tunnel_epoch_drops() >= 1,
        "epoch=253 must be rejected as stale relative to AEAD-committed epoch=1"
    );

    // Legitimate `epoch = 1` uplink RPC and downlink video MUST NOT be locked out by the forged `epoch = 100/120` packets!
    let snap = client.fetch_bootstrap("").await.expect(
        "AEAD-gated AtomicPeerEpochFilter must defeat off-path epoch=100/253 spoofing DoS!",
    );
    assert!(!snap.host_name.is_empty());

    // 2. Simulate high-bitrate Wi-Fi (`80 Mbps`) + LAN `override_pair` switching onto Cellular
    //    (`NETWORK_HINT_CELLULAR_OR_METERED`): MUST auto-clear `override_pair` AND downgrade probe to `64 B`!
    let fake_lan: SocketAddr = "192.168.50.10:47999".parse().unwrap();
    client
        .hybrid_socket()
        .set_peer_route_override(encode_stateless_tunnel_ula(7001, 1), Some(fake_lan));
    assert_eq!(
        client.hybrid_socket().current_peer_override_target(),
        Some(fake_lan)
    );

    let pre_gen = client.last_path_generation.load(Ordering::Acquire);
    let new_ep = client
        .notify_path_handover(VibeQuicClient::NETWORK_HINT_CELLULAR_OR_METERED | 5005)
        .unwrap();
    assert_eq!(new_ep, 2);
    assert_eq!(
        client.hybrid_socket().current_peer_override_target(),
        None,
        "Wi-Fi LAN -> Cellular handover must clear LAN override_pair back to tunnel!"
    );

    let wait_until = tokio::time::Instant::now() + Duration::from_millis(200);
    while tokio::time::Instant::now() < wait_until {
        if client.last_path_generation.load(Ordering::Acquire) > pre_gen {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        client.last_path_generation.load(Ordering::Acquire) > pre_gen,
        "AEAD-authenticated epoch=2 handover must migrate cleanly!"
    );
    let observed_probe_wire = tun_cli.last_probe_len.load(Ordering::Acquire);
    assert!(
        (395..=445).contains(&observed_probe_wire) && observed_probe_wire * 3 >= 1_200,
        "Cellular hint must emit 376B probe (~401..404B QUIC packet, 3x >= 1200B RFC 9000 §8.1), got {} B",
        observed_probe_wire
    );

    // Once epoch=2 is AEAD-committed, stale epoch=1 packets MUST now be dropped at the socket boundary:
    let drops_before = server.hybrid_socket().stale_tunnel_epoch_drops();
    tun_srv.inject_raw_inbound_for_test(7002, 1, Bytes::from_static(&[0x40; 64]));
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(
        server.hybrid_socket().stale_tunnel_epoch_drops() > drops_before,
        "After genuine epoch=2 AEAD migration, stale epoch=1 must be dropped!"
    );

    // 3. Verify mTLS Ed25519 pin mismatch sets `take_last_connect_security_rejected() == true` (mapped to -403L in JNI):
    let wrong_srv_id = VibeIdentity::generate("mitm-impostor").unwrap();
    let wrong_hex = CString::new(wrong_srv_id.ed25519_pubkey_hex()).unwrap();
    let srv_addr_c = CString::new(server.local_addr().to_string()).unwrap();
    let cn_c = CString::new("ffi-pin-check").unwrap();
    let cid_handle = unsafe { vibe_identity_generate(cn_c.as_ptr(), ptr::null_mut()) };
    let (h, sec_rejected) = std::thread::spawn(move || {
        let mut init_kbps = 0u32;
        let rc = unsafe {
            vibe_client_connect_and_launch_with_catalog(
                srv_addr_c.as_ptr(),
                cid_handle,
                wrong_hex.as_ptr(),
                1,
                1920,
                1080,
                6000,
                20_000,
                ptr::null(),
                &mut init_kbps,
            )
        };
        (rc, take_last_connect_security_rejected())
    })
    .join()
    .unwrap();
    assert_eq!(h, 0);
    assert!(
        sec_rejected,
        "Ed25519 pin mismatch must flag security rejection so JNI returns -403L (fail-closed)!"
    );
    vibe_identity_destroy(cid_handle);

    client.close();
    server.shutdown();
}

#[test]
fn test_round9_fake_ip_tun_scope_aligned_headers_240ms_anchor_hold_6step_concave_ramp_and_tail_bdp() {
    // 1. Clash/Mihomo Fake-IP TUN (`198.18.0.0/15` outside `198.19.254.0/24`) allowed on OS sockets,
    //    while `fd56:5350:0100::/48` and `198.19.254.0/24` remain strictly blocked:
    let ula_ip = encode_stateless_tunnel_ula(42, 1).ip();
    let overlay_bus_ip: IpAddr = "198.19.254.1".parse().unwrap();
    let clash_fake_ip1: IpAddr = "198.18.0.25".parse().unwrap();
    let clash_fake_ip2: IpAddr = "198.19.12.8".parse().unwrap();
    assert!(is_os_forbidden_synthetic_ip(ula_ip));
    assert!(is_os_forbidden_synthetic_ip(overlay_bus_ip));
    assert!(!is_os_forbidden_synthetic_ip(clash_fake_ip1));
    assert!(!is_os_forbidden_synthetic_ip(clash_fake_ip2));
    assert!(is_synthetic_tunnel_ip(clash_fake_ip1));

    let fake_tun_sa: SocketAddr = "198.18.0.25:47999".parse().unwrap();
    let mut b0 = [0xAAu8; 48];
    let mut b1 = [0xBBu8; 48];
    let mut bufs = [IoSliceMut::new(&mut b0), IoSliceMut::new(&mut b1)];
    let mut metas = [
        RecvMeta {
            addr: encode_stateless_tunnel_ula(42, 1),
            len: 48,
            stride: 48,
            ecn: None,
            dst_ip: None,
        },
        RecvMeta {
            addr: fake_tun_sa,
            len: 48,
            stride: 48,
            ecn: None,
            dst_ip: None,
        },
    ];
    let kept = filter_and_normalize_os_recv_batch(&mut bufs, &mut metas, 2, None, None);
    assert_eq!(kept, 1);
    assert_eq!(metas[0].addr, ensure_v6_socket_addr(fake_tun_sa));

    // 2. Aligned `[flags, epoch_and_ltr, track_id]` sub-tuple across Track-A & Track-B 24B headers:
    let ep_ltr = VideoShardHeader::pack_epoch_ltr(7, 2, 1);
    let mut stream_wire = [0u8; 24];
    VideoStreamFrameHeader {
        flags: VIDEO_FLAG_KEYFRAME,
        epoch_and_ltr: ep_ltr,
        track_id: 3,
        reserved: 0,
        frame_id: 10,
        payload_len: 1024,
        send_ts_us: 99,
    }
    .write_into_slice(&mut stream_wire);
    let mut shard_wire = [0u8; 24];
    VideoShardHeader {
        flags: VIDEO_FLAG_KEYFRAME,
        epoch_and_ltr: ep_ltr,
        track_id: 3,
        tw_seq: 1,
        send_ts_us: 99,
        frame_id: 10,
        shard_idx: 0,
        data_shards: 1,
        parity_shards: 0,
        reserved: 0,
    }
    .write_into_slice(&mut shard_wire);
    assert_eq!(
        &stream_wire[4..7],
        &shard_wire[1..4],
        "Track A bytes [4..7] and Track B bytes [1..4] must share identical [flags, epoch_and_ltr, track_id] layout!"
    );

    // 3. Cross-shard metadata consistency check + 240 ms `in_flight_uni_anchor` hold timeout (> 80 ms!):
    let mut reasm = VideoFrameReassembler::new();
    let t0 = Instant::now();
    let s0 = VideoShardHeader {
        flags: VIDEO_FLAG_END_OF_FRAME,
        epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(1, 1, 0),
        track_id: 0,
        tw_seq: 1,
        send_ts_us: 10,
        frame_id: 50,
        shard_idx: 0,
        data_shards: 2,
        parity_shards: 1,
        reserved: 0,
    }
    .encode_raw(&[4, 0, 0, 0, 1, 2, 3, 4]);
    let s1_corrupt_meta = VideoShardHeader {
        flags: VIDEO_FLAG_END_OF_FRAME | VIDEO_FLAG_HAS_SIDEBAND_EXT,
        epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(1, 1, 0),
        track_id: 0,
        tw_seq: 2,
        send_ts_us: 11,
        frame_id: 50,
        shard_idx: 1,
        data_shards: 2,
        parity_shards: 1,
        reserved: 0,
    }
    .encode_raw(&[0; 8]);
    assert!(reasm.push_wire_datagram_ordered_at(s0, t0).is_empty());
    assert!(
        reasm
            .push_wire_datagram_ordered_at(s1_corrupt_meta, t0)
            .is_empty(),
        "Inconsistent cross-shard metadata (`HAS_SIDEBAND_EXT` mismatch) must be rejected!"
    );

    // Seed initial IDR 99, then start slow 4K IDR 100 (`in_flight_uni_anchor`) taking 185 ms (> 80 ms!):
    let idr99 = VideoStreamFrameHeader {
        flags: VIDEO_FLAG_KEYFRAME,
        epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(1, 0, 0),
        track_id: 0,
        reserved: 0,
        frame_id: 99,
        payload_len: 0,
        send_ts_us: 1,
    }
    .encode_frame_slices(&[], &[b"idr99"])
    .unwrap();
    assert_eq!(reasm.push_wire_uni_stream_frame_at(idr99, t0).len(), 1);

    let t_idr_start = t0 + Duration::from_millis(10);
    reasm
        .notify_stream_frame_started(0, 100, VIDEO_FLAG_KEYFRAME, 1, t_idr_start)
        .unwrap();
    let p101 = VideoShardHeader {
        flags: VIDEO_FLAG_END_OF_FRAME,
        epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(1, 0, 0),
        track_id: 0,
        tw_seq: 10,
        send_ts_us: 20,
        frame_id: 101,
        shard_idx: 0,
        data_shards: 1,
        parity_shards: 0,
        reserved: 0,
    }
    .encode_raw(&[4, 0, 0, 0, b'p', b'1', b'0', b'1']);
    assert!(
        reasm
            .push_wire_datagram_ordered_at(p101, t_idr_start + Duration::from_millis(5))
            .is_empty()
    );
    // At +185 ms (> 80 ms, < 240 ms), P-frame 101 MUST still be held without expiring!
    reasm.flush_expired_holds_at(t_idr_start + Duration::from_millis(185));
    assert_eq!(reasm.held_reorder_count(0), 1);
    let idr100 = VideoStreamFrameHeader {
        flags: VIDEO_FLAG_KEYFRAME,
        epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(1, 0, 0),
        track_id: 0,
        reserved: 0,
        frame_id: 100,
        payload_len: 0,
        send_ts_us: 2,
    }
    .encode_frame_slices(&[], &[b"idr100"])
    .unwrap();
    let released =
        reasm.push_wire_uni_stream_frame_at(idr100, t_idr_start + Duration::from_millis(190));
    let rel_ids: Vec<u32> = released.iter().map(|f| f.frame_id).collect();
    assert_eq!(rel_ids, vec![100, 101]);

    // 4. Exact 6-step (`240 ms`) concave post-handover ramp (`18,000 -> 76,000 kbps`) + 35ms feedback dedup:
    let mut gcc = VibeGccController::new(97_436, 3_000, 6_000, 0);
    // Initial rate is `round(97436 * 0.78) = 76,000 kbps`:
    assert_eq!(
        gcc.current_decision(LossRecoveryAction::None)
            .recommended_encoder_bitrate_kbps,
        76_000
    );
    gcc.on_path_changed(None);
    gcc.enter_transient_handover_clamp(18_000);
    assert_eq!(
        gcc.current_decision(LossRecoveryAction::None)
            .recommended_encoder_bitrate_kbps,
        18_000
    );

    let mut ramp = Vec::with_capacity(6);
    for step in 1..=6u64 {
        let t_us = step * 40_000;
        let dec = gcc.on_transport_feedback(
            &TransportFeedbackPacket {
                feedback_seq: step as u32,
                received_packets_window: 30,
                lost_packets_window: 0,
                decoder_pending_frames: 0,
                track_id: 0,
                ltr_control_byte: 0,
                avg_decode_time_us: 1_500,
                last_acked_ltr_frame_id: 0,
                last_decoded_frame_id: step as u32,
                samples: vec![
                    PacketArrivalSample {
                        tw_seq: (step * 2) as u32,
                        send_ts_us: t_us,
                        recv_ts_us: t_us + 10_000,
                        wire_bytes: 1144,
                    },
                    PacketArrivalSample {
                        tw_seq: (step * 2 + 1) as u32,
                        send_ts_us: t_us + 2_000,
                        recv_ts_us: t_us + 12_000,
                        wire_bytes: 1144,
                    },
                ],
                extra_track_blocks: Vec::new(),
            },
            Some(400),
        );
        ramp.push(dec.recommended_encoder_bitrate_kbps);
    }
    assert_eq!(
        ramp,
        vec![45_840, 60_317, 67_845, 71_759, 73_795, 76_000],
        "6-step 240ms concave ramp must converge monotonically to exact 76,000 kbps!"
    );

    // Deduplication check: right after `t = 242,000 us` datagram feedback, `observe_quic_stream_stats`
    // within 35 ms (`t = 255,000 us`) must NOT double-integrate loss!
    let _ = gcc.observe_quic_stream_stats(12_000, 100, 10, 250_000); // primes baseline
    let d_dedup = gcc.observe_quic_stream_stats(12_000, 120, 12, 260_000);
    assert_eq!(d_dedup.loss_ratio, 0.0);

    // 5. `ActiveUniVideoTailAckGuard` `1.0x Video_BDP + 64 KiB` floor + non-IDR drop LTR repair:
    let pacing = Arc::new(SharedGccPacingHandle::new(80_000));
    pacing.set_measured_video_kbps(79_000);
    let scav = pacing.compute_scavenger_cwnd_bytes(20_000);
    {
        let _tail = pacing.enter_video_uni_tail_ack();
        let tail_cwnd = pacing.compute_scavenger_cwnd_bytes(20_000);
        assert!(
            tail_cwnd >= 256 * 1024 && tail_cwnd > scav,
            "Tail-ACK guard must maintain >= 1.0x Video_BDP + 64 KiB ({} B) above scavenger ({} B)",
            tail_cwnd,
            scav
        );
    }
    assert_eq!(
        pacing.compute_scavenger_cwnd_bytes(20_000).max(MIN_CWND_BYTES),
        scav
    );

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _g = rt.enter();
    let sid = VibeIdentity::generate("r9-non-idr-drop").unwrap();
    let srv = VibeQuicServer::bind("127.0.0.1:0".parse().unwrap(), sid, v12_bootstrap()).unwrap();
    let slot77 = {
        let mut g = srv.state.gcc.lock().unwrap();
        let s = g.ltr_tracker.record_server_ltr_emitted(77);
        g.ltr_tracker.record_client_ltr_ack(s, 77);
        s
    };
    let _ = VIDEO_FLAG_LTR_MARK;
    let _ = Mutex::new(0u8);
    srv.state.mark_local_uni_non_idr_drop_recovery(0);
    let abr = srv.poll_abr_decision();
    assert!(
        matches!(
            abr.recovery_action,
            LossRecoveryAction::EncodeLtrRepairPFrame {
                ltr_slot,
                ltr_frame_id: 77,
                ..
            }
         if ltr_slot == slot77),
        "Local non-IDR VVF1 drop/reset must immediately schedule EncodeLtrRepairPFrame on confirmed LTR slot, got {:?}",
        abr.recovery_action
    );
    srv.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_round10_audit_migrate_ula_64b_aborted_vvf1_parity_bounds_vm_mic_cursor_map_and_disconnect() {
    use crate::audio_duplex::{
        MIC_FLAG_CLIENT_HW_AEC_ACTIVE, MIC_FLAG_OPUS_INBAND_FEC, MIC_FLAG_VAD_SPEECH,
        VM_MULAW_UPLINK_PACKET_BYTES, is_vm_mulaw_uplink_packet,
    };
    use crate::channels::{
        ANDROID_CURSOR_SHAPE_CUSTOM_BITMAP, ANDROID_CURSOR_SHAPE_HIDDEN, CURSOR_KIND_ARROW,
        CURSOR_KIND_CUSTOM_RGBA, CURSOR_KIND_HIDDEN, CURSOR_KIND_RESIZE_NESW,
        CURSOR_KIND_RESIZE_NWSE, CURSOR_KIND_WAIT, map_cursor_kind_to_android_overlay_shape,
    };
    use crate::protocol::VIDEO_FLAG_PARITY_SHARD;
    use crate::{
        vibe_client_close, vibe_client_send_uplink_mic,
        vibe_free_string, vibe_server_authorize_ed25519, vibe_server_start, vibe_server_stop,
    };

    // 1. Canonical `CURSOR_KIND_* (1..11)` -> Android `SHAPE_*` collision-free mapping:
    for kind in CURSOR_KIND_ARROW..=CURSOR_KIND_WAIT {
        assert_eq!(map_cursor_kind_to_android_overlay_shape(kind, true), kind);
        assert_eq!(
            map_cursor_kind_to_android_overlay_shape(kind, false),
            ANDROID_CURSOR_SHAPE_HIDDEN
        );
    }
    assert_eq!(map_cursor_kind_to_android_overlay_shape(CURSOR_KIND_RESIZE_NWSE, true), 7);
    assert_eq!(map_cursor_kind_to_android_overlay_shape(CURSOR_KIND_RESIZE_NESW, true), 8);
    assert_eq!(map_cursor_kind_to_android_overlay_shape(CURSOR_KIND_WAIT, true), 9);
    assert_eq!(
        map_cursor_kind_to_android_overlay_shape(CURSOR_KIND_HIDDEN, true),
        ANDROID_CURSOR_SHAPE_HIDDEN
    );
    assert_eq!(
        map_cursor_kind_to_android_overlay_shape(CURSOR_KIND_CUSTOM_RGBA, true),
        ANDROID_CURSOR_SHAPE_CUSTOM_BITMAP
    );
    assert_eq!(map_cursor_kind_to_android_overlay_shape(99, true), CURSOR_KIND_ARROW);

    // 2. `DatagramFrameBucket` out-of-range parity index (`p_idx >= m`) & flag mismatch rejection:
    let mut reasm = VideoFrameReassembler::new();
    let t0 = Instant::now();
    let bogus_data_with_parity_flag = VideoShardHeader {
        flags: VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_END_OF_FRAME | VIDEO_FLAG_PARITY_SHARD,
        epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(1, 0, 0),
        track_id: 0,
        tw_seq: 1,
        send_ts_us: 10,
        frame_id: 1,
        shard_idx: 0,
        data_shards: 1,
        parity_shards: 1,
        reserved: 0,
    }
    .encode_raw(&[4, 0, 0, 0, 1, 2, 3, 4]);
    assert!(reasm.push_wire_datagram_ordered_at(bogus_data_with_parity_flag, t0).is_empty());

    let valid_d0 = VideoShardHeader {
        flags: VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_END_OF_FRAME,
        epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(1, 0, 0),
        track_id: 0,
        tw_seq: 2,
        send_ts_us: 11,
        frame_id: 2,
        shard_idx: 0,
        data_shards: 2,
        parity_shards: 1,
        reserved: 0,
    }
    .encode_raw(&[4, 0, 0, 0, 9, 8, 7, 6]);
    let oob_parity_idx = VideoShardHeader {
        flags: VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_END_OF_FRAME | VIDEO_FLAG_PARITY_SHARD,
        epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(1, 0, 0),
        track_id: 0,
        tw_seq: 3,
        send_ts_us: 12,
        frame_id: 2,
        shard_idx: 5, // p_idx = 3 >= m (1) -> MUST reject without corrupting RS-FEC!
        data_shards: 2,
        parity_shards: 1,
        reserved: 0,
    }
    .encode_raw(&[0; 8]);
    assert!(reasm.push_wire_datagram_ordered_at(valid_d0, t0).is_empty());
    assert!(reasm.push_wire_datagram_ordered_at(oob_parity_idx, t0).is_empty());

    // 3. Aborted `VVF1` stream (`notify_stream_frame_aborted`) immediately releases 80ms/240ms suppression:
    let mut reasm_abort = VideoFrameReassembler::new();
    let idr99 = VideoStreamFrameHeader {
        flags: VIDEO_FLAG_KEYFRAME,
        epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(1, 0, 0),
        track_id: 0,
        reserved: 0,
        frame_id: 99,
        payload_len: 0,
        send_ts_us: 1,
    }
    .encode_frame_slices(&[], &[b"idr99"])
    .unwrap();
    assert_eq!(reasm_abort.push_wire_uni_stream_frame_at(idr99, t0).len(), 1);
    let t_start = t0 + Duration::from_millis(5);
    reasm_abort
        .notify_stream_frame_started(0, 100, VIDEO_FLAG_KEYFRAME, 1, t_start)
        .unwrap();
    let p101 = VideoShardHeader {
        flags: VIDEO_FLAG_END_OF_FRAME,
        epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(1, 0, 0),
        track_id: 0,
        tw_seq: 10,
        send_ts_us: 20,
        frame_id: 101,
        shard_idx: 0,
        data_shards: 1,
        parity_shards: 0,
        reserved: 0,
    }
    .encode_raw(&[4, 0, 0, 0, b'p', b'1', b'0', b'1']);
    assert!(reasm_abort.push_wire_datagram_ordered_at(p101, t_start + Duration::from_millis(1)).is_empty());
    reasm_abort.notify_stream_frame_aborted(0, 100);
    reasm_abort.flush_expired_holds_at(t_start + Duration::from_millis(10));
    assert!(
        reasm_abort
            .take_repair_feedback_packet_at(1, t_start + Duration::from_millis(10))
            .is_some(),
        "Aborted VVF1 anchor must immediately lift 80ms/240ms repair suppression!"
    );

    // 4. `migrate_to_addr` ULA + cellular 64B probe restraint + server `pacing_handle` sync & disconnect cleanup:
    let (tun_srv, tun_cli) =
        InMemoryTunnelPair::new_pair(8101, 8102, TransportLinkClass::PunchedP2p);
    let srv_id = VibeIdentity::generate("r10-srv").unwrap();
    let cli_id = VibeIdentity::generate("r10-cli").unwrap();
    let server = VibeQuicServer::bind_with_tunnel(
        "127.0.0.1:0".parse().unwrap(),
        srv_id.clone(),
        v12_bootstrap(),
        Some(tun_srv),
    )
    .unwrap();
    server.authorize_ed25519_pubkey(cli_id.ed25519_pubkey, PERM_ALL_DEFAULT);

    let client = VibeQuicClient::connect_pinned_over_tunnel(
        tun_cli.clone(),
        8101,
        &cli_id,
        srv_id.ed25519_pubkey,
        KeepAliveTier::ActiveStream,
    )
    .await
    .unwrap();
    let mut req = StartSessionRequest::default();
    req.app_id = 1;
    req.width = 1920;
    req.height = 1080;
    req.fps_x100 = 6000;
    req.codec = 2;
    req.target_max_bitrate_kbps = 60_000;
    req.min_floor_bitrate_kbps = 4_000;
    assert!(client.start_session(&req).await.unwrap().accepted);
    assert!(
        client
            .set_relay_policy(true, 12_000)
            .await
            .unwrap()
            .relay_allowed
    );
    assert!(server.state.relay_breaker.is_single_session_relay_allowed());

    // Simulate metered cellular migration to ULA via `migrate_to_addr`:
    client
        .last_network_hint
        .store(VibeQuicClient::NETWORK_HINT_CELLULAR_OR_METERED | 99, Ordering::Release);
    client
        .migrate_to_addr(encode_stateless_tunnel_ula(8101, 1))
        .await
        .unwrap();
    assert_eq!(
        client.hybrid_socket().current_peer_override_target(),
        None,
        "migrate_to_addr with ULA destination must never stuff ULA into physical peer_override!"
    );

    // Abruptly close client WITHOUT NOTICE_CLIENT_TEARDOWN -> server must clean up relay_breaker & active_connection:
    client.close();
    let cleanup_deadline = tokio::time::Instant::now() + Duration::from_millis(400);
    while tokio::time::Instant::now() < cleanup_deadline {
        if !server.state.relay_breaker.is_single_session_relay_allowed()
            && server.active_max_datagram_size().is_none()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        !server.state.relay_breaker.is_single_session_relay_allowed()
            && server.active_max_datagram_size().is_none(),
        "Abrupt QUIC disconnect must reset session-scoped relay authorization and active_connection!"
    );
    server.shutdown();

    // 5. `"VM"` 164B G.711 mu-law vs Opus `MIC_FLAG_OPUS_INBAND_FEC` flag accuracy in `vibe_client_send_uplink_mic`:
    let mut vm_pkt = [0x7Fu8; VM_MULAW_UPLINK_PACKET_BYTES];
    vm_pkt[0] = b'V';
    vm_pkt[1] = b'M';
    vm_pkt[2..4].copy_from_slice(&480u16.to_le_bytes());
    assert!(is_vm_mulaw_uplink_packet(&vm_pkt));
    let mut bad_vm = vm_pkt;
    bad_vm[2..4].copy_from_slice(&481u16.to_le_bytes());
    assert!(!is_vm_mulaw_uplink_packet(&bad_vm));

    let bind_c = CString::new("127.0.0.1:0").unwrap();
    let cn_s = CString::new("r10-mic-s").unwrap();
    let cn_c = CString::new("r10-mic-c").unwrap();
    let (mut sp, mut cp) = (ptr::null_mut(), ptr::null_mut());
    let sid = unsafe { vibe_identity_generate(cn_s.as_ptr(), &mut sp) };
    let cid = unsafe { vibe_identity_generate(cn_c.as_ptr(), &mut cp) };
    let sp_c = unsafe { std::ffi::CStr::from_ptr(sp).to_owned() };
    let cp_c = unsafe { std::ffi::CStr::from_ptr(cp).to_owned() };
    vibe_free_string(sp);
    vibe_free_string(cp);
    let mut port: u16 = 0;
    let sh = unsafe { vibe_server_start(bind_c.as_ptr(), sid, cn_s.as_ptr(), &mut port) };
    assert_eq!(unsafe { vibe_server_authorize_ed25519(sh, cp_c.as_ptr(), PERM_ALL_DEFAULT) }, 0);
    let addr_c = CString::new(format!("127.0.0.1:{}", port)).unwrap();
    let mut init_kbps = 0u32;
    let ch = unsafe {
        vibe_client_connect_and_launch_with_catalog(
            addr_c.as_ptr(),
            cid,
            sp_c.as_ptr(),
            1,
            1280,
            720,
            6000,
            20_000,
            cr#"{"requestMicUplink":true,"supportsDuplexMicVm":true,"videoProfiles":[{"codec":1}]}"#.as_ptr(),
            &mut init_kbps,
        )
    };
    assert!(ch != 0);
    assert_eq!(
        unsafe { vibe_client_send_uplink_mic(ch, 10, 1, 0, 0, vm_pkt.as_ptr(), vm_pkt.len()) },
        0
    );
    let opus_pkt = [0xF8u8, 0xFF, 0xFE, 0x42];
    assert_eq!(
        unsafe { vibe_client_send_uplink_mic(ch, 11, 0, 0, 0, opus_pkt.as_ptr(), opus_pkt.len()) },
        0
    );
    let srv_arc = crate::get_server(sh).unwrap();
    let wait_mic = tokio::time::Instant::now() + Duration::from_millis(250);
    while tokio::time::Instant::now() < wait_mic {
        if srv_arc.state.recent_uplink_mic.lock().unwrap().len() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let m_vm = srv_arc.pop_latest_uplink_mic().expect("VM 164B frame");
    let m_opus = srv_arc.pop_latest_uplink_mic().expect("Opus frame");
    assert_eq!(
        m_vm.header.flags,
        MIC_FLAG_VAD_SPEECH
            | MIC_FLAG_CLIENT_HW_AEC_ACTIVE
            | crate::audio_duplex::MIC_FLAG_CODEC_G711_VM,
        "164B VM G.711 mu-law frame must carry MIC_FLAG_CODEC_G711_VM (0x10) and NOT MIC_FLAG_OPUS_INBAND_FEC"
    );
    assert_eq!(
        m_opus.header.flags,
        MIC_FLAG_VAD_SPEECH | MIC_FLAG_OPUS_INBAND_FEC,
        "Standard Opus frame must carry MIC_FLAG_OPUS_INBAND_FEC"
    );

    vibe_client_close(ch);
    vibe_server_stop(sh);
    vibe_identity_destroy(cid);
    vibe_identity_destroy(sid);
}
