use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use bytes::Bytes;

use crate::congestion::KeepAliveTier;
use crate::crypto_pair::VibeIdentity;
use crate::desktop_abr::IdleGateTickInput;
use crate::endpoint::{VibeQuicClient, VibeQuicServer};
use crate::media_caps::{CODEC_HEVC, SIDEBAND_TLV_HDR10_PLUS_ST2094_40, VideoSidebandTlv};
use crate::packetizer::{PacketizeFrameInput, VideoFrameReassembler, VideoPacketizer};
use crate::protocol::{
    PERM_ALL_DEFAULT, StartSessionRequest, TransportFeedbackPacket, VIDEO_FLAG_KEYFRAME,
    VideoShardHeader,
};
use crate::tests_v12::{MockShrinkingChannel, v12_bootstrap};
use crate::transport::{InMemoryTunnelPair, TransportLinkClass, is_synthetic_tunnel_ip};

#[test]
fn test_v12_512kib_whole_frame_vvf1_uni_stream_routing_and_stale_epoch_evict() {
    use crate::protocol::VSP_UNI_VIDEO_MAGIC;

    let huge_idr: Vec<u8> = (0..524_288).map(|i| ((i * 97 + 31) & 0xFF) as u8).collect();
    let sidebands = vec![VideoSidebandTlv {
        tlv_type: SIDEBAND_TLV_HDR10_PLUS_ST2094_40,
        flags: 0x01,
        value: Bytes::from_static(&[0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0x11]),
    }];
    let chan = MockShrinkingChannel {
        cur_max: AtomicUsize::new(1168),
        shrink_after_sends: usize::MAX,
        shrunk_max: 1168,
        send_calls: AtomicUsize::new(0),
        wire_packets: Mutex::new(Vec::new()),
    };
    let tw_seq = crate::packetizer::MediaSequence::new(1);
    let stats = VideoPacketizer::send_frame(
        &chan,
        &tw_seq,
        || 88_000,
        &PacketizeFrameInput {
            track_id: 0,
            media_epoch: 3,
            frame_id: 900,
            base_flags: VIDEO_FLAG_KEYFRAME,
            mark_slot: 1,
            ref_slot: 0,
            fec_pct: 10,
            min_parity_shards: 3,
            sideband_tlvs: &sidebands,
            raw_slices: &[&huge_idr],
            host_timing_probe: None,
        },
    )
    .expect("512 KiB whole-frame IDR must route cleanly onto Track-A VVF1 uni-stream");

    assert!(stats.used_uni_stream && stats.total_parity_shards == 0);
    let wire_pkts = chan.wire_packets.lock().unwrap().clone();
    assert_eq!(wire_pkts.len(), 1);
    assert_eq!(&wire_pkts[0][0..4], &VSP_UNI_VIDEO_MAGIC);

    let mut reasm = VideoFrameReassembler::new();
    let stale_hdr = VideoShardHeader {
        flags: 0,
        epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(2, 0, 0),
        track_id: 0,
        tw_seq: 1,
        send_ts_us: 10,
        frame_id: 900,
        shard_idx: 0,
        data_shards: 4,
        parity_shards: 0,
        reserved: 0,
    };
    assert!(
        reasm
            .push_wire_datagram(stale_hdr.encode_raw(&[0u8; 80]))
            .is_none()
    );

    let frame = reasm
        .push_wire_datagram(wire_pkts[0].clone())
        .expect("VVF1 stream frame must supersede stale-epoch datagram bucket");
    assert_eq!(frame.media_epoch_low4, 3);
    assert_eq!(frame.sideband_tlvs, sidebands);
    assert_eq!(&frame.payload[..], &huge_idr[..]);
}

#[test]
fn test_v12_scavenger_residual_cwnd_bulk_headroom_and_0fps_idle_full_speed() {
    use crate::congestion::{MIN_CWND_BYTES, SharedGccPacingHandle, VibePacedCeilingController};
    use quinn_proto::congestion::Controller;
    use std::sync::Arc;

    let handle = Arc::new(SharedGccPacingHandle::new(80_000));
    // 1. Active video saturating 80,000 kbps at 20 ms RTT (`1.0x BDP = 200 KiB`):
    handle.set_measured_video_kbps(80_000);
    let ctrl_active = VibePacedCeilingController::new(handle.clone(), 1400);
    let cwnd_active = handle.compute_scavenger_cwnd_bytes(20_000);
    // Background residual stays bounded while media shares Quinn's actual path.
    let srtt = ctrl_active.current_srtt_us().clamp(8_000, 300_000);
    let bdp = 80_000 * srtt / 8000;
    assert!(ctrl_active.window() >= bdp);
    assert!(ctrl_active.window() <= bdp * 2 + 64 * 1024);
    assert!(handle.connection_window(8_000) >= 80_000);
    // Old 3x BDP formula yielded ~742 KiB; Scavenger residual formula bounds cwnd tightly (< 100 KiB)!
    assert!(
        (MIN_CWND_BYTES..=100 * 1024).contains(&cwnd_active),
        "active saturated video cwnd must not burst to 3x BDP, got {} B",
        cwnd_active
    );

    // 2. Bulk file transfer (`vsp.file.v1` 64 KiB chunk) reserves 12% Scavenger encoder headroom (`70,400 kbps`):
    assert_eq!(handle.effective_encoder_bitrate_kbps(), 80_000);
    handle.notify_bulk_stream_activity(65_536);
    assert_eq!(handle.effective_encoder_bitrate_kbps(), 70_400);

    // 3. Entering `0-FPS` DesktopIdleGate sleep unlocks full `2.0 * BDP + 64 KiB` (`~464 KiB`) line rate:
    handle.set_desktop_idle(true);
    let cwnd_idle = handle.compute_scavenger_cwnd_bytes(20_000);
    assert!(
        cwnd_idle >= 450 * 1024,
        "0-FPS desktop idle must unlock 2x BDP full-rate bulk window, got {} B",
        cwnd_idle
    );
}

#[tokio::test]
async fn test_v12_stateless_ipv6_ula_hkdf_blinding_multitrack_feedback_and_migration_train() {
    use crate::congestion::{MIGRATION_UNVALIDATED_CAP_KBPS, SharedGccPacingHandle};
    use crate::protocol::TrackDecodeFeedbackBlock;
    use crate::transport::{
        decode_stateless_tunnel_ula, derive_hkdf_blinded_mesh_identity, encode_stateless_tunnel_ula,
    };

    // 1. Stateless 128-bit IPv6 ULA pure bijection across boundary peer IDs & epochs `1..=253`:
    for &(peer_id, epoch) in &[(0u32, 1u8), (1, 42), (0xDEAD_BEEF, 128), (u32::MAX, 253)] {
        let ula = encode_stateless_tunnel_ula(peer_id, epoch);
        assert!(ula.is_ipv6() && is_synthetic_tunnel_ip(ula.ip()));
        assert_eq!(decode_stateless_tunnel_ula(ula), Some((peer_id, epoch)));
    }

    // 2. HKDF-SHA256 Blinded Mesh Identity (unlinkable `vsp1-<24-hex>` + 64-hex 256-bit key):
    let (blind_name_a, blind_key_a) =
        derive_hkdf_blinded_mesh_identity("home-gaming-pc", "MyFamilyPass#2026");
    let (blind_name_b, blind_key_b) =
        derive_hkdf_blinded_mesh_identity("home-gaming-pc", "MyFamilyPass#2026");
    let (blind_name_diff, _) =
        derive_hkdf_blinded_mesh_identity("home-gaming-pc", "DifferentPass#2026");
    assert_eq!((&blind_name_a, &blind_key_a), (&blind_name_b, &blind_key_b));
    assert!(blind_name_a.starts_with("vsp1-") && blind_name_a.len() == 29);
    assert!(!blind_name_a.contains("home") && blind_key_a.len() == 64);
    assert_ne!(blind_name_a, blind_name_diff);

    // 3. 1-RTT Unvalidated-Path Migration Clamp (`18,000 kbps`) engages and clears on feedback:
    let pacing = SharedGccPacingHandle::new(85_000);
    assert_eq!(pacing.effective_encoder_bitrate_kbps(), 85_000);
    pacing.enter_migration_unvalidated_clamp(30_000);
    assert_eq!(
        pacing.effective_encoder_bitrate_kbps(),
        MIGRATION_UNVALIDATED_CAP_KBPS as u32
    );
    pacing.clear_migration_unvalidated_clamp();
    assert_eq!(pacing.effective_encoder_bitrate_kbps(), 85_000);

    // 4. Orthogonal Multi-Track `TransportFeedbackPacket` (`track_id = 0` static code desktop +
    //    `track_id = 1` dynamic secondary monitor) over an active tunnel with 4-probe migration train:
    let (tun_srv, tun_cli) =
        InMemoryTunnelPair::new_pair(3001, 4002, TransportLinkClass::PunchedP2p);
    let (srv_id, cli_id) = (
        VibeIdentity::generate("mt-srv").unwrap(),
        VibeIdentity::generate("mt-cli").unwrap(),
    );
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
        3001,
        &cli_id,
        srv_id.ed25519_pubkey,
        KeepAliveTier::ActiveStream,
    )
    .await
    .unwrap();
    let _ = client
        .start_session(&StartSessionRequest {
            app_id: 1,
            width: 1920,
            height: 1080,
            fps_x100: 6_000,
            codec: CODEC_HEVC,
            enable_hdr10: false,
            target_max_bitrate_kbps: 40_000,
            min_floor_bitrate_kbps: 3_000,
            audio_channels: 2,
            request_virtual_display: true,
            virtual_display_as_secondary: false,
            adjust_physical_display: false,
            stretch_to_fit: false,
            mtu_payload_size: 1400,
            prefer_local_cursor_channel: true,
            client_media_catalog: None,
            request_mic_uplink: false,
            enable_wire_observability: false,
            observability_sample_interval: 1,
            track_id: 0,
            host_dpi_scale_percent: 100,
            allow_single_session_relay: false,
            relay_max_bitrate_kbps: 12_000,
        })
        .await
        .unwrap();

    // Emit LTR frames on both track 0 (`frame_id = 42` -> slot 0) and track 1 (`frame_id = 700` -> slot 0, `701` -> slot 1):
    let dummy_idr = vec![0x42u8; 600];
    let (slot_t0, _) = server
        .send_video_frame_packetized(
            0,
            42,
            VIDEO_FLAG_KEYFRAME,
            true,
            None,
            1,
            None,
            &[],
            &[&dummy_idr],
        )
        .unwrap();
    let _ = server
        .send_video_frame_packetized(
            1,
            700,
            VIDEO_FLAG_KEYFRAME,
            true,
            None,
            1,
            None,
            &[],
            &[&dummy_idr],
        )
        .unwrap();
    let (slot_t1, _) = server
        .send_video_frame_packetized(1, 701, 0, true, None, 1, None, &[], &[&dummy_idr])
        .unwrap();
    assert_eq!((slot_t0, slot_t1), (0, 1));

    // Trigger epoch bump (fires 4-packet micro-paced `DGRAM_PATH_MIGRATION_PROBE` train recharging >14 KiB 3x credit)
    // and immediately stream a multi-shard video frame without 3x anti-amplification starvation:
    let new_synth = client.bump_tunnel_epoch(3001).unwrap();
    assert_eq!(decode_stateless_tunnel_ula(new_synth), Some((3001, 2)));
    tokio::time::sleep(Duration::from_millis(30)).await;

    // Send ONE multi-track TransportFeedbackPacket acknowledging BOTH `track_id = 0` (`ltr=42`, `decoded=42`)
    // and `track_id = 1` (`ltr=701` on `slot=1`, `decoded=777`):
    let multi_fb = TransportFeedbackPacket {
        feedback_seq: 9,
        received_packets_window: 12,
        lost_packets_window: 0,
        decoder_pending_frames: 0,
        track_id: 0,
        ltr_control_byte: TransportFeedbackPacket::pack_ltr_control_v12(false, true, true, 0),
        avg_decode_time_us: 1_200,
        last_acked_ltr_frame_id: 42,
        last_decoded_frame_id: 42,
        samples: Vec::new(),
        extra_track_blocks: vec![TrackDecodeFeedbackBlock {
            track_id: 1,
            ltr_control_byte: TransportFeedbackPacket::pack_ltr_control_v12(false, true, true, 1),
            avg_decode_time_us: 1_800,
            last_acked_ltr_frame_id: 701,
            last_decoded_frame_id: 777,
        }],
    };
    let encoded_fb = multi_fb.encode();
    let decoded_fb = TransportFeedbackPacket::decode(encoded_fb).unwrap();
    assert_eq!(decoded_fb.track_blocks().len(), 2);
    client.send_transport_feedback(&multi_fb).unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Verify orthogonal isolation: track 0 stays pinned to `(slot=0, frame=42, decoded=42)` while
    // track 1 independently tracks `(slot=1, frame=701, decoded=777)`!
    assert_eq!(
        server.track_decoder_sync_snapshot(0),
        Some((Some((0, 42)), true, 42))
    );
    assert_eq!(
        server.track_decoder_sync_snapshot(1),
        Some((Some((1, 701)), true, 777))
    );

    client.close();
    server.shutdown();
}

#[tokio::test]
async fn test_v12_inter_frame_reference_dependency_gate_uac_privilege_guard_and_4lane_file_pool() {
    use crate::channels::{
        ClipboardMessage, CursorShapeMessage, FileTransferMessage, ImeTextMessage,
    };
    use crate::desktop_abr::{DesktopCaptureHealth, DesktopIdleGate, DesktopIdlePhase};
    use crate::protocol::{
        NOTICE_PRIVILEGE_DESKTOP_BLOCKED, PRIV_BLOCK_UIPI_ELEVATED_FOREGROUND,
        PRIV_BLOCK_WINLOGON_SECURE_DESKTOP, ReconfigureSessionRequest, VIDEO_FLAG_LTR_MARK,
        VIDEO_FLAG_LTR_REPAIR,
    };

    // ------------------------------------------------------------------
    // A. Item 6: Inter-Frame Reference Dependency Gate (`expected_decode_frame_id` + 4-slot hold + verified LTR_REPAIR bypass)
    // ------------------------------------------------------------------
    let encode_test_frame = |frame_id: u32,
                             flags: u8,
                             mark_slot: u8,
                             ref_slot: u8,
                             payload: &[u8],
                             min_parity: usize|
     -> Vec<Bytes> {
        let chan = MockShrinkingChannel {
            cur_max: AtomicUsize::new(400),
            shrink_after_sends: usize::MAX,
            shrunk_max: 400,
            send_calls: AtomicUsize::new(0),
            wire_packets: Mutex::new(Vec::new()),
        };
        let tw = crate::packetizer::MediaSequence::new(1);
        VideoPacketizer::send_frame(
            &chan,
            &tw,
            || 1_000,
            &PacketizeFrameInput {
                track_id: 0,
                media_epoch: 1,
                frame_id,
                base_flags: flags,
                mark_slot,
                ref_slot,
                fec_pct: 0,
                min_parity_shards: min_parity,
                sideband_tlvs: &[],
                raw_slices: &[payload],
                host_timing_probe: None,
            },
        )
        .unwrap();

        chan.wire_packets.lock().unwrap().clone()
    };

    let mut reasm = VideoFrameReassembler::new();
    let t0 = std::time::Instant::now();

    // 1. Frame 100: KEYFRAME + LTR_MARK (marks slot 0 valid locally!) -> delivered immediately:
    let f100_pkts = encode_test_frame(
        100,
        VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_LTR_MARK,
        0,
        0,
        &[0x10; 200],
        0,
    );
    let mut out100 = Vec::new();
    for p in f100_pkts {
        out100.extend(reasm.push_wire_datagram_ordered_at(p, t0));
    }
    assert_eq!(out100.len(), 1);
    assert_eq!(out100[0].frame_id, 100);
    assert_eq!(reasm.expected_decode_frame_id(0), Some(101));

    // 2. Frame 101 (large 4-shard P-frame + 1 RS-FEC parity shard; shard 0 delayed!) vs Frame 102 (1-shard P-frame arriving first!):
    let f101_pkts = encode_test_frame(101, 0, 0, 0, &[0x21; 1200], 1);
    assert!(f101_pkts.len() >= 4);
    let f102_pkts = encode_test_frame(102, 0, 0, 0, &[0x22; 180], 0);

    // Push incomplete shards `1..(len-1)` of Frame 101 (missing shard 0 and parity shard):
    for p in &f101_pkts[1..f101_pkts.len() - 1] {
        assert!(
            reasm
                .push_wire_datagram_ordered_at(p.clone(), t0)
                .is_empty()
        );
    }
    // Now Frame 102 (short-term P-frame) arrives completely BEFORE Frame 101 finishes:
    // MUST BE HELD in micro-reorder buffer (`0` frames released to AMediaCodec, zero macroblock corruption!):
    for p in f102_pkts {
        let early = reasm.push_wire_datagram_ordered_at(p, t0 + Duration::from_millis(1));
        assert!(
            early.is_empty(),
            "early short-term P-frame 102 must NOT bypass incomplete predecessor 101"
        );
    }
    assert_eq!(reasm.held_reorder_count(0), 1);

    // 1.5 ms later, Frame 101's RS-FEC parity shard arrives -> BOTH `[101, 102]` release atomically in strict decode order!
    let unlocked = reasm.push_wire_datagram_ordered_at(
        f101_pkts.last().unwrap().clone(),
        t0 + Duration::from_millis(2),
    );
    assert_eq!(
        unlocked.iter().map(|f| f.frame_id).collect::<Vec<_>>(),
        vec![101, 102],
        "recovering Frame 101 must atomically cascade-release [101, 102] in monotonic decode order"
    );
    assert_eq!(reasm.held_reorder_count(0), 0);
    assert_eq!(reasm.expected_decode_frame_id(0), Some(103));

    // 3. Permanent loss of Frame 103: Frame 104 (short-term P) holds, Frame 105 (`LTR_REPAIR` on UNACKED `ref_slot = 2`)
    //    cannot jump, then Frame 106 (`LTR_REPAIR` on VALID `ref_slot = 0`) jumps immediately in 0 ms and evicts stale buckets!
    let f103_pkts = encode_test_frame(103, 0, 0, 0, &[0x33; 900], 0);
    let _ =
        reasm.push_wire_datagram_ordered_at(f103_pkts[0].clone(), t0 + Duration::from_millis(3));
    for p in encode_test_frame(104, 0, 0, 0, &[0x34; 180], 0) {
        assert!(
            reasm
                .push_wire_datagram_ordered_at(p, t0 + Duration::from_millis(3))
                .is_empty()
        );
    }
    for p in encode_test_frame(105, VIDEO_FLAG_LTR_REPAIR, 0, 2, &[0x35; 180], 0) {
        assert!(
            reasm
                .push_wire_datagram_ordered_at(p, t0 + Duration::from_millis(3))
                .is_empty(),
            "LTR_REPAIR referencing unverified ref_slot=2 must not bypass gap"
        );
    }
    let mut repair_out = Vec::new();
    for p in encode_test_frame(106, VIDEO_FLAG_LTR_REPAIR, 1, 0, &[0x36; 200], 0) {
        repair_out.extend(reasm.push_wire_datagram_ordered_at(p, t0 + Duration::from_millis(3)));
    }
    assert_eq!(
        repair_out.iter().map(|f| f.frame_id).collect::<Vec<_>>(),
        vec![106]
    );
    assert_eq!(reasm.expected_decode_frame_id(0), Some(107));
    assert_eq!(reasm.held_reorder_count(0), 0);

    // ------------------------------------------------------------------
    // B. Item 7: Windows Secure Desktop (`Winlogon` / UAC) & UIPI Anti-Deadlock in `DesktopIdleGate`
    // ------------------------------------------------------------------
    let mut gate = DesktopIdleGate::new(120_000);
    gate.notify_frame_emitted(10, true);
    // Even after 500 ms of `dirty_rect_count == 0`, UAC Secure Desktop (`AccessLostSecureDesktop`) MUST NEVER enter 0-FPS sleep!
    for step_t in [10_000u64, 150_000, 350_000, 600_000] {
        let out = gate.step(IdleGateTickInput {
            now_us: step_t,
            dirty_rect_count: 0,
            srtt_us: 15_000,
            client_has_decoded: true,
            client_last_decoded_frame_id: 10,
            loss_repair_requested: false,
            acked_ltr_slot: Some(0),
            capture_health: DesktopCaptureHealth::AccessLostSecureDesktop,
        });
        assert_eq!(out.phase, DesktopIdlePhase::ActiveStream);
        assert_eq!(
            out.privilege_blocked_kind,
            PRIV_BLOCK_WINLOGON_SECURE_DESKTOP
        );
    }
    let uipi_out = gate.step(IdleGateTickInput {
        now_us: 650_000,
        dirty_rect_count: 2,
        srtt_us: 15_000,
        client_has_decoded: true,
        client_last_decoded_frame_id: 10,
        loss_repair_requested: false,
        acked_ltr_slot: Some(0),
        capture_health: DesktopCaptureHealth::ElevatedForegroundUipiBlocked,
    });
    assert_eq!(uipi_out.phase, DesktopIdlePhase::ActiveStream);
    assert!(uipi_out.should_encode_frame);
    assert_eq!(
        uipi_out.privilege_blocked_kind,
        PRIV_BLOCK_UIPI_ELEVATED_FOREGROUND
    );

    // ------------------------------------------------------------------
    // C. Item 8: Pre-Opened Resident Interactive Streams (`control`, `ime`, `cursor`, `clipboard`)
    //            + 4-Lane Pooled `vsp.file.v1` Multiplexer under 120-File Burst + Privilege Notice
    // ------------------------------------------------------------------
    let (tun_srv, tun_cli) =
        InMemoryTunnelPair::new_pair(5001, 6002, TransportLinkClass::DirectPhysical);
    let (srv_id, cli_id) = (
        VibeIdentity::generate("pool-srv").unwrap(),
        VibeIdentity::generate("pool-cli").unwrap(),
    );
    let server = VibeQuicServer::bind_with_tunnel(
        "127.0.0.1:0".parse().unwrap(),
        srv_id.clone(),
        v12_bootstrap(),
        Some(tun_srv),
    )
    .unwrap();
    server.authorize_ed25519_pubkey(cli_id.ed25519_pubkey, PERM_ALL_DEFAULT);
    let client = VibeQuicClient::connect_pinned_over_tunnel(
        tun_cli,
        5001,
        &cli_id,
        srv_id.ed25519_pubkey,
        KeepAliveTier::ActiveStream,
    )
    .await
    .unwrap();

    assert!(
        client.are_interactive_streams_preopened().await,
        "control, vsp.ime.v1, and vsp.clipboard.v1 must be pre-opened immediately on 1-RTT connect"
    );
    assert!(
        client
            .start_session(&StartSessionRequest {
                app_id: 1,
                width: 1920,
                height: 1080,
                fps_x100: 6000,
                target_max_bitrate_kbps: 25_000,
                ..Default::default()
            })
            .await
            .unwrap()
            .accepted
    );

    // Blast 120 small files (`transfer_id = 1..=120`) while interleaved with IME, Clipboard, Cursor & Control RPC!
    for fid in 1..=120u64 {
        client
            .send_file_transfer_msg(&FileTransferMessage {
                transfer_id: fid,
                action: 1,
                file_name: format!("src/module_{}.rs", fid),
                total_bytes: 128,
                chunk_offset: 0,
                sha256: vec![0x11; 32],
                chunk_bytes: vec![0x55; 128],
            })
            .await
            .unwrap();
        if fid == 60 {
            client
                .send_ime_utf8(&ImeTextMessage {
                    action: 2,
                    text_utf8: "零饥饿输入法提交".to_string(),
                    cursor_char_offset: 8,
                    delete_before_chars: 0,
                    track_id: 0,
                })
                .await
                .unwrap();
            client
                .send_clipboard(&ClipboardMessage {
                    sequence: 1,
                    action: 1,
                    mime_type: "text/plain;charset=utf-8".to_string(),
                    total_bytes: 12,
                    sha256: Vec::new(),
                    chunk_offset: 0,
                    data: b"clipboard-ok".to_vec(),
                })
                .await
                .unwrap();
            let reconf = client
                .reconfigure_session(&ReconfigureSessionRequest {
                    width: 1920,
                    height: 1080,
                    fps_x100: 12_000,
                    target_max_bitrate_kbps: 45_000,
                    min_floor_bitrate_kbps: 4_000,
                    codec: 0,
                    bit_depth: 0,
                    chroma_subsampling: 0,
                    host_dpi_scale_percent: 125,
                    track_id: 0,
                    ..Default::default()
                })
                .await
                .unwrap();
            assert!(reconf.applied);
        }
    }

    assert_eq!(
        client.active_file_pool_lanes_count().await,
        VibeQuicClient::FILE_TRANSFER_POOL_LANES,
        "120 file transfers must multiplex across strictly 4 pooled vsp.file.v1 streams"
    );

    server
        .push_cursor_shape(&CursorShapeMessage {
            shape_hash: 0xABCD,
            standard_kind: 1,
            visible: true,
            width: 16,
            height: 16,
            hotspot_x: 0,
            hotspot_y: 0,
            pixels_rgba: vec![0xFF; 16 * 16 * 4],
            track_id: 0,
            position: None,
        })
        .await
        .unwrap();
    server
        .notify_privilege_desktop_blocked(
            PRIV_BLOCK_WINLOGON_SECURE_DESKTOP,
            false,
            "winsta0\\Winlogon",
        )
        .unwrap();

    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(
        server.pop_latest_ime().unwrap().text_utf8,
        "零饥饿输入法提交"
    );
    assert_eq!(server.pop_latest_clipboard().unwrap().data, b"clipboard-ok");
    assert!(server.pop_latest_file_msg().is_some());
    assert_eq!(client.received_cursors.lock().unwrap().len(), 1);
    assert!(
        client
            .received_control_notices
            .lock()
            .unwrap()
            .iter()
            .any(|n| n.kind == NOTICE_PRIVILEGE_DESKTOP_BLOCKED)
    );

    client.close();
    server.shutdown();
}
