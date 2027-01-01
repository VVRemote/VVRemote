//! Round 10 Decoupled Architecture & Security Hardening Verification Suite (`< 590` lines):
//! - `[P0-2]` Zero time-only `1.1 * SRTT` migration unclamp; dual-gate (`PATH_RESPONSE`/`2,200B` credit
//!   AND fresh post-migration `feedback_seq > migration_baseline_fb_seq`) required before unclamp.
//! - `[P0-3]` & Addendum #2.2: 256-slot (`32 × 8`) `AtomicPeerEpochFilter` strictly read-only on miss
//!   (zero pre-AEAD cache pollution), `release_peer_lock` on disconnect, `254/255` sentinel interception,
//!   piecewise `normalize_tunnel_epoch`, client `<= 32` unconfirmed epoch cap, and `1 pkt / 50 ms`
//!   cross-half-ring (`Δ_ep > 126`) AEAD probe resynchronization.
//! - Addendum #2.1: `WEAK_NET_MIGRATION_PROBE_BYTES = 376` (`3 * wire >= 1,200 B` RFC 9000 §8.1).
//! - `[P1-1]` & Addendum #2.3: Joint `(N, T, max_dgram)` `12 + 22*N + 12*T <= 1144` feedback budget
//!   even for `T = 16` tracks + saturating `avg_decode_time_us: u16` (`65,535 µs`).
//! - `[P1-2]`: `MIC_FLAG_CODEC_G711_VM = 0x10`, `VibeCUplinkMicInfo.flags`, `PERM_MIC_UPLINK` gate.
//! - `[P1-4]`: Differentiated CPace secret burn (short PIN burns on attempt #1; 128-bit token burns
//!   only on success or 5-min TTL with `200 ms` failed-attempt cooldown).
//! - `[P1-5]`: Dual-slot LTR `bits[3:2]` fallback, dynamic `stripe_cap` migration clamp (`1120 B`),
//!   strict `0x01` `pad_len < stripe_len` & `0x06` `256 KiB` / `256`-shard `VideoAuxReassembler` bounds,
//!   and the 4 new Vibepollo C-ABI server exports.

use std::ffi::{CStr, CString};
use std::ptr;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crate::audio_duplex::{MIC_FLAG_CLIENT_HW_AEC_ACTIVE, MIC_FLAG_CODEC_G711_VM, MIC_FLAG_VAD_SPEECH};
use crate::channels::{CURSOR_KIND_HAND, default_supported_channels};
use crate::client::WEAK_NET_MIGRATION_PROBE_BYTES;
use crate::congestion::{
    MIGRATION_UNVALIDATED_CAP_KBPS, QUIC_MAX_DPLPMTUD_UPPER_BOUND, SharedGccPacingHandle,
};
use crate::crypto_pair::VibeIdentity;
use crate::dgram_feedback::{
    PacketArrivalSample, TrackDecodeFeedbackBlock, TransportFeedbackPacket,
};
use crate::dgram_video::{
    SAFE_DGRAM_STRIPE_CAP, VideoShardHeader, compute_dynamic_dgram_stripe_cap,
};
use crate::endpoint::{HostBootstrapSnapshot, VibeQuicClient, VibeQuicServer};
use crate::gcc::{LossRecoveryAction, VibeGccController};
use crate::ltr_tracker::LtrSlotTracker;
use crate::media_caps::{
    CODEC_HEVC, MAX_VIDEO_AUX_UNCOMPRESSED_BYTES, MediaCapabilityCatalog, VideoAuxReassembler,
    VideoAuxShardHeader,
};
use crate::protocol::{
    AppSummary, DGRAM_VIDEO_SHARD, HostCapabilities, PERM_INPUT, PERM_LAUNCH,
    PERM_MIC_UPLINK, PERM_PRESENCE, RECONFIG_TIER_SURFACE_CODEC_REINIT,
};
use crate::transport_overlay::AtomicPeerEpochFilter;
use crate::transport_ula::{is_tunnel_control_sentinel_epoch, normalize_tunnel_epoch};
use crate::{
    SERVERS, VibeCReconfigureEvent, VibeCServerGamepadEvent, VibeCUplinkMicInfo,
    vibe_client_close, vibe_client_connect_and_launch_with_catalog,
    vibe_client_reconfigure_session_ex, vibe_client_send_gamepad_state,
    vibe_client_send_uplink_mic, vibe_client_send_uplink_mic_with_flags,
    vibe_client_set_cursor_mode, vibe_free_string, vibe_identity_destroy, vibe_identity_generate,
    vibe_server_active_client_permissions, vibe_server_authorize_ed25519,
    vibe_server_cursor_event, vibe_server_pop_gamepad_event, vibe_server_pop_reconfigure_event,
    vibe_server_pop_uplink_mic, vibe_server_start, vibe_server_stop,
};

fn build_r10_bootstrap() -> HostBootstrapSnapshot {
    HostBootstrapSnapshot {
        server_uuid: "r10-audit-uuid".into(),
        host_name: "R10-Audit-Host".into(),
        running_app_id: 0,
        running_app_title: String::new(),
        active_width: 1920,
        active_height: 1080,
        active_fps_x100: 12_000,
        applist_etag: "etag-r10".into(),
        capabilities: HostCapabilities {
            video_codecs_mask: 0x0F,
            hdr10_capable: true,
            virtual_display_capable: true,
            ltr_frame_repair_capable: true,
            dynamic_session_reconfigure: true,
            max_quic_datagram_payload: QUIC_MAX_DPLPMTUD_UPPER_BOUND as u32,
            supported_extension_channels: default_supported_channels(),
            media_catalog: Some(MediaCapabilityCatalog::default_desktop_host_catalog()),
            toggleable_e2e_observability: true,
        },
        apps: vec![AppSummary {
            app_id: 1,
            app_uuid: "app-1".into(),
            title: "Desktop".into(),
            hdr_supported: true,
        }],
    }
}

#[test]
fn test_p0_2_dual_gate_migration_clamp_never_expires_on_timer_and_requires_fresh_fb_seq() {
    assert_eq!(WEAK_NET_MIGRATION_PROBE_BYTES, 376);
    assert!((WEAK_NET_MIGRATION_PROBE_BYTES + 29) * 3 >= 1_200);

    let pacing = SharedGccPacingHandle::new(80_000);
    pacing.enter_migration_unvalidated_clamp(4_000); // Wi-Fi 4 ms pre-handover SRTT
    std::thread::sleep(Duration::from_millis(12)); // > 1.1 * 4ms = 4.4ms!
    assert!(
        pacing.is_migration_clamp_active(),
        "Pure-timer unclamp MUST NOT exist: clamp must stay active after 12 ms (> 1.1 * 4 ms)!"
    );
    assert_eq!(
        pacing.effective_encoder_bitrate_kbps(),
        MIGRATION_UNVALIDATED_CAP_KBPS as u32
    );

    // Gate (b) alone is NOT enough without Gate (a) path validation:
    assert!(!pacing.note_post_migration_feedback_confirmed());
    assert!(pacing.is_migration_clamp_active());

    // Gate (a) (`>= 2,200 B` verified credit or `PATH_RESPONSE`) + Gate (b) releases the clamp:
    pacing.note_migration_probe_credit(2_200);
    assert!(!pacing.is_migration_clamp_active());
    assert_eq!(pacing.effective_encoder_bitrate_kbps(), 80_000);

    // Verify `VibeGccController` ignores stale pre-migration `feedback_seq <= baseline` for ramp:
    let mut gcc = VibeGccController::new(80_000, 3_000, 6_000, 0);
    let fb_pre = TransportFeedbackPacket {
        feedback_seq: 10,
        received_packets_window: 8,
        samples: vec![PacketArrivalSample {
            tw_seq: 1,
            send_ts_us: 1_000,
            recv_ts_us: 2_000,
            wire_bytes: 1200,
        }],
        ..Default::default()
    };
    let _ = gcc.on_transport_feedback(&fb_pre, Some(4_000));
    gcc.on_path_changed(None);
    gcc.enter_transient_handover_clamp(18_000);
    gcc.set_migration_path_validated(false);
    assert!(!gcc.is_fresh_post_migration_feedback(10));
    assert!(gcc.is_fresh_post_migration_feedback(11));

    let fb_unvalidated = TransportFeedbackPacket {
        feedback_seq: 11,
        received_packets_window: 8,
        samples: vec![PacketArrivalSample {
            tw_seq: 2,
            send_ts_us: 50_000,
            recv_ts_us: 51_000,
            wire_bytes: 1200,
        }],
        ..Default::default()
    };
    let dec_unval = gcc.on_transport_feedback(&fb_unvalidated, Some(70_000));
    assert!(
        dec_unval.recommended_encoder_bitrate_kbps <= 19_500,
        "handover_recover_steps must NOT ramp before migration_path_validated == true, got {}",
        dec_unval.recommended_encoder_bitrate_kbps
    );
}

#[test]
fn test_p0_3_epoch_filter_256_slots_readonly_miss_sentinels_and_cross_half_ring_probe() {
    assert_eq!(normalize_tunnel_epoch(0), 1);
    assert_eq!(normalize_tunnel_epoch(1), 1);
    assert_eq!(normalize_tunnel_epoch(253), 253);
    assert_eq!(normalize_tunnel_epoch(254), 1);
    assert_eq!(normalize_tunnel_epoch(255), 1);
    assert!(is_tunnel_control_sentinel_epoch(254));
    assert!(is_tunnel_control_sentinel_epoch(255));
    assert!(!is_tunnel_control_sentinel_epoch(253));

    let filter = AtomicPeerEpochFilter::new();
    assert!(!filter.accept_inbound(9001, 254, &[0x40; 32]));
    assert!(!filter.accept_inbound(9001, 255, &[0x40; 32]));
    assert_eq!(filter.intercepted_sentinels.load(Ordering::Relaxed), 2);

    // 1. Flood 5,000 spoofed unauthenticated `peer_id`s on `accept_inbound`: MUST NOT allocate
    //    or evict any slot (strictly read-only on miss!).
    for spoof_pid in 10_000..15_000u32 {
        assert!(filter.accept_inbound(spoof_pid, 200, &[0x40; 32]));
    }
    assert_eq!(filter.dropped_stale.load(Ordering::Relaxed), 0);

    // 2. Pin 8 active AEAD peers in the SAME associative set (`pid * 0x9E37_79B9 >> 27 & 31 == 0`)
    //    and verify spoofed unauthenticated floods NEVER evict any of the 8 pinned ways!
    let mut same_set_peers = Vec::new();
    let mut cand = 1u32;
    while same_set_peers.len() < 9 {
        if (((cand.wrapping_mul(0x9E37_79B9) >> 27) as usize) & 31) == 0 {
            same_set_peers.push(cand);
        }
        cand += 1;
    }
    for &pid in &same_set_peers[..8] {
        filter.commit_authenticated_epoch(pid, 10, true);
    }
    let ninth_unknown = same_set_peers[8];
    for _ in 0..64 {
        assert!(
            filter.accept_inbound(ninth_unknown, 250, &[0x40; 32]),
            "9th unknown peer in full 8-way set must pass statelessly without evicting AEAD slots"
        );
    }
    for &pid in &same_set_peers[..8] {
        assert!(
            !filter.accept_inbound(pid, 9, &[0x40; 32]),
            "pinned AEAD peer {} must still be locked at epoch=10 (epoch=9 stale dropped)!",
            pid
        );
    }

    // 3. Cross-half-ring (`aead_ep = 10`, `new_ep = 160` -> `Δ_ep = 150 > 126`, `back_dist = 103 > 16`):
    //    First packet passes as `1 pkt / 50 ms` AEAD probe; immediate 2nd packet within 50ms drops;
    //    `commit_authenticated_epoch(..., true)` resynchronizes `aead_ep = 160`; `release_peer_lock` frees slot!
    let p0 = same_set_peers[0];
    assert!(filter.accept_inbound(p0, 160, &[0x40; 32]));
    assert!(!filter.accept_inbound(p0, 160, &[0x40; 32]));
    filter.commit_authenticated_epoch(p0, 160, true);
    assert!(filter.accept_inbound(p0, 160, &[0x40; 32]));
    assert!(filter.release_peer_lock(p0));
    assert!(filter.accept_inbound(p0, 10, &[0x40; 32]));
}

#[test]
fn test_p1_1_feedback_16_tracks_mtu_budget_saturating_decode_time_and_p1_5_bounds() {
    assert_eq!(TrackDecodeFeedbackBlock::saturating_decode_time_u16(12_345), 12_345);
    assert_eq!(TrackDecodeFeedbackBlock::saturating_decode_time_u16(90_000), u16::MAX);
    assert_eq!(TrackDecodeFeedbackBlock::saturating_decode_time_u16(u32::MAX), u16::MAX);

    let mut extra_tracks = Vec::new();
    for tid in 1..20u8 {
        extra_tracks.push(TrackDecodeFeedbackBlock {
            track_id: tid,
            ltr_control_byte: 0,
            avg_decode_time_us: TrackDecodeFeedbackBlock::saturating_decode_time_u16(100_000),
            last_acked_ltr_frame_id: 0,
            last_decoded_frame_id: tid as u32,
        });
    }
    let fb = TransportFeedbackPacket {
        feedback_seq: 99,
        received_packets_window: 60,
        lost_packets_window: 0,
        decoder_pending_frames: 1,
        track_id: 0,
        ltr_control_byte: 0,
        avg_decode_time_us: TrackDecodeFeedbackBlock::saturating_decode_time_u16(80_000),
        last_acked_ltr_frame_id: 0,
        last_decoded_frame_id: 100,
        samples: (0..48)
            .map(|i| PacketArrivalSample {
                tw_seq: 1000 + i,
                send_ts_us: 10_000 + (i as u64) * 500,
                recv_ts_us: 12_000 + (i as u64) * 500,
                wire_bytes: 1200,
            })
            .collect(),
        extra_track_blocks: extra_tracks,
    };
    let wire = fb.encode_bounded(1144);
    assert!(
        wire.len() <= 1144,
        "16-display feedback with 48 samples must fit <= 1144 B MTU floor, got {} B",
        wire.len()
    );
    let dec = TransportFeedbackPacket::decode(wire).unwrap();
    assert_eq!(dec.track_blocks().len(), 16);
    assert_eq!(dec.samples.len(), (1144 - 12 - 12 * 16) / 22); // 42 samples, keeping newest!
    assert_eq!(dec.samples.last().unwrap().tw_seq, 1047);
    assert_eq!(dec.avg_decode_time_us, u16::MAX);

    // Dual-slot LTR `bits[3:2]` fallback when slot 1 overwrite is lost:
    let mut tracker = LtrSlotTracker::with_max_slots(2);
    assert_eq!(tracker.record_server_ltr_emitted(10), 0);
    tracker.apply_authoritative_client_ltr_state_with_mask(true, 0, 10, 0b01);
    assert_eq!(tracker.acked_slot(), Some((0, 10)));
    assert_eq!(tracker.record_server_ltr_emitted(20), 1);
    tracker.apply_authoritative_client_ltr_state_with_mask(true, 1, 20, 0b11);
    assert_eq!(tracker.acked_slot(), Some((1, 20)));
    // Server overwrites slot 1 with frame 30 (which drops in flight), while slot 0 (frame 10) survives!
    assert_eq!(tracker.record_server_ltr_emitted(30), 0);
    assert_eq!(
        tracker.acked_slot(),
        Some((1, 20)),
        "Slot 1 (frame 20) must remain confirmed fallback while slot 0 (frame 30) is in flight!"
    );
    if let LossRecoveryAction::EncodeLtrRepairPFrame {
        ltr_slot,
        ltr_frame_id,
        ..
    } = tracker.plan_loss_recovery(20_000, false)
    {
        assert_eq!((ltr_slot, ltr_frame_id), (1, 20));
    } else {
        panic!("expected dual-slot fallback EncodeLtrRepairPFrame to surviving slot 1");
    }

    // Dynamic `stripe_cap` & strict `0x01` `pad_len < stripe_len` & `0x06` `VideoAuxReassembler` bounds:
    assert_eq!(compute_dynamic_dgram_stripe_cap(1408, false), 1384);
    assert_eq!(
        compute_dynamic_dgram_stripe_cap(1408, true),
        SAFE_DGRAM_STRIPE_CAP
    );
    let mut bad_shard = [0u8; 32];
    bad_shard[0] = DGRAM_VIDEO_SHARD;
    bad_shard[20] = 2; // shard_idx (2) >= data_shards (1) + parity_shards (0) -> invalid!
    bad_shard[21] = 1;
    assert!(
        VideoShardHeader::decode(bytes::Bytes::copy_from_slice(&bad_shard)).is_none(),
        "out-of-bounds shard_idx/data_shards must be rejected at wire decode"
    );
    let mut reasm = crate::reassembler::VideoFrameReassembler::new();
    let hdr_s0 = VideoShardHeader {
        flags: 0,
        epoch_and_ltr: 0x10,
        track_id: 0,
        tw_seq: 1,
        send_ts_us: 1_000,
        frame_id: 7,
        shard_idx: 0,
        data_shards: 2,
        parity_shards: 0,
        reserved: 0,
    };
    let mut hdr_s1 = hdr_s0;
    hdr_s1.shard_idx = 1;
    hdr_s1.tw_seq = 2;
    // 2 stripes of 16B = 32B total -> avail_after_len = 28B; exact_len = 8B -> pad_len = 20B >= stripe_len (16B)!
    let mut s0_bytes = [0u8; 16];
    s0_bytes[0..4].copy_from_slice(&8u32.to_le_bytes());
    assert!(reasm.push_wire_datagram(hdr_s0.encode_raw(&s0_bytes)).is_none());
    assert!(
        reasm
            .push_wire_datagram(hdr_s1.encode_raw(&[0u8; 16]))
            .is_none(),
        "pad_len >= stripe_len envelope must be rejected by DatagramFrameBucket!"
    );

    let mut aux_reasm = VideoAuxReassembler::new();
    let bad_aux = VideoAuxShardHeader {
        aux_kind: 1,
        track_id: 0,
        epoch_low8: 1,
        frame_id: 1,
        aux_idx: 0,
        aux_total: 2,
        uncompressed_len: (MAX_VIDEO_AUX_UNCOMPRESSED_BYTES as u32) + 1,
    };
    assert!(!bad_aux.is_valid_bounds());
    assert!(aux_reasm.push_shard(bad_aux, bytes::Bytes::from_static(&[1; 64])).is_none());
}

#[tokio::test]
async fn test_p1_4_cpace_short_pin_vs_128bit_token_burn_and_phase2_c_abi_exports() {
    let srv_id = VibeIdentity::generate("p14-host").unwrap();
    let cli_id = VibeIdentity::generate("p14-cli").unwrap();
    let server =
        VibeQuicServer::bind("127.0.0.1:0".parse().unwrap(), srv_id, build_r10_bootstrap())
            .unwrap();

    // 1. Short PIN (`< 32` chars) burns on the VERY FIRST failed `PairConfirm` attempt:
    server.set_pairing_pin(Some("123456".into()));
    assert!(
        VibeQuicClient::pair_with_server(
            server.local_addr(),
            &cli_id,
            "dev-1",
            "Artemis",
            "999999",
        )
        .await
        .is_err()
    );
    assert!(
        VibeQuicClient::pair_with_server(
            server.local_addr(),
            &cli_id,
            "dev-1",
            "Artemis",
            "123456",
        )
        .await
        .is_err(),
        "Short PIN must be burned after 1 failed attempt!"
    );

    // 2. High-entropy 128-bit enrollment token (`>= 32` chars) survives a wrong-token attempt,
    //    enforces `200 ms` cooldown, succeeds after cooldown, and burns immediately on success:
    let (parsed_uri, full_uri) = server.arm_one_time_enrollment_uri(None).unwrap();
    let wrong_uri = full_uri.replace(&parsed_uri.secret_token, &"A".repeat(32));
    assert!(
        VibeQuicClient::pair_with_enrollment_uri(&wrong_uri, &cli_id, "dev-1", "Artemis")
            .await
            .is_err()
    );
    // Immediate retry within 200ms hits cooldown without burning the valid token:
    assert!(
        VibeQuicClient::pair_with_enrollment_uri(&full_uri, &cli_id, "dev-1", "Artemis")
            .await
            .is_err()
    );
    tokio::time::sleep(Duration::from_millis(220)).await;
    assert!(
        VibeQuicClient::pair_with_enrollment_uri(&full_uri, &cli_id, "dev-1", "Artemis")
            .await
            .is_ok(),
        "Valid 128-bit enrollment URI must succeed after 200ms cooldown!"
    );
    assert!(
        VibeQuicClient::pair_with_enrollment_uri(&full_uri, &cli_id, "dev-2", "Artemis")
            .await
            .is_err(),
        "128-bit enrollment URI must burn immediately on successful pairing!"
    );
    server.shutdown();

    // 3. Verify the 4 new Vibepollo C-ABI server exports + `MIC_FLAG_CODEC_G711_VM` & `PERM_MIC_UPLINK`:
    let srv_cn = CString::new("ffi-p2-srv").unwrap();
    let cli_cn = CString::new("ffi-p2-cli").unwrap();
    let (mut srv_pub, mut cli_pub) = (ptr::null_mut(), ptr::null_mut());
    let srv_ih = unsafe { vibe_identity_generate(srv_cn.as_ptr(), &mut srv_pub) };
    let cli_ih = unsafe { vibe_identity_generate(cli_cn.as_ptr(), &mut cli_pub) };
    let srv_hex = unsafe { CStr::from_ptr(srv_pub).to_str().unwrap().to_owned() };
    let cli_hex = unsafe { CStr::from_ptr(cli_pub).to_str().unwrap().to_owned() };
    vibe_free_string(srv_pub);
    vibe_free_string(cli_pub);

    let bind_c = CString::new("127.0.0.1:0").unwrap();
    let host_c = CString::new("FFI-P2-Host").unwrap();
    let mut port = 0u16;
    let srv_h = unsafe { vibe_server_start(bind_c.as_ptr(), srv_ih, host_c.as_ptr(), &mut port) };
    let mut perms_out = 99u32;
    assert_eq!(
        unsafe { vibe_server_active_client_permissions(srv_h, &mut perms_out) },
        0
    );
    assert_eq!(perms_out, 0);

    let custom_perms = PERM_LAUNCH | PERM_INPUT | PERM_PRESENCE | PERM_MIC_UPLINK;
    let cli_c = CString::new(cli_hex).unwrap();
    assert_eq!(
        unsafe { vibe_server_authorize_ed25519(srv_h, cli_c.as_ptr(), custom_perms) },
        0
    );
    let addr_c = CString::new(format!("127.0.0.1:{}", port)).unwrap();
    let srv_c = CString::new(srv_hex).unwrap();
    let mut init_kbps = 0u32;
    let cli_h = unsafe {
        vibe_client_connect_and_launch_with_catalog(
            addr_c.as_ptr(),
            cli_ih,
            srv_c.as_ptr(),
            1,
            1920,
            1080,
            6_000,
            25_000,
            cr#"{"requestMicUplink":true,"supportsDuplexMicVm":true,"videoProfiles":[{"codec":1}]}"#.as_ptr(),
            &mut init_kbps,
        )
    };
    assert!(cli_h > 0);
    assert_eq!(
        unsafe { vibe_server_active_client_permissions(srv_h, &mut perms_out) },
        1
    );
    assert_eq!(perms_out, custom_perms);

    // StartSession already queued initial Tier-3 VibeCReconfigureEvent; also trigger a live reconfigure:
    let mut tier_out = 0u32;
    assert!(
        unsafe {
            vibe_client_reconfigure_session_ex(
                cli_h, 0, 2560, 1440, 12_000, CODEC_HEVC, 1, 1, 150, 40_000, 1, &mut tier_out,
            )
        } >= 1
    );
    let mut rcfg = VibeCReconfigureEvent::default();
    assert_eq!(
        unsafe { vibe_server_pop_reconfigure_event(srv_h, &mut rcfg) },
        1
    );
    assert_eq!(
        (rcfg.width, rcfg.height, rcfg.refresh_tier),
        (1920, 1080, RECONFIG_TIER_SURFACE_CODEC_REINIT as u8)
    );
    assert_eq!(
        unsafe { vibe_server_pop_reconfigure_event(srv_h, &mut rcfg) },
        1
    );
    assert_eq!((rcfg.width, rcfg.height, rcfg.host_dpi_scale_percent), (2560, 1440, 150));

    // Gamepad event + Cursor shape push via active `vibe_server_cursor_event` + VM G.711 mic flag:
    assert_eq!(
        vibe_client_send_gamepad_state(cli_h, 0, 1, 0x0010, 0, 0, -1234, 5678, 0, 0),
        0
    );
    assert_eq!(vibe_client_set_cursor_mode(cli_h, 1), 0);
    let media_session_id = SERVERS
        .get(&srv_h)
        .and_then(|s| s.state.streaming_client())
        .map(|c| c.media_session_id.load(std::sync::atomic::Ordering::Acquire))
        .expect("streaming client session id must exist");
    let invalid_cursor_meta: [i32; 11] = [0, CURSOR_KIND_HAND as i32, 1, 0, 0, 2, 2, 0xABCD, 0, -1, -1];
    assert_eq!(
        unsafe {
            vibe_server_cursor_event(
                srv_h,
                media_session_id,
                &invalid_cursor_meta,
                [255u8; 16].as_ptr(),
                15, // mismatched byte count != 2*2*4 -> rejected
            )
        },
        -1
    );
    let valid_cursor_meta: [i32; 11] = [0, CURSOR_KIND_HAND as i32, 1, 1, 2, 0, 0, 0xABCD, 0, -1, -1];
    assert_eq!(
        unsafe {
            vibe_server_cursor_event(
                srv_h,
                media_session_id,
                &valid_cursor_meta,
                ptr::null(),
                0,
            )
        },
        0
    );

    let mut vm_pkt = [0x7Fu8; 164];
    vm_pkt[0] = b'V';
    vm_pkt[1] = b'M';
    vm_pkt[2..4].copy_from_slice(&480u16.to_le_bytes());
    assert_eq!(
        unsafe { vibe_client_send_uplink_mic(cli_h, 9, 1, 0, 5_000, vm_pkt.as_ptr(), 164) },
        0
    );
    assert_eq!(
        unsafe {
            vibe_client_send_uplink_mic_with_flags(
                cli_h,
                10,
                MIC_FLAG_VAD_SPEECH,
                0,
                5_000,
                vm_pkt.as_ptr(),
                164,
            )
        },
        0
    );

    let deadline = Instant::now() + Duration::from_millis(400);
    let mut gp = VibeCServerGamepadEvent::default();
    let mut got_gp = false;
    let mut mic_info = VibeCUplinkMicInfo::default();
    let mut mic_buf = [0u8; 256];
    let mut got_mic = false;
    while Instant::now() < deadline && (!got_gp || !got_mic) {
        if !got_gp && unsafe { vibe_server_pop_gamepad_event(srv_h, &mut gp) } == 1 {
            got_gp = true;
        }
        if !got_mic
            && unsafe { vibe_server_pop_uplink_mic(srv_h, &mut mic_info, mic_buf.as_mut_ptr(), 256) }
                == 1
        {
            got_mic = true;
        }
        if !got_gp || !got_mic {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    assert!(got_gp);
    assert_eq!((gp.button_flags, gp.lx, gp.ly, gp.controller_id), (0x0010, -1234, 5678, 0));
    assert!(got_mic);
    assert_eq!(
        mic_info.flags,
        MIC_FLAG_VAD_SPEECH | MIC_FLAG_CLIENT_HW_AEC_ACTIVE | MIC_FLAG_CODEC_G711_VM
    );

    vibe_client_close(cli_h);
    vibe_server_stop(srv_h);
    vibe_identity_destroy(cli_ih);
    vibe_identity_destroy(srv_ih);
}
