use std::ffi::CString;
use std::net::IpAddr;
use std::num::{NonZeroU32, NonZeroU64};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use bytes::Bytes;
use quinn::SendDatagramError;

use crate::channels::default_supported_channels;
use crate::congestion::{KeepAliveTier, QUIC_MAX_DPLPMTUD_UPPER_BOUND};
use crate::crypto_pair::VibeIdentity;
use crate::desktop_abr::{
    CURSOR_LRU_RAW_CAP_BYTES, CursorLruByteTracker, DesktopIdleGate, DesktopIdlePhase,
    IdleGateTickInput, RoiDirtyRect, RoiQpMapBuilder, SpsVuiLowLatencyParams,
};
use crate::endpoint::{HostBootstrapSnapshot, VibeQuicClient, VibeQuicServer};
use crate::gcc::LtrSlotTracker;
use crate::media_caps::{
    AUDIO_LAYOUT_SURROUND_7_1, CHROMA_420, CHROMA_444, CODEC_AV1, CODEC_HEVC, MediaCapabilityCatalog,
    SIDEBAND_TLV_DOLBY_VISION_RPU, SIDEBAND_TLV_HDR10_PLUS_ST2094_40, TRANSFER_ST2084_PQ,
    VideoSidebandTlv, negotiate_media_capabilities,
};
use crate::observability::VideoE2eTimingExt;
use crate::packetizer::{
    DatagramChannel, PacketizeFrameInput, VideoFrameReassembler, VideoPacketizer,
};
use crate::protocol::{
    AppSummary, DGRAM_TIMING_PROBE, HostCapabilities, NOTICE_PATH_MIGRATED,
    NOTICE_RELAY_CIRCUIT_TRIPPED, PERM_ALL_DEFAULT, StartSessionRequest, TransportFeedbackPacket,
    VIDEO_FLAG_END_OF_FRAME, VIDEO_FLAG_KEYFRAME, VideoShardHeader,
};
use crate::transport::{
    InMemoryTunnelPair, PathProfileChanged, PeerSlotTable, TransportLinkClass,
    is_synthetic_tunnel_ip,
};
use crate::{
    vibe_client_close, vibe_client_connect_and_launch_with_catalog, vibe_identity_destroy,
    vibe_identity_generate, vibe_server_authorize_ed25519, vibe_server_start, vibe_server_stop,
};

const ANDROID_CAMELCASE_CATALOG: &str = r#"{
    "maxWidth": 3840, "maxHeight": 2160, "maxFps": 120, "maxLtrSlots": 2,
    "supportsSubframeSlice": true, "maxSlicesPerFrame": 4,
    "supportsZeroCopyGpuUpscale": true, "supportsSpatializerBed": true,
    "displayHdrMaxLuminanceNits": 1000.0,
    "videoProfiles": [
        {"codec": "AV1", "bitDepth": 10, "chroma": "4:4:4", "colorTransfer": "ST2084_PQ",
         "hardwareAccelerated": true, "lowLatencyMode": true, "maxBitrateKbps": 120000},
        {"codec": "HEVC", "bitDepth": 10, "chroma": "4:2:0", "colorTransfer": "ST2084_PQ",
         "hardwareAccelerated": true, "lowLatencyMode": true, "maxBitrateKbps": 100000}
    ]
}"#;

pub(crate) fn v12_bootstrap() -> HostBootstrapSnapshot {
    HostBootstrapSnapshot {
        server_uuid: "v12-host-uuid".into(),
        host_name: "Vibepollo-v12".into(),
        running_app_id: 0,
        running_app_title: String::new(),
        active_width: 2560,
        active_height: 1440,
        active_fps_x100: 12_000,
        applist_etag: "etag-v12".into(),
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
            app_uuid: "desktop-v12".into(),
            title: "Desktop".into(),
            hdr_supported: true,
        }],
    }
}

pub(crate) struct MockShrinkingChannel {
    pub(crate) cur_max: AtomicUsize,
    pub(crate) shrink_after_sends: usize,
    pub(crate) shrunk_max: usize,
    pub(crate) send_calls: AtomicUsize,
    pub(crate) wire_packets: Mutex<Vec<Bytes>>,
}

impl DatagramChannel for MockShrinkingChannel {
    fn max_datagram_size(&self) -> Option<usize> {
        Some(self.cur_max.load(Ordering::Acquire))
    }
    fn send_datagram(&self, data: Bytes) -> Result<(), SendDatagramError> {
        let call_idx = self.send_calls.fetch_add(1, Ordering::AcqRel);
        if call_idx == self.shrink_after_sends {
            self.cur_max.store(self.shrunk_max, Ordering::Release);
            return Err(SendDatagramError::TooLarge);
        }
        if data.len() > self.cur_max.load(Ordering::Acquire) {
            return Err(SendDatagramError::TooLarge);
        }
        self.wire_packets.lock().unwrap().push(data);
        Ok(())
    }
    fn send_uni_video_stream(
        &self,
        vvf1_frame: Bytes,
        _meta: crate::packetizer::UniVideoStreamMeta,
        probe: Option<crate::observability::ObservabilityProbePacket>,
    ) -> Result<bool, String> {
        self.wire_packets.lock().unwrap().push(vvf1_frame);
        if let Some(p) = probe {
            let _ = self.send_datagram(p.encode());
        }
        Ok(true)
    }
}

#[test]
fn test_v12_gf256_rs_fec_erasure_sideband_hdr_tlv_shard0_drop_and_tail_padding_exact_restore() {
    let payload: Vec<u8> = (0..3117).map(|i| ((i * 73 + 19) & 0xFF) as u8).collect();
    let sidebands = vec![
        VideoSidebandTlv {
            tlv_type: SIDEBAND_TLV_HDR10_PLUS_ST2094_40,
            flags: 0x01,
            value: Bytes::from_static(&[0xB5, 0x00, 0x3C, 0x11, 0x22, 0x33, 0x44]),
        },
        VideoSidebandTlv {
            tlv_type: SIDEBAND_TLV_DOLBY_VISION_RPU,
            flags: 0x02,
            value: Bytes::from_static(&[0x19, 0x08, 0x09, 0xAA, 0xBB]),
        },
    ];
    let chan = MockShrinkingChannel {
        cur_max: AtomicUsize::new(626),
        shrink_after_sends: usize::MAX,
        shrunk_max: 626,
        send_calls: AtomicUsize::new(0),
        wire_packets: Mutex::new(Vec::new()),
    };
    let tw_seq = crate::packetizer::MediaSequence::new(1);
    let stats = VideoPacketizer::send_frame(
        &chan,
        &tw_seq,
        || 50_000,
        &PacketizeFrameInput {
            track_id: 0, media_epoch: 3, frame_id: 77, base_flags: 0,
            mark_slot: 2, ref_slot: 1, fec_pct: 50, min_parity_shards: 3,
            sideband_tlvs: &sidebands, raw_slices: &[&payload],
            host_timing_probe: Some(VideoE2eTimingExt {
                host_capture_dur_us: 800, host_encode_queue_us: 100, host_encode_dur_us: 1900, host_pacer_hold_us: 50,
            }),
        },
    )
    .unwrap();
    assert_eq!((stats.total_data_shards, stats.total_parity_shards), (6, 3));
    assert!(stats.timing_probe_emitted);

    let pkts = chan.wire_packets.lock().unwrap().clone();
    assert_eq!(pkts.iter().filter(|p| p[0] == DGRAM_TIMING_PROBE).count(), 1);
    let video_pkts: Vec<Bytes> = pkts.into_iter().filter(|p| p[0] != DGRAM_TIMING_PROBE).collect();
    assert_eq!(video_pkts.len(), 9);

    let mut reasm = VideoFrameReassembler::new();
    let mut out_frame = None;
    for (idx, dgram) in video_pkts.into_iter().enumerate() {
        if idx == 0 || idx == 3 || idx == 5 {
            continue;
        }
        if let Some(f) = reasm.push_wire_datagram(dgram) {
            out_frame = Some(f);
        }
    }
    let recovered = out_frame.expect("GF(2^8) RS-FEC must recover 3 erased data shards");
    assert_eq!((recovered.frame_id, recovered.mark_slot, recovered.ref_slot), (77, 2, 1));
    assert_eq!(recovered.sideband_tlvs, sidebands);
    assert_eq!(recovered.payload.as_ref(), payload.as_slice());
}

#[test]
fn test_v12_packetizer_mid_flight_too_large_seamless_vvf1_promotion_and_100_nal_gather() {
    let slice_payload: Vec<u8> = (0..2600).map(|i| ((i * 31 + 7) & 0xFF) as u8).collect();
    let chan = MockShrinkingChannel {
        cur_max: AtomicUsize::new(1144),
        shrink_after_sends: 1,
        shrunk_max: 600,
        send_calls: AtomicUsize::new(0),
        wire_packets: Mutex::new(Vec::new()),
    };
    let stats = VideoPacketizer::send_frame(
        &chan,
        &crate::packetizer::MediaSequence::new(10),
        || 90_000,
        &PacketizeFrameInput {
            track_id: 1, media_epoch: 1, frame_id: 202, base_flags: VIDEO_FLAG_END_OF_FRAME, mark_slot: 1, ref_slot: 0,
            fec_pct: 20, min_parity_shards: 1,
            sideband_tlvs: &[], raw_slices: &[&slice_payload], host_timing_probe: None,
        },
    )
    .unwrap();
    assert!(stats.used_uni_stream, "mid-flight TooLarge must promote cleanly to VVF1 stream");
    let wire = chan.wire_packets.lock().unwrap().clone();
    let mut reasm = VideoFrameReassembler::new();
    let done = wire
        .into_iter()
        .find_map(|p| reasm.push_wire_datagram(p))
        .expect("VVF1 stream promotion recovery");
    assert_eq!(done.payload.as_ref(), slice_payload.as_slice());

    let raw_storage: Vec<Vec<u8>> = (0..100u8).map(|s| vec![s; 700 + (s as usize) * 3]).collect();
    let raw_refs: Vec<&[u8]> = raw_storage.iter().map(Vec::as_slice).collect();
    let expected: Vec<u8> = raw_storage.concat();
    let chan2 = MockShrinkingChannel {
        cur_max: AtomicUsize::new(526),
        shrink_after_sends: usize::MAX,
        shrunk_max: 526,
        send_calls: AtomicUsize::new(0),
        wire_packets: Mutex::new(Vec::new()),
    };
    let stats2 = VideoPacketizer::send_frame(
        &chan2,
        &crate::packetizer::MediaSequence::new(1),
        || 123_456,
        &PacketizeFrameInput {
            track_id: 0, media_epoch: 2, frame_id: 500, base_flags: VIDEO_FLAG_KEYFRAME, mark_slot: 0, ref_slot: 0,
            fec_pct: 35, min_parity_shards: 1,
            sideband_tlvs: &[], raw_slices: &raw_refs, host_timing_probe: Some(VideoE2eTimingExt::default()),
        },
    )
    .unwrap();
    assert!(stats2.used_uni_stream);
    let all_pkts = chan2.wire_packets.lock().unwrap().clone();
    assert_eq!(all_pkts.iter().filter(|p| p[0] == DGRAM_TIMING_PROBE).count(), 1);
    let final_frame = all_pkts
        .into_iter()
        .filter(|p| p[0] != DGRAM_TIMING_PROBE)
        .find_map(|p| reasm.push_wire_datagram(p))
        .unwrap();
    assert_eq!(final_frame.payload.as_ref(), expected.as_slice());
}

#[test]
fn test_v12_epoch_and_ltr_orthogonal_bitfields_and_2slot_ping_pong_pinned_protection() {
    let hdr = VideoShardHeader {
        flags: 0,
        epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(0x0B, 1, 0),
        track_id: 0,
        tw_seq: 1,
        send_ts_us: 1,
        frame_id: 1,
        shard_idx: 0,
        data_shards: 1,
        parity_shards: 0,
        reserved: 0,
    };
    assert_eq!((hdr.media_epoch_low4(), hdr.mark_slot(), hdr.ref_slot()), (0x0B, 1, 0));

    let mut tracker = LtrSlotTracker::with_max_slots(2);
    assert_eq!(tracker.record_server_ltr_emitted(10), 0);
    assert_eq!(tracker.record_server_ltr_emitted(10), 0);
    tracker.record_client_ltr_ack(0, 10);
    for lost_fid in [20u32, 30, 40, 50, 60] {
        assert_eq!(tracker.record_server_ltr_emitted(lost_fid), 1);
        assert_eq!(tracker.acked_slot(), Some((0, 10)));
    }
    tracker.record_client_ltr_ack(1, 60);
    assert_eq!(tracker.acked_slot(), Some((1, 60)));
    assert_eq!(tracker.record_server_ltr_emitted(70), 0);
}

#[test]
fn test_v12_desktop_idle_gate_tail_loss_pto_ltr_repair_no_livelock_roi_sps_and_cursor_lru() {
    let mut gate = DesktopIdleGate::new(50_000);
    gate.notify_frame_emitted(99, true);
    gate.notify_frame_emitted(100, true);

    let tick = |g: &mut DesktopIdleGate, now_us: u64, dirty: u32, decoded_fid: u32| {
        g.step(IdleGateTickInput {
            now_us,
            dirty_rect_count: dirty,
            srtt_us: 20_000,
            client_has_decoded: true,
            client_last_decoded_frame_id: decoded_fid,
            loss_repair_requested: false,
            acked_ltr_slot: Some(0),
            capture_health: crate::desktop_abr::DesktopCaptureHealth::Healthy,
        })
    };
    assert_eq!(tick(&mut gate, 100_000, 0, 99).phase, DesktopIdlePhase::GraceCountdown);
    let s2 = tick(&mut gate, 155_000, 0, 99);
    assert_eq!((s2.phase, s2.should_encode_frame), (DesktopIdlePhase::TailConfirmWait, false));

    let s3 = tick(&mut gate, 186_000, 0, 99);
    assert!(s3.should_encode_frame && s3.force_ltr_repair_pto);
    assert_eq!((s3.pto_ref_ltr_slot, s3.min_parity_shards >= 1), (Some(0), true));

    gate.notify_frame_emitted(101, false);
    assert_eq!((gate.anchor_still_frame_id(), gate.latest_emitted_frame_id()), (Some(100), Some(101)));

    let s4 = tick(&mut gate, 195_000, 0, 100);
    assert_eq!((s4.phase, s4.should_encode_frame), (DesktopIdlePhase::DeepSleepZeroFps, false));
    let s5 = tick(&mut gate, 500_000, 2, 100);
    assert!(s5.phase == DesktopIdlePhase::ActiveStream && s5.wakeup_from_deep_sleep);

    let mut qp_buf = vec![0i8; 16];
    let rect = RoiDirtyRect { x: 32, y: 32, width: 32, height: 32 };
    assert_eq!(RoiQpMapBuilder::write_qp_map(64, 64, 16, Some((8, 8)), 12, &[rect], &mut qp_buf).unwrap(), 16);
    assert_eq!((qp_buf[0], qp_buf[15], qp_buf[3]), (-6, -4, 2));

    let vui = SpsVuiLowLatencyParams::compute(2);
    assert_eq!((vui.num_reorder_frames, vui.max_dec_frame_buffering), (0, 3));

    let mut cur_lru = CursorLruByteTracker::new();
    for h in 1..=17u64 {
        let (hit, evicted) = cur_lru.record_cursor(h, 256, 256);
        assert!(!hit && (h < 17 || evicted == vec![1]));
    }
    assert!(cur_lru.used_bytes() <= CURSOR_LRU_RAW_CAP_BYTES);
}

#[tokio::test]
async fn test_v12_in_memory_tunnel_pair_dplpmtud_epoch_bump_path_migrated_and_android_catalog() {
    assert_eq!(std::mem::size_of::<PeerSlotTable>(), 0, "PeerSlotTable must be a zero-sized stateless bijection");
    let mut slots = PeerSlotTable::new();
    let (a1, a2) = (slots.synthetic_addr_for_peer(0xDEAD_0001, 1).unwrap(), slots.synthetic_addr_for_peer(0xBEEF_0001, 1).unwrap());
    assert!(a1.ip() != a2.ip() && slots.lookup_peer_by_addr(a1) == Some((0xDEAD_0001, 1)));
    assert!(is_synthetic_tunnel_ip(a1.ip()));
    assert!(is_synthetic_tunnel_ip("198.18.3.254".parse::<IpAddr>().unwrap()));
    assert!(is_synthetic_tunnel_ip("::ffff:198.18.3.254".parse::<IpAddr>().unwrap()));

    let (tun_srv, tun_cli) = InMemoryTunnelPair::new_pair(1001, 2002, TransportLinkClass::PunchedP2p);
    let (srv_id, cli_id) = (VibeIdentity::generate("v12-srv").unwrap(), VibeIdentity::generate("v12-cli").unwrap());
    let server = VibeQuicServer::bind_with_tunnel("127.0.0.1:0".parse().unwrap(), srv_id.clone(), v12_bootstrap(), Some(tun_srv)).unwrap();
    server.authorize_ed25519_pubkey(cli_id.ed25519_pubkey, PERM_ALL_DEFAULT);

    let client = VibeQuicClient::connect_pinned_over_tunnel(tun_cli.clone(), 1001, &cli_id, srv_id.ed25519_pubkey, KeepAliveTier::ActiveStream).await.unwrap();

    let parsed_cat = MediaCapabilityCatalog::from_client_json_flexible(ANDROID_CAMELCASE_CATALOG).unwrap();
    let (neg_v, neg_a) = negotiate_media_capabilities(
        &MediaCapabilityCatalog::default_desktop_host_catalog(),
        Some(&parsed_cat),
        2560,
        1440,
        12_000,
        CODEC_HEVC,
        true,
        true,
    );
    assert_eq!((neg_v.codec, neg_v.chroma_subsampling, neg_v.color_transfer, neg_v.active_slices_per_frame), (CODEC_AV1, CHROMA_444, TRANSFER_ST2084_PQ, 4));
    assert!(neg_v.sub_frame_delivery && neg_a.downlink_channel_layout == AUDIO_LAYOUT_SURROUND_7_1 && neg_a.client_hw_aec_active);

    let start = client.start_session(&StartSessionRequest {
        app_id: 1, width: 2560, height: 1440, fps_x100: 12_000, codec: CODEC_HEVC, enable_hdr10: true,
        target_max_bitrate_kbps: 50_000, min_floor_bitrate_kbps: 3_000, audio_channels: 8,
        request_virtual_display: true, virtual_display_as_secondary: false, adjust_physical_display: false,
        stretch_to_fit: false, mtu_payload_size: 1452, prefer_local_cursor_channel: true,
        client_media_catalog: Some(parsed_cat), request_mic_uplink: true, enable_wire_observability: true,
        observability_sample_interval: 1, track_id: 0, host_dpi_scale_percent: 100,
        allow_single_session_relay: false, relay_max_bitrate_kbps: 12_000,
    }).await.unwrap();
    assert!(start.accepted);

    tokio::time::sleep(Duration::from_millis(120)).await;
    assert!(server.active_max_datagram_size().unwrap() > 1200);

    tun_cli.set_simulated_path_mtu(Some(1250));
    let _ = client.bump_tunnel_epoch(1001).unwrap();
    client
        .send_transport_feedback(&TransportFeedbackPacket {
            feedback_seq: 1,
            received_packets_window: 10,
            lost_packets_window: 0,
            decoder_pending_frames: 0,
            track_id: 0,
            ltr_control_byte: TransportFeedbackPacket::pack_ltr_control_v12(false, true, true, 0),
            avg_decode_time_us: 1500,
            last_acked_ltr_frame_id: 1,
            last_decoded_frame_id: 1,
            samples: Vec::new(),
            extra_track_blocks: Vec::new(),
        })
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert!(server.active_max_datagram_size().unwrap() <= 1250);

    let prev_resets = client.path_reset_count.load(Ordering::Acquire);
    assert!(server.notify_path_profile(PathProfileChanged {
        generation: NonZeroU64::new(10).unwrap(),
        link_class: TransportLinkClass::MeteredRelay { ceiling_kbps: NonZeroU32::new(8_000) },
        rtt_hint: Some(Duration::from_millis(42)),
    }));
    assert!(!server.notify_path_profile(PathProfileChanged {
        generation: NonZeroU64::new(10).unwrap(),
        link_class: TransportLinkClass::DirectPhysical,
        rtt_hint: None,
    }));
    assert!(server.send_video_frame_packetized(0, 1, VIDEO_FLAG_KEYFRAME, true, None, 1, None, &[], &[&[1, 2]]).is_err());

    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(client.last_path_generation.load(Ordering::Acquire), 10);
    assert_eq!(client.path_reset_count.load(Ordering::Acquire), prev_resets + 1);
    {
        let notices = client.received_control_notices.lock().unwrap();
        assert!(notices.iter().any(|n| n.kind == NOTICE_PATH_MIGRATED));
        assert!(notices.iter().any(|n| n.kind == NOTICE_RELAY_CIRCUIT_TRIPPED));
    }

    let pol = client.set_relay_policy(true, 15_000).await.unwrap();
    assert_eq!(pol.effective_cap_kbps, 8_000);
    let payload_frame = vec![0x5A; 2400];
    server.send_video_frame_packetized(0, 2, VIDEO_FLAG_KEYFRAME, true, None, 1, None, &[], &[&payload_frame]).unwrap();
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(client.received_reassembled_frames.lock().unwrap().back().unwrap().payload.len(), 2400);

    client.close();
    server.shutdown();
}

#[test]
fn test_v12_ffi_client_connect_and_launch_with_android_camelcase_catalog() {
    let (mut out_srv_hex, mut out_cli_hex) = (std::ptr::null_mut(), std::ptr::null_mut());
    let (cn_s, cn_c) = (CString::new("ffi-srv").unwrap(), CString::new("ffi-cli").unwrap());
    let (bind_c, cat_c) = (CString::new("127.0.0.1:0").unwrap(), CString::new(ANDROID_CAMELCASE_CATALOG).unwrap());
    unsafe {
        let sh_id = vibe_identity_generate(cn_s.as_ptr(), &mut out_srv_hex);
        let ch_id = vibe_identity_generate(cn_c.as_ptr(), &mut out_cli_hex);
        let mut port = 0u16;
        let srv_h = vibe_server_start(bind_c.as_ptr(), sh_id, cn_s.as_ptr(), &mut port);
        assert!(srv_h != 0 && vibe_server_authorize_ed25519(srv_h, out_cli_hex, 0) == 0);
        let addr_c = CString::new(format!("127.0.0.1:{}", port)).unwrap();
        let mut init_kbps = 0u32;
        simulate_virtual_display(srv_h);
        let cli_h = vibe_client_connect_and_launch_with_catalog(
            addr_c.as_ptr(), ch_id, out_srv_hex, 1, 1920, 1080, 6_000, 30_000, cat_c.as_ptr(), &mut init_kbps,
        );
        assert!(cli_h != 0 && init_kbps > 0);
        vibe_client_close(cli_h);
        // The standalone Android decoder is configured for AVC/SDR before launch.
        // Even if the display exceeds the inventory, fallback must stay AVC/SDR.
        let avc = CString::new(r#"{"videoProfiles":[{"codec":1,"bitDepth":8,"maxWidth":1280,"maxHeight":720}]}"#).unwrap();
        let cli_h = vibe_client_connect_and_launch_with_catalog(
            addr_c.as_ptr(), ch_id, out_srv_hex, 1, 1920, 1080, 6_000, 30_000, avc.as_ptr(), &mut init_kbps,
        );
        assert!(cli_h != 0);
        let launch = crate::get_server(srv_h).unwrap().pop_reconfigure_event().unwrap();
        let session = crate::ffi::vibe_server_active_media_session_id(srv_h);
        assert_eq!(crate::ffi::vibe_server_display_mode(srv_h, session), 0);
        assert_eq!((launch.codec, launch.bit_depth, launch.enable_hdr10), (crate::media_caps::CODEC_H264, 8, 0));
        vibe_client_close(cli_h);

        // Older Android clients request HDR/HEVC even when their sink uses AVC.
        // The standalone PC daemon must describe what it actually encodes.
        assert_eq!(crate::ffi::vibe_server_set_avc_sdr_only(srv_h), 0);
        let unsupported = vibe_client_connect_and_launch_with_catalog(
            addr_c.as_ptr(), ch_id, out_srv_hex, 1, 1280, 720, 6_000, 10_000, cat_c.as_ptr(), &mut init_kbps,
        );
        assert_eq!(unsupported, 0);
        assert_eq!(crate::ffi::vibe_server_active_media_session_id(srv_h), 0);
        let mixed = CString::new(r#"{"requestVirtualDisplay":true,"virtualDisplayAsSecondary":true,"videoProfiles":[{"codec":2,"bitDepth":10},{"codec":1,"bitDepth":8}]}"#).unwrap();
        let cli_h = vibe_client_connect_and_launch_with_catalog(
            addr_c.as_ptr(), ch_id, out_srv_hex, 1, 1280, 720, 6_000, 10_000, mixed.as_ptr(), &mut init_kbps,
        );
        assert_ne!(cli_h, 0);
        assert_ne!(crate::ffi::vibe_server_active_media_session_id(srv_h), 0);
        let session = crate::ffi::vibe_server_active_media_session_id(srv_h);
        assert_eq!(crate::ffi::vibe_server_display_mode(srv_h, session), 1);
        let launch = crate::get_server(srv_h).unwrap().pop_reconfigure_event().unwrap();
        assert_eq!((launch.codec, launch.bit_depth, launch.chroma_subsampling, launch.enable_hdr10),
                   (crate::media_caps::CODEC_H264, 8, CHROMA_420, 0));
        vibe_client_close(cli_h);
        let exclusive = CString::new(r#"{"requestVirtualDisplay":true,"videoProfiles":[{"codec":1}]}"#).unwrap();
        let cli_h = vibe_client_connect_and_launch_with_catalog(
            addr_c.as_ptr(), ch_id, out_srv_hex, 1, 1280, 720, 6000, 10000, exclusive.as_ptr(), &mut init_kbps,
        );
        assert_ne!(cli_h, 0);
        let new_session = crate::ffi::vibe_server_active_media_session_id(srv_h);
        assert_eq!(crate::ffi::vibe_server_display_mode(srv_h, new_session), 2);
        assert_eq!(crate::ffi::vibe_server_display_mode(srv_h, session), 0);
        vibe_client_close(cli_h);
        assert_eq!(crate::ffi::vibe_server_set_desktop_mode(srv_h, 3840, 2160, 12000), 0);
        let physical = CString::new(r#"{"adjustPhysicalDisplay":true,"stretchToFit":true,"videoProfiles":[{"codec":1}]}"#).unwrap();
        let client = vibe_client_connect_and_launch_with_catalog(
            addr_c.as_ptr(), ch_id, out_srv_hex, 1, 1920, 1080, 6000, 10000, physical.as_ptr(), &mut init_kbps,
        );
        assert_ne!(client, 0);
        let id = crate::ffi::vibe_server_active_media_session_id(srv_h);
        assert_eq!(crate::ffi::vibe_server_display_mode(srv_h, id), 0x103);
        vibe_client_close(client);
        for (size, rate, expected) in [
            (true, false, (3840, 2160, 6000)),
            (false, true, (1280, 720, 12000)),
            (true, true, (3840, 2160, 12000)),
        ] {
            let follow = CString::new(serde_json::json!({
                "followHostResolution": size, "followHostFrameRate": rate,
                "requestVirtualDisplay": true, "videoProfiles": [{"codec": 1}]
            }).to_string()).unwrap();
            let client = vibe_client_connect_and_launch_with_catalog(
                addr_c.as_ptr(), ch_id, out_srv_hex, 1, 1280, 720, 6000, 10000, follow.as_ptr(), &mut init_kbps,
            );
            assert_ne!(client, 0);
            assert_eq!(crate::get_client(client).unwrap().host_display_mode, [3840, 2160, 12000]);
            let event = crate::get_server(srv_h).unwrap().pop_reconfigure_event().unwrap();
            assert_eq!((event.width, event.height, event.fps_x100), expected);
            let id = crate::ffi::vibe_server_active_media_session_id(srv_h);
            assert_eq!(crate::ffi::vibe_server_display_mode(srv_h, id), 2);
            vibe_client_close(client);
        }
        vibe_server_stop(srv_h);
        vibe_identity_destroy(sh_id);
        vibe_identity_destroy(ch_id);
        crate::vibe_free_string(out_srv_hex);
        crate::vibe_free_string(out_cli_hex);
    }
}

#[test]
fn test_ffi_privacy_screen_lock_unlock_and_abrupt_drop_grace() {
    let (mut out_srv_hex, mut out_cli_hex) = (std::ptr::null_mut(), std::ptr::null_mut());
    let (cn_s, cn_c) = (CString::new("HostPS").unwrap(), CString::new("CliPS").unwrap());
    let bind_c = CString::new("127.0.0.1:0").unwrap();
    unsafe {
        let sh_id = vibe_identity_generate(cn_s.as_ptr(), &mut out_srv_hex);
        let ch_id = vibe_identity_generate(cn_c.as_ptr(), &mut out_cli_hex);
        let mut port = 0u16;
        let srv_h = vibe_server_start(bind_c.as_ptr(), sh_id, cn_s.as_ptr(), &mut port);
        assert!(srv_h != 0 && vibe_server_authorize_ed25519(srv_h, out_cli_hex, 0) == 0);
        let addr_c = CString::new(format!("127.0.0.1:{}", port)).unwrap();
        let mut init_kbps = 0u32;

        simulate_virtual_display(srv_h);
        assert_eq!(crate::ffi::vibe_server_restore_update_privacy(0), 0);
        assert_eq!(crate::ffi::vibe_server_restore_update_privacy(srv_h), 1);
        assert_eq!(crate::ffi::vibe_server_is_privacy_screen_locked(srv_h), 1);
        assert_eq!(crate::ffi::vibe_server_clear_privacy_screen_lock(srv_h), 0);
        // 1. Connect in secondary/extend mode (display_mode = 1) with curtain initially false.
        let cat = CString::new(r#"{"virtualDisplayAsSecondary":true,"videoProfiles":[{"codec":1}]}"#).unwrap();
        let cli_h = vibe_client_connect_and_launch_with_catalog(
            addr_c.as_ptr(), ch_id, out_srv_hex, 1, 1920, 1080, 6000, 15000, cat.as_ptr(), &mut init_kbps,
        );
        assert_ne!(cli_h, 0);
        let srv = crate::get_server(srv_h).unwrap();
        let sid = crate::ffi::vibe_server_active_media_session_id(srv_h);
        assert_eq!(crate::ffi::vibe_server_display_mode(srv_h, sid), 1);
        let mut curtain_ev = 255u8;
        assert_eq!(crate::ffi::vibe_server_pop_privacy_curtain_event(srv_h, &mut curtain_ev), 0);
        assert_eq!(crate::ffi::vibe_server_is_privacy_screen_locked(srv_h), 0);

        // A late installer notification must not override a live session.
        assert_eq!(crate::ffi::vibe_server_restore_update_privacy(srv_h), 0);
        assert_eq!(crate::ffi::vibe_server_is_privacy_screen_locked(srv_h), 0);
        // 2. Enable Privacy Screen live: forces exclusive virtual display + DISPLAY_MODE_PRIVACY_SCREEN_BIT (0x202)
        //    and locks privacy curtain ON (rejecting NOTICE_SET_PRIVACY_CURTAIN(false)).
        assert_eq!(crate::ffi::vibe_client_set_privacy_screen(cli_h, true, false), 0);
        assert_eq!(crate::ffi::vibe_server_is_privacy_screen_locked(srv_h), 1);
        assert_eq!(crate::ffi::vibe_server_pop_privacy_curtain_event(srv_h, &mut curtain_ev), 1);
        assert_eq!(curtain_ev, 1);
        assert_eq!(crate::ffi::vibe_server_display_mode(srv_h, sid), 0x202);
        assert_eq!(crate::ffi::vibe_client_set_privacy_curtain(cli_h, false), 0);
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(crate::ffi::vibe_server_pop_privacy_curtain_event(srv_h, &mut curtain_ev), 0);

        // 3. Abrupt drop does NOT emit NOTICE_CLIENT_TEARDOWN (graceful == false) AND keeps Privacy Screen locked.
        crate::ffi::vibe_client_drop_abrupt(cli_h);
        std::thread::sleep(Duration::from_millis(50));
        assert!(!srv.state.last_disconnect_was_graceful.load(Ordering::Acquire));
        assert_eq!(crate::ffi::vibe_server_is_privacy_screen_locked(srv_h), 1);

        // 4. Reconnect and manually turn off Privacy Screen (restore_curtain = false):
        //    restores original display mode (1) and curtain (0).
        let cli_h2 = vibe_client_connect_and_launch_with_catalog(
            addr_c.as_ptr(), ch_id, out_srv_hex, 1, 1920, 1080, 6000, 15000, cat.as_ptr(), &mut init_kbps,
        );
        assert_ne!(cli_h2, 0);
        assert_ne!(crate::ffi::vibe_client_host_display_mode(cli_h2) & (1u64 << 48), 0);
        let sid2 = crate::ffi::vibe_server_active_media_session_id(srv_h);
        assert_eq!(crate::ffi::vibe_server_display_mode(srv_h, sid2), 0x202);
        while crate::ffi::vibe_server_pop_privacy_curtain_event(srv_h, &mut curtain_ev) == 1 {}
        assert_eq!(crate::ffi::vibe_client_set_privacy_screen(cli_h2, false, false), 0);
        assert_eq!(crate::ffi::vibe_client_host_display_mode(cli_h2) & (1u64 << 48), 0);
        assert_eq!(crate::ffi::vibe_server_is_privacy_screen_locked(srv_h), 0);
        assert_eq!(crate::ffi::vibe_server_pop_privacy_curtain_event(srv_h, &mut curtain_ev), 1);
        assert_eq!(curtain_ev, 0);
        assert_eq!(crate::ffi::vibe_server_display_mode(srv_h, sid2), 1);

        vibe_client_close(cli_h2);
        std::thread::sleep(Duration::from_millis(40));
        assert!(srv.state.last_disconnect_was_graceful.load(Ordering::Acquire));

        vibe_server_stop(srv_h);
        vibe_identity_destroy(sh_id);
        vibe_identity_destroy(ch_id);
        crate::vibe_free_string(out_srv_hex);
        crate::vibe_free_string(out_cli_hex);
    }
}

// Windows display and curtain fixtures also run on the Linux CI worker.
pub(crate) fn simulate_virtual_display(server: u64) {
    assert_eq!(crate::ffi::vibe_server_set_virtual_display_capable(server, 1), 0);
}

#[test]
fn limited_display_refuses_privacy_before_capture_and_keeps_stretch_for_normal_video() {
    let mut server_pin = std::ptr::null_mut();
    let mut client_pin = std::ptr::null_mut();
    unsafe {
        let host = vibe_identity_generate(c"limited".as_ptr(), &mut server_pin);
        let viewer = vibe_identity_generate(c"viewer".as_ptr(), &mut client_pin);
        let mut port = 0;
        let server = vibe_server_start(c"127.0.0.1:0".as_ptr(), host, c"limited".as_ptr(), &mut port);
        assert_ne!(server, 0);
        assert_eq!(crate::ffi::vibe_server_set_virtual_display_capable(server, 0), 0);
        assert_eq!(vibe_server_authorize_ed25519(server, client_pin, PERM_ALL_DEFAULT), 0);
        let ep = CString::new(format!("127.0.0.1:{port}")).unwrap();
        let open = |catalog: &std::ffi::CStr| vibe_client_connect_and_launch_with_catalog(
            ep.as_ptr(), viewer, server_pin, 1, 1920, 1080, 6000, 15000, catalog.as_ptr(), std::ptr::null_mut(),
        );
        for catalog in [
            cr#"{"privacyScreen":true,"videoProfiles":[{"codec":1}]}"#,
            cr#"{"privacyCurtain":true,"videoProfiles":[{"codec":1}]}"#,
        ] {
            assert_eq!(open(catalog) as i64, i64::from(crate::protocol::VSP_ERR_PRIVACY_UNAVAILABLE));
            assert_eq!(crate::vibe_server_active_media_session_id(server), 0);
        }
        let mic = cr#"{"requestMicUplink":true,"supportsDuplexMicVm":true,"hasHardwareAec":false,"videoProfiles":[{"codec":1}]}"#;
        let stream = open(mic);
        assert_eq!(crate::vibe_client_mic_uplink_active(stream), 1);
        assert_ne!(crate::ffi::vibe_server_set_virtual_display_capable(server, 1), 0);
        vibe_client_close(stream);
        assert_eq!(crate::vibe_client_mic_uplink_active(stream), 0);
        assert_eq!(vibe_server_authorize_ed25519(server, client_pin, PERM_ALL_DEFAULT & !crate::protocol::PERM_MIC_UPLINK), 0);
        let stream = open(mic);
        assert!((stream as i64) > 0);
        assert_eq!(crate::vibe_client_mic_uplink_active(stream), 0);
        vibe_client_close(stream);
        assert_eq!(vibe_server_authorize_ed25519(server, client_pin, PERM_ALL_DEFAULT), 0);
        let stream = open(cr#"{"virtualDisplayAsSecondary":true,"stretchToFit":true,"requestMicUplink":false,"videoProfiles":[{"codec":1}]}"#);
        assert_eq!(crate::vibe_client_mic_uplink_active(stream), 0);
        let id = crate::vibe_server_active_media_session_id(server);
        assert!(id > 0 && (stream as i64) > 0);
        assert_eq!(crate::ffi::vibe_server_display_mode(server, id), 0x100);
        assert_ne!(crate::ffi::vibe_client_host_display_mode(stream) & (1 << 49), 0);
        assert_ne!(crate::ffi::vibe_client_set_privacy_curtain(stream, true), 0);
        assert_ne!(crate::ffi::vibe_client_set_privacy_screen(stream, true, false), 0);
        assert_eq!(crate::ffi::vibe_server_is_privacy_screen_locked(server), 0);
        vibe_client_close(stream);
        vibe_server_stop(server);
        vibe_identity_destroy(host);
        vibe_identity_destroy(viewer);
        crate::vibe_free_string(server_pin);
        crate::vibe_free_string(client_pin);
    }
}

#[test]
fn read_only_app_sync_reflects_edits_without_superseding_the_stream() {
    let name = CString::new("catalog").unwrap();
    let mut server_pin = std::ptr::null_mut();
    let mut client_pin = std::ptr::null_mut();
    unsafe {
        let host = vibe_identity_generate(name.as_ptr(), &mut server_pin);
        let viewer = vibe_identity_generate(name.as_ptr(), &mut client_pin);
        let mut port = 0;
        let server = vibe_server_start(c"127.0.0.1:0".as_ptr(), host, name.as_ptr(), &mut port);
        assert_ne!(server, 0);
        assert_eq!(vibe_server_authorize_ed25519(server, client_pin, PERM_ALL_DEFAULT), 0);
        let ep = CString::new(format!("127.0.0.1:{port}")).unwrap();
        let stream = vibe_client_connect_and_launch_with_catalog(
            ep.as_ptr(), viewer, server_pin, 1, 1920, 1080, 6000, 15000, std::ptr::null(), std::ptr::null_mut(),
        );
        assert_ne!(stream, 0);
        let session = crate::vibe_server_active_media_session_id(server);
        assert_ne!(session, 0);
        assert_eq!(crate::vibe_server_active_route_cost(server), 0);
        assert_eq!(crate::vibe_client_active_route_cost(stream), 0);
        assert_eq!(crate::vibe_client_active_route_cost(0), -1);
        assert!(crate::client_active_route(stream).unwrap().starts_with("0|"));
        let pin = std::ffi::CStr::from_ptr(server_pin).to_str().unwrap();
        let query = || -> serde_json::Value {
            let s = crate::query_paired_apps_json(ep.to_str().unwrap(), viewer, pin).unwrap();
            serde_json::from_str(&s).unwrap()
        };
        let apps = CString::new(r#"[{"app_id":42,"id":"test","name":"研究 & Studio <1>","force_hdr10":true}]"#).unwrap();
        assert_eq!(crate::vibe_server_set_bootstrap_apps_json(server, name.as_ptr(), apps.as_ptr(), 42), 0);
        let received = query();
        assert_eq!(received["apps"][0]["id"], 42);
        assert_eq!(received["apps"][0]["title"], "研究 & Studio <1>");
        assert_eq!(received["apps"][0]["hdr"], true);
        assert_eq!(received["running"], 42);
        assert_eq!(crate::vibe_server_set_bootstrap_apps_json(server, name.as_ptr(), c"[]".as_ptr(), 0), 0);
        assert!(query()["apps"].as_array().unwrap().is_empty());
        assert_eq!(crate::vibe_server_active_media_session_id(server), session);
        vibe_client_close(stream);
        vibe_server_stop(server);
        vibe_identity_destroy(host);
        vibe_identity_destroy(viewer);
        crate::vibe_free_string(server_pin);
        crate::vibe_free_string(client_pin);
    }
}

#[test]
fn two_controllers_observe_the_same_lock_and_host_kick_is_terminal() {
    let mut host_key = std::ptr::null_mut();
    let mut a_key = std::ptr::null_mut();
    let mut b_key = std::ptr::null_mut();
    let name = CString::new("privacy-handoff").unwrap();
    let address = CString::new("127.0.0.1:0").unwrap();
    let plain = CString::new(r#"{"videoProfiles":[{"codec":1}],"adjustPhysicalDisplay":true}"#).unwrap();
    let wait_terminal = |handle| {
        let until = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            let result = crate::ffi::vibe_client_wait_video(handle, 25);
            if result < 0 { return result; }
            assert!(std::time::Instant::now() < until, "expected terminal notice");
        }
    };
    unsafe {
        let host = vibe_identity_generate(name.as_ptr(), &mut host_key);
        let a = vibe_identity_generate(name.as_ptr(), &mut a_key);
        let b = vibe_identity_generate(name.as_ptr(), &mut b_key);
        let mut port = 0;
        let server = vibe_server_start(address.as_ptr(), host, name.as_ptr(), &mut port);
        assert_ne!(server, 0);
        simulate_virtual_display(server);
        assert_ne!(std::ffi::CStr::from_ptr(a_key), std::ffi::CStr::from_ptr(b_key));
        for key in [a_key, b_key] {
            assert_eq!(vibe_server_authorize_ed25519(server, key, 0), 0);
        }
        let addr = CString::new(format!("127.0.0.1:{port}")).unwrap();
        let open = |id| {
            let mut kbps = 0;
            let h = vibe_client_connect_and_launch_with_catalog(
                addr.as_ptr(), id, host_key, 1, 1920, 1080, 6000, 15000, plain.as_ptr(), &mut kbps,
            );
            assert!(h > 0);
            h
        };
        let first = open(a);
        assert_eq!(crate::ffi::vibe_client_request_video_repair(first), 0);
        assert_eq!(crate::ffi::vibe_client_request_video_repair(0), -1);
        assert_eq!(crate::ffi::vibe_client_set_privacy_screen(first, true, false), 0);
        let second = open(b);
        assert_ne!(crate::ffi::vibe_client_host_display_mode(second) & (1 << 48), 0);
        assert_eq!(wait_terminal(first), crate::protocol::VSP_ERR_HOST_DISCONNECTED);
        assert_eq!(crate::ffi::vibe_client_set_privacy_screen(second, false, false), 0);
        let session = crate::ffi::vibe_server_active_media_session_id(server);
        assert_eq!(crate::ffi::vibe_server_display_mode(server, session), 3);
        assert_eq!(crate::ffi::vibe_server_kick_active_client(server), 1);
        assert_eq!(wait_terminal(second), crate::protocol::VSP_ERR_HOST_DISCONNECTED);
        assert_eq!(crate::ffi::vibe_server_active_media_session_id(server), 0);
        let updating = open(a);
        assert_eq!(crate::ffi::vibe_server_notify_host_updating(server), 1);
        assert_eq!(wait_terminal(updating), crate::protocol::VSP_ERR_HOST_UPDATING);
        assert_eq!(crate::ffi::vibe_server_active_media_session_id(server), 0);
        for h in [first, second, updating] { crate::ffi::vibe_client_drop_abrupt(h); }
        vibe_server_stop(server);
        for h in [a,b,host] { vibe_identity_destroy(h); }
        for k in [a_key,b_key,host_key] { crate::vibe_free_string(k); }
    }
}

#[test]
fn test_transport_unreachable_never_misclassified_as_security_pin_rejection_403() {
    assert!(!crate::ffi_abr::is_connect_error_security_rejection(
        "QUIC transport connect failed: timed out"
    ));
    assert!(!crate::ffi_abr::is_connect_error_security_rejection(
        "QUIC transport connect failed: [240e:403:1::9]:47999 connection reset"
    ));
    assert!(!crate::ffi_abr::is_connect_error_security_rejection(
        "controller connection timed out"
    ));
    assert!(crate::ffi_abr::is_connect_error_security_rejection(
        "QUIC mTLS certificate verification rejected (-403): handshake failure"
    ));
    assert!(crate::ffi_abr::is_connect_error_security_rejection(
        "server Ed25519 public key mismatch against pinned host key"
    ));
}

#[test]
fn test_ffi_audio_output_mode_and_privacy_screen_interlock() {
    let (mut out_srv_hex, mut out_cli_hex) = (std::ptr::null_mut(), std::ptr::null_mut());
    let (cn_s, cn_c) = (CString::new("HostAud").unwrap(), CString::new("CliAud").unwrap());
    let bind_c = CString::new("127.0.0.1:0").unwrap();
    unsafe {
        let sh_id = vibe_identity_generate(cn_s.as_ptr(), &mut out_srv_hex);
        let ch_id = vibe_identity_generate(cn_c.as_ptr(), &mut out_cli_hex);
        let mut port = 0u16;
        let srv_h = vibe_server_start(bind_c.as_ptr(), sh_id, cn_s.as_ptr(), &mut port);
        assert!(srv_h != 0 && vibe_server_authorize_ed25519(srv_h, out_cli_hex, 0) == 0);
        let addr_c = CString::new(format!("127.0.0.1:{}", port)).unwrap();
        let mut init_kbps = 0u32;

        simulate_virtual_display(srv_h);
        // 1. Default launch without audioOutputMode defaults to 0 (Controller Only) and delivers Opus frames.
        let cat_default = CString::new(r#"{"videoProfiles":[{"codec":1}]}"#).unwrap();
        let cli_h = vibe_client_connect_and_launch_with_catalog(
            addr_c.as_ptr(), ch_id, out_srv_hex, 1, 1920, 1080, 6000, 15000, cat_default.as_ptr(), &mut init_kbps,
        );
        assert_ne!(cli_h, 0);
        let sid = crate::ffi::vibe_server_active_media_session_id(srv_h);
        assert_eq!(crate::ffi::vibe_server_audio_output_mode(srv_h, sid), 0);

        let opus_pkt = [0xF8u8, 0xFF, 0xFE, 0x11, 0x22, 0x33];
        let mut rx_buf = [0u8; 64];
        let mut rx_ch = 0u16;
        let mut rx_seq = 0u32;
        assert!(
            crate::ffi::vibe_server_send_audio_spatial(
                srv_h, 0x0003, 1200, 20_000, 0, 0, 0, opus_pkt.as_ptr(), opus_pkt.len()
            ) > 0
        );
        assert_eq!(crate::ffi_touch_video::vibe_client_wait_audio(cli_h, 300), 1);
        let n0 = crate::ffi::vibe_client_pop_audio_frame(
            cli_h, &mut rx_ch, &mut rx_seq, rx_buf.as_mut_ptr(), rx_buf.len()
        );
        assert_eq!(n0, opus_pkt.len() as isize);
        assert_eq!(rx_ch, 0x0003);
        assert_eq!(&rx_buf[..opus_pkt.len()], &opus_pkt);

        // 2. Live switch to Both (2) delivers audio; Host Only (1) suppresses downlink audio on server.
        assert_eq!(crate::ffi::vibe_client_set_audio_output_mode(cli_h, 2), 0);
        assert_eq!(crate::ffi::vibe_server_audio_output_mode(srv_h, sid), 2);
        assert!(
            crate::ffi::vibe_server_send_audio_spatial(
                srv_h, 0x0003, 1200, 20_000, 0, 0, 0, opus_pkt.as_ptr(), opus_pkt.len()
            ) > 0
        );
        assert_eq!(crate::ffi_touch_video::vibe_client_wait_audio(cli_h, 300), 1);
        assert_eq!(
            crate::ffi::vibe_client_pop_audio_frame(
                cli_h, &mut rx_ch, &mut rx_seq, rx_buf.as_mut_ptr(), rx_buf.len()
            ),
            opus_pkt.len() as isize
        );

        assert_eq!(crate::ffi::vibe_client_set_audio_output_mode(cli_h, 1), 0);
        assert_eq!(crate::ffi::vibe_server_audio_output_mode(srv_h, sid), 1);
        assert_eq!(
            crate::ffi::vibe_server_send_audio_spatial(
                srv_h, 0x0003, 1200, 20_000, 0, 0, 0, opus_pkt.as_ptr(), opus_pkt.len()
            ),
            0
        );
        assert_eq!(crate::ffi_touch_video::vibe_client_wait_audio(cli_h, 35), 0);
        assert_eq!(
            crate::ffi::vibe_client_pop_audio_frame(
                cli_h, &mut rx_ch, &mut rx_seq, rx_buf.as_mut_ptr(), rx_buf.len()
            ),
            0
        );

        // 3. Turning ON Privacy Screen forces effective audio mode to Controller Only (0),
        //    resumes downlink audio delivery, and blocks switching to Host (1) or Both (2) while locked.
        assert_eq!(crate::ffi::vibe_client_set_privacy_screen(cli_h, true, false), 0);
        assert_eq!(crate::ffi::vibe_server_audio_output_mode(srv_h, sid), 0);
        assert_eq!(crate::ffi::vibe_server_retained_audio_output_mode(srv_h), 0);
        assert_eq!(crate::ffi::vibe_client_set_audio_output_mode(cli_h, 1), -1);
        assert_eq!(crate::ffi::vibe_client_set_audio_output_mode(cli_h, 2), -1);
        assert_eq!(crate::ffi::vibe_server_audio_output_mode(srv_h, sid), 0);
        assert!(
            crate::ffi::vibe_server_send_audio_spatial(
                srv_h, 0x0003, 1200, 20_000, 0, 0, 0, opus_pkt.as_ptr(), opus_pkt.len()
            ) > 0
        );
        assert_eq!(crate::ffi_touch_video::vibe_client_wait_audio(cli_h, 300), 1);
        assert_eq!(
            crate::ffi::vibe_client_pop_audio_frame(
                cli_h, &mut rx_ch, &mut rx_seq, rx_buf.as_mut_ptr(), rx_buf.len()
            ),
            opus_pkt.len() as isize
        );

        // 4. Turning OFF Privacy Screen restores the user's prior base audio mode (1 = Host Only).
        assert_eq!(crate::ffi::vibe_client_set_privacy_screen(cli_h, false, false), 0);
        assert_eq!(crate::ffi::vibe_server_audio_output_mode(srv_h, sid), 1);
        assert_eq!(crate::ffi::vibe_server_retained_audio_output_mode(srv_h), 1);

        vibe_client_close(cli_h);
        vibe_server_stop(srv_h);
        vibe_identity_destroy(sh_id);
        vibe_identity_destroy(ch_id);
        crate::vibe_free_string(out_srv_hex);
        crate::vibe_free_string(out_cli_hex);
    }
}

#[test]
fn test_v12_dynamic_host_media_capabilities_ffi_and_negotiation() {
    use crate::media_caps::{CODEC_H264, PRIMARIES_BT709, TRANSFER_BT709_SDR};
    unsafe {
        let cn_s = CString::new("v12-dyn-caps-srv").unwrap();
        let cn_c = CString::new("v12-dyn-caps-cli").unwrap();
        let bind_c = CString::new("127.0.0.1:0").unwrap();
        let mut out_srv_hex: *mut std::ffi::c_char = std::ptr::null_mut();
        let mut out_cli_hex: *mut std::ffi::c_char = std::ptr::null_mut();
        let sh_id = vibe_identity_generate(cn_s.as_ptr(), &mut out_srv_hex);
        let ch_id = vibe_identity_generate(cn_c.as_ptr(), &mut out_cli_hex);
        let mut port = 0u16;
        let srv_h = crate::vibe_server_start_desktop(bind_c.as_ptr(), sh_id, cn_s.as_ptr(), &mut port);
        assert!(srv_h != 0 && vibe_server_authorize_ed25519(srv_h, out_cli_hex, 0) == 0);

        // Parameter validation checks.
        assert_eq!(crate::ffi::vibe_server_set_host_media_capabilities(0, 0x01, 0, 0, 0, 8), -1);
        assert_eq!(crate::ffi::vibe_server_set_host_media_capabilities(srv_h, 0, 0, 0, 0, 8), -1);
        assert_eq!(crate::ffi::vibe_server_set_host_media_capabilities(srv_h, 0x01, 0, 2, 0, 8), -1);
        assert_eq!(crate::ffi::vibe_server_set_host_media_capabilities(srv_h, 0x01, 0, 0, 2, 8), -1);
        assert_eq!(crate::ffi::vibe_server_set_host_media_capabilities(srv_h, 0x01, 0, 0, 0, 12), -1);

        // 1. Linux-like software H.264 SDR-only host: clears AV1/HEVC, HDR10, dynamic_hdr, slice_caps, hw_accelerated, and apps[*].hdr_supported.
        assert_eq!(crate::ffi::vibe_server_set_host_media_capabilities(srv_h, 0x01, 0x00, 0, 0, 8), 0);
        {
            let srv = crate::get_server(srv_h).unwrap();
            let boot = srv.state.bootstrap.read().unwrap();
            assert_eq!(boot.capabilities.video_codecs_mask, 0x01);
            assert!(!boot.capabilities.hdr10_capable);
            assert!(boot.apps.iter().all(|a| !a.hdr_supported));
            let cat = boot.capabilities.media_catalog.as_ref().unwrap();
            assert_eq!(cat.video_profiles.len(), 1);
            let p = &cat.video_profiles[0];
            assert_eq!((p.codec, p.bit_depth, p.chroma_subsampling), (CODEC_H264, 8, CHROMA_420));
            assert_eq!(p.color_transfers, vec![TRANSFER_BT709_SDR]);
            assert_eq!(p.color_primaries, vec![PRIMARIES_BT709]);
            assert!(!p.hw_accelerated);
            assert!(cat.dynamic_hdr.is_none());
            assert!(cat.slice_caps.is_empty());
        }

        // 2. vibe_server_set_bootstrap_apps_json must clamp force_hdr10 to false on SDR-only hosts.
        let host_name = CString::new("Linux-Host").unwrap();
        let hdr_apps = CString::new(r#"[{"app_id":1,"id":"desktop","name":"Desktop","force_hdr10":true}]"#).unwrap();
        assert_eq!(crate::ffi::vibe_server_set_bootstrap_apps_json(srv_h, host_name.as_ptr(), hdr_apps.as_ptr(), 0), 0);
        {
            let srv = crate::get_server(srv_h).unwrap();
            let boot = srv.state.bootstrap.read().unwrap();
            assert_eq!(boot.apps.len(), 1);
            assert!(!boot.apps[0].hdr_supported);
        }

        // 3. macOS-like VideoToolbox H.264 + HEVC 8-bit SDR host (0x03, hw=0x03, hdr10=0).
        assert_eq!(crate::ffi::vibe_server_set_host_media_capabilities(srv_h, 0x03, 0x03, 0, 0, 8), 0);
        {
            let srv = crate::get_server(srv_h).unwrap();
            let boot = srv.state.bootstrap.read().unwrap();
            assert_eq!(boot.capabilities.video_codecs_mask, 0x03);
            assert!(!boot.capabilities.hdr10_capable);
            assert!(boot.apps.iter().all(|a| !a.hdr_supported));
            let cat = boot.capabilities.media_catalog.as_ref().unwrap();
            assert_eq!(cat.video_profiles.len(), 2);
            assert!(cat.video_profiles.iter().all(|p| {
                (p.codec == CODEC_H264 || p.codec == CODEC_HEVC)
                    && p.bit_depth == 8
                    && p.chroma_subsampling == CHROMA_420
                    && p.color_transfers == vec![TRANSFER_BT709_SDR]
                    && p.hw_accelerated
            }));
            assert!(cat.dynamic_hdr.is_none());
            assert!(cat.slice_caps.is_empty());
        }

        let addr_c = CString::new(format!("127.0.0.1:{}", port)).unwrap();
        let mut init_kbps = 0u32;

        // 4. AV1-only client catalog must be rejected by the H.264+HEVC 8-bit SDR host.
        let av1_only = CString::new(r#"{"videoProfiles":[{"codec":"AV1","bitDepth":10,"chroma":"4:2:0","colorTransfer":"ST2084_PQ"}]}"#).unwrap();
        let rejected = vibe_client_connect_and_launch_with_catalog(
            addr_c.as_ptr(), ch_id, out_srv_hex, 1, 1920, 1080, 6_000, 20_000, av1_only.as_ptr(), &mut init_kbps,
        );
        assert_eq!(rejected, 0, "AV1-only client must be rejected on H.264+HEVC host");
        assert_eq!(crate::ffi::vibe_server_active_media_session_id(srv_h), 0);

        // 5. Client requesting HDR HEVC + 8-bit SDR HEVC negotiates 8-bit SDR with enable_hdr10 == 0.
        let hdr_hevc_client = CString::new(r#"{
            "videoProfiles": [
                {"codec":"HEVC","bitDepth":10,"chroma":"4:2:0","colorTransfer":"ST2084_PQ","hardwareAccelerated":true},
                {"codec":"HEVC","bitDepth":8,"chroma":"4:2:0","colorTransfer":"BT709_SDR","hardwareAccelerated":true}
            ]
        }"#).unwrap();
        let cli_h = vibe_client_connect_and_launch_with_catalog(
            addr_c.as_ptr(), ch_id, out_srv_hex, 1, 1920, 1080, 6_000, 20_000, hdr_hevc_client.as_ptr(), &mut init_kbps,
        );
        assert_ne!(cli_h, 0);
        let launch = crate::get_server(srv_h).unwrap().pop_reconfigure_event().unwrap();
        assert_eq!((launch.codec, launch.bit_depth, launch.chroma_subsampling, launch.enable_hdr10),
                   (CODEC_HEVC, 8, CHROMA_420, 0));

        // 6. Mutations must be rejected while a client connection is active.
        assert_eq!(crate::ffi::vibe_server_set_host_media_capabilities(srv_h, 0x07, 0x07, 1, 0, 10), -1);
        assert_eq!(crate::ffi::vibe_server_set_avc_sdr_only(srv_h), -1);

        vibe_client_close(cli_h);
        for _ in 0..40 {
            if crate::ffi::vibe_server_set_host_media_capabilities(srv_h, 0x07, 0x07, 1, 0, 10) == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        {
            let srv = crate::get_server(srv_h).unwrap();
            let boot = srv.state.bootstrap.read().unwrap();
            assert_eq!(boot.capabilities.video_codecs_mask, 0x07);
            assert!(boot.capabilities.hdr10_capable);
            let dhdr = boot.capabilities.media_catalog.as_ref().unwrap().dynamic_hdr.as_ref().unwrap();
            assert!(dhdr.hdr10_static_st2086 && !dhdr.hdr10_plus_st2094_40 && dhdr.dolby_vision_profiles_mask == 0);
        }

        // 7. When hdr10_capable is true, force_hdr10 app entries preserve hdr_supported == true.
        assert_eq!(crate::ffi::vibe_server_set_bootstrap_apps_json(srv_h, host_name.as_ptr(), hdr_apps.as_ptr(), 0), 0);
        assert!(crate::get_server(srv_h).unwrap().state.bootstrap.read().unwrap().apps[0].hdr_supported);

        // 8. Legacy vibe_server_set_avc_sdr_only clears apps[*].hdr_supported and aligns hw_accelerated.
        assert_eq!(crate::ffi::vibe_server_set_avc_sdr_only(srv_h), 0);
        {
            let srv = crate::get_server(srv_h).unwrap();
            let boot = srv.state.bootstrap.read().unwrap();
            assert_eq!(boot.capabilities.video_codecs_mask, 0x01);
            assert!(!boot.capabilities.hdr10_capable);
            assert!(!boot.apps[0].hdr_supported);
            let cat = boot.capabilities.media_catalog.as_ref().unwrap();
            assert_eq!(cat.video_profiles.len(), 1);
            assert!(!cat.video_profiles[0].hw_accelerated);
            assert!(cat.dynamic_hdr.is_none());
            assert!(cat.slice_caps.is_empty());
        }

        vibe_server_stop(srv_h);
        vibe_identity_destroy(sh_id);
        vibe_identity_destroy(ch_id);
        crate::vibe_free_string(out_srv_hex);
        crate::vibe_free_string(out_cli_hex);
    }
}

#[tokio::test]
async fn test_v12_bind_with_tunnel_respects_restricted_capabilities_without_default_fallback() {
    use crate::media_caps::CODEC_H264;
    let srv_id = VibeIdentity::generate("v12-restricted-bind").unwrap();
    let mut boot = v12_bootstrap();
    boot.capabilities.video_codecs_mask = 1 << (CODEC_H264 - 1);
    boot.capabilities.hdr10_capable = false;
    boot.capabilities.ltr_frame_repair_capable = false;
    boot.capabilities.media_catalog = None;
    boot.apps[0].hdr_supported = true;

    let server = VibeQuicServer::bind("127.0.0.1:0".parse().unwrap(), srv_id, boot).unwrap();
    let snap = server.state.bootstrap.read().unwrap().clone();
    assert_eq!(snap.capabilities.video_codecs_mask, 0x01);
    assert!(!snap.capabilities.hdr10_capable);
    assert!(!snap.apps[0].hdr_supported);
    let cat = snap.capabilities.media_catalog.as_ref().unwrap();
    assert_eq!(cat.video_profiles.len(), 1);
    assert_eq!(cat.video_profiles[0].codec, CODEC_H264);
    assert_eq!(cat.video_profiles[0].bit_depth, 8);
    assert!(cat.dynamic_hdr.is_none());
    assert!(cat.slice_caps.is_empty());
    server.shutdown();
}


