use std::time::Duration;

use crate::audio_duplex::{AecReferenceAligner, AudioUplinkMicHeader, MIC_FLAG_VAD_SPEECH};
use crate::channels::{
    CURSOR_KIND_IBEAM, CursorShapeLruTracker, CursorShapeMessage, MAX_CURSOR_LRU_BYTES,
    MAX_CURSOR_LRU_ENTRIES,
};
use crate::crypto_pair::VibeIdentity;
use crate::endpoint::{VibeQuicClient, VibeQuicServer};
use crate::gcc::{LossRecoveryAction, VibeGccController};
use crate::media_caps::{
    CODEC_HEVC, MediaCapabilityCatalog, NpuMotionAssistCap, negotiate_media_capabilities,
};
use crate::pake_pair::check_pairing_source_policy;
use crate::protocol::{
    NOTICE_RELAY_CIRCUIT_TRIPPED, PERM_ALL_DEFAULT, PacketArrivalSample, StartSessionRequest,
    TransportFeedbackPacket, VIDEO_FLAG_END_OF_FRAME, VIDEO_FLAG_HAS_SIDEBAND_EXT,
    VideoShardHeader,
};
use crate::seq_arith::{CumulativePointerTracker, seq_gt_u16, seq_gt_u32};
use crate::tests::build_test_bootstrap;

#[tokio::test]
async fn test_hybrid_inproc_overlay_zero_syscall_stream_path_migration_and_relay_circuit_breaker() {
    let server_id = VibeIdentity::generate("vibepollo-overlay").unwrap();
    let client_id = VibeIdentity::generate("artemis-overlay").unwrap();

    let server = VibeQuicServer::bind(
        "127.0.0.1:0".parse().unwrap(),
        server_id.clone(),
        build_test_bootstrap(),
    )
    .unwrap();
    server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);

    let overlay_addr = server.overlay_addr();
    assert_eq!(overlay_addr.ip().to_string(), "198.19.254.1");

    let client = VibeQuicClient::connect_pinned(overlay_addr, &client_id, server_id.ed25519_pubkey)
        .await
        .expect("QUIC connect over zero-syscall in-process 198.19.254.1 overlay bus");
    client.set_raw_shard_tap(true);

    let start = client
        .start_session(&StartSessionRequest {
            app_id: 1,
            width: 1920,
            height: 1080,
            fps_x100: 6_000,
            codec: CODEC_HEVC,
            enable_hdr10: false,
            target_max_bitrate_kbps: 60_000,
            min_floor_bitrate_kbps: 3_000,
            audio_channels: 2,
            request_virtual_display: true,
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
            host_dpi_scale_percent: 125,
            allow_single_session_relay: false,
            relay_max_bitrate_kbps: 10_000,
        })
        .await
        .unwrap();
    assert!(
        (1150..=1452).contains(&start.max_datagram_bytes),
        "Unified DPLPMTUD max_datagram_bytes must lie within 1150..=1452, got {}",
        start.max_datagram_bytes
    );

    let _ = client.subscribe_presence().await.unwrap();
    server.update_peer_route_cost(2);
    server.publish_presence_event(9);
    let blocked = server.send_video_frame_packetized(
        0,
        100,
        VIDEO_FLAG_END_OF_FRAME,
        false,
        None,
        0,
        None,
        &[],
        &[&[0x55; 200]],
    );
    assert!(
        blocked.is_err(),
        "RelayCircuitBreaker must block video on unauthorized relay"
    );
    assert_eq!(server.state.relay_breaker.dropped_video_shards(), 1);

    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        client
            .received_control_notices
            .lock()
            .unwrap()
            .iter()
            .any(|n| n.kind == NOTICE_RELAY_CIRCUIT_TRIPPED)
    );

    assert!(server.state.relay_breaker.waiting_for_consent());
    assert!(
        client
            .relay_consent_pending
            .load(std::sync::atomic::Ordering::Acquire)
    );
    let pol_resp = client.set_relay_policy(true, 10_000).await.unwrap();
    assert!(
        !client
            .relay_consent_pending
            .load(std::sync::atomic::Ordering::Acquire)
    );
    assert!(!server.state.relay_breaker.waiting_for_consent());
    assert!(pol_resp.relay_allowed && pol_resp.effective_cap_kbps == 10_000);
    assert!(server.poll_abr_decision().recommended_encoder_bitrate_kbps <= 10_000);
    assert!(
        server
            .send_video_frame_packetized(
                0,
                101,
                VIDEO_FLAG_END_OF_FRAME,
                false,
                None,
                0,
                None,
                &[],
                &[&[0x66; 200]]
            )
            .is_ok()
    );

    server.update_peer_route_cost(0);
    client
        .migrate_to_addr(server.local_addr())
        .await
        .expect("Live RFC 9000 QUIC Connection Migration from Overlay to Direct LAN");
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        server
            .send_video_frame_packetized(
                0,
                102,
                VIDEO_FLAG_END_OF_FRAME,
                false,
                None,
                0,
                None,
                &[],
                &[&[0x77; 200]]
            )
            .is_ok()
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        client
            .received_video_shards
            .lock()
            .unwrap()
            .iter()
            .any(|(h, _)| h.frame_id == 102),
        "Frame 102 must arrive cleanly over migrated Direct LAN UDP path!"
    );

    client.close();
    server.shutdown();
}

#[test]
fn test_vibe_gcc_zero_ltr_intra_refresh_0fps_desktop_idle_freeze_wan_pin_policy_and_4mib_cursor_lru()
 {
    assert!(check_pairing_source_policy("8.8.8.8:54321".parse().unwrap(), "1234", false).is_err());
    assert!(
        check_pairing_source_policy("10.144.144.2:54321".parse().unwrap(), "1234", false).is_ok()
    );
    assert!(
        check_pairing_source_policy(
            "8.8.8.8:54321".parse().unwrap(),
            "0123456789abcdef0123456789abcdef",
            false
        )
        .is_ok()
    );

    assert!(seq_gt_u16(0, 65_535));
    assert!(seq_gt_u32(2, u32::MAX - 1));
    let mut aligner = AecReferenceAligner::new();
    aligner.record_downlink_frame(u32::MAX, 10_000, 4096, 5_000);
    aligner.record_downlink_frame(0, 15_000, 8192, 5_000);
    aligner.record_downlink_frame(1, 20_000, 2048, 5_000);
    let aligned = aligner.align_uplink_mic(
        AudioUplinkMicHeader {
            flags: MIC_FLAG_VAD_SPEECH,
            mic_seq: 1,
            tw_seq: 1,
            client_capture_ts_us: 25_000,
            render_ref_audio_seq: 1,
            acoustic_echo_delay_us: 10_000,
        },
        &[0x11],
    );
    assert_eq!(aligned.matched_downlink_ref_seq, Some(u32::MAX));

    let mut lru = CursorShapeLruTracker::new();
    for i in 1..=80u64 {
        let out = lru.deduplicate_outgoing(CursorShapeMessage {
            shape_hash: i,
            standard_kind: CURSOR_KIND_IBEAM,
            visible: true,
            width: 64,
            height: 64,
            hotspot_x: 0,
            hotspot_y: 0,
            pixels_rgba: vec![0xAA; 128 * 1024],
            track_id: 0,
            position: None,
        });
        assert_eq!(out.pixels_rgba.len(), 128 * 1024);
        assert!(lru.len() <= MAX_CURSOR_LRU_ENTRIES);
        assert!(lru.total_bytes() <= MAX_CURSOR_LRU_BYTES);
    }
    assert_eq!(lru.len(), 32);

    let mut host_cat = MediaCapabilityCatalog::default_desktop_host_catalog();
    host_cat.max_ltr_slots = 0;
    host_cat.npu_motion_assist = Some(NpuMotionAssistCap {
        mv_grid_16x16: true,
        mv_grid_8x8: true,
        qp_map_export: true,
        quarter_pel_precision: true,
        max_aux_bitrate_kbps: 2_000,
    });
    let (neg_v, _) = negotiate_media_capabilities(
        &host_cat,
        Some(&host_cat),
        1920,
        1080,
        6_000,
        CODEC_HEVC,
        false,
        false,
    );
    assert_eq!(neg_v.active_ltr_slots, 0);
    assert!(neg_v.npu_mv_assist_active);

    let mut gcc = VibeGccController::new(80_000, 4_000, 12_000, 0);
    gcc.ltr_tracker.set_active_slots(0);
    let pre_idle_kbps = gcc
        .current_decision(LossRecoveryAction::None)
        .recommended_encoder_bitrate_kbps;
    gcc.notify_desktop_idle(true);
    let idle_dec = gcc.on_transport_feedback(
        &TransportFeedbackPacket {
            feedback_seq: 1,
            received_packets_window: 0,
            lost_packets_window: 0,
            decoder_pending_frames: 0,
            track_id: 0,
            ltr_control_byte: TransportFeedbackPacket::pack_ltr_control_v12_auth(
                true, false, false, 0,
            ),
            avg_decode_time_us: 0,
            last_acked_ltr_frame_id: 0,
            last_decoded_frame_id: 0,
            samples: Vec::new(),
            extra_track_blocks: Vec::new(),
        },
        Some(500),
    );
    assert_eq!(idle_dec.recommended_encoder_bitrate_kbps, pre_idle_kbps);

    gcc.notify_desktop_idle(false);
    let loss_dec = gcc.on_transport_feedback(
        &TransportFeedbackPacket {
            feedback_seq: 2,
            received_packets_window: 8,
            lost_packets_window: 1,
            decoder_pending_frames: 0,
            track_id: 0,
            ltr_control_byte: TransportFeedbackPacket::pack_ltr_control_v12_auth(
                true, false, false, 0,
            ),
            avg_decode_time_us: 2_000,
            last_acked_ltr_frame_id: 0,
            last_decoded_frame_id: 0,
            samples: vec![
                PacketArrivalSample {
                    tw_seq: 1,
                    send_ts_us: 10_000,
                    recv_ts_us: 20_000,
                    wire_bytes: 1200,
                },
                PacketArrivalSample {
                    tw_seq: 2,
                    send_ts_us: 13_000,
                    recv_ts_us: 23_000,
                    wire_bytes: 1200,
                },
            ],
            extra_track_blocks: Vec::new(),
        },
        Some(500),
    );
    assert!(matches!(
        loss_dec.recovery_action,
        LossRecoveryAction::RequestIntraRefreshWave { .. }
    ));

    let mut pt = CumulativePointerTracker::new();
    assert_eq!(pt.accept(1, i32::MAX - 5, i32::MIN + 5), Some((0, 0)));
    assert_eq!(pt.accept(2, i32::MIN + 4, i32::MAX - 4), Some((10, -10)));
    assert_eq!(pt.accept(1, 0, 0), None);

    let raw_v = VideoShardHeader {
        flags: VIDEO_FLAG_END_OF_FRAME,
        epoch_and_ltr: 0x10,
        track_id: 2,
        tw_seq: 1,
        send_ts_us: 100,
        frame_id: 1,
        shard_idx: 0,
        data_shards: 1,
        parity_shards: 2,
        reserved: 0,
    }
    .encode_raw(&[0x42]);
    assert_eq!(raw_v.len(), 24 + 1);
    let (dec_v, _) = VideoShardHeader::decode(raw_v).unwrap();
    assert_eq!((dec_v.track_id, dec_v.parity_shards), (2, 2));
    assert_eq!(dec_v.flags & VIDEO_FLAG_HAS_SIDEBAND_EXT, 0);
}

#[test]
fn test_tunnel_stun_carries_host_ed25519_while_physical_stays_zero_amp() {
    use crate::net_policy::VspTraversalPolicy;
    use crate::stun_mux::{
        PrflxProbeFilter, PrflxProbePayload, StunRateLimiter,
        encode_tunnel_stun_binding_response_stack, encode_vsp_zero_amp_stun_request_stack,
        parse_stun_binding_response_full, try_handle_inbound_stun_packet,
    };
    use std::net::SocketAddr;

    let tx_id = [
        0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC,
    ];
    let peer_v6: SocketAddr = "[fd56:5350:0100:0001::1]:47999".parse().unwrap();
    let host_pk = [0x5Au8; 32];
    let echo = PrflxProbePayload {
        punch_token: 0,
        role: 1,
        flags: 0x81,
        wave_seq: 0,
    };

    let mut tun_buf = [0u8; VspTraversalPolicy::STUN_MAX_TUNNEL_RESPONSE_BYTES];
    let tun_len = encode_tunnel_stun_binding_response_stack(
        &tx_id,
        peer_v6,
        Some(echo),
        Some(host_pk),
        &mut tun_buf,
    );
    assert_eq!(tun_len, VspTraversalPolicy::STUN_MAX_TUNNEL_RESPONSE_BYTES);
    let (mapped, parsed_echo, parsed_pk) =
        parse_stun_binding_response_full(&tun_buf[..tun_len], &tx_id).unwrap();
    assert_eq!(mapped.port(), 47999);
    assert_eq!(parsed_echo, Some(echo));
    assert_eq!(parsed_pk, Some(host_pk));

    // Physical `47999/udp` must remain `<= 76 B` zero-amplification and omit `0x8057`.
    let mut req_buf = [0u8; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
    let req_len = encode_vsp_zero_amp_stun_request_stack(
        &tx_id,
        PrflxProbePayload {
            punch_token: 0,
            role: 0,
            flags: 1,
            wave_seq: 0,
        },
        &mut req_buf,
    );
    let filter = PrflxProbeFilter::new();
    filter.arm_host_identity(host_pk, 1, false);
    let limiter = StunRateLimiter::new(200);
    let mut phys_resp = [0u8; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
    let phys_len = try_handle_inbound_stun_packet(
        &req_buf[..req_len],
        "192.168.1.25:54321".parse().unwrap(),
        &limiter,
        &filter,
        &mut phys_resp,
    )
    .unwrap()
    .unwrap();
    assert!(phys_len <= req_len);
    let (_, _, phys_pk) = parse_stun_binding_response_full(&phys_resp[..phys_len], &tx_id).unwrap();
    assert_eq!(phys_pk, None);
}
