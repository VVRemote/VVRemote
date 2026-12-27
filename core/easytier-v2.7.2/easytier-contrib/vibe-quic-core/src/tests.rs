use std::time::Duration;

use bytes::Bytes;

use crate::audio_duplex::{
    AudioUplinkMicHeader, MIC_FLAG_CLIENT_HW_AEC_ACTIVE, MIC_FLAG_OPUS_INBAND_FEC,
    MIC_FLAG_VAD_SPEECH, SpatialAudioObject,
};
use crate::channels::{
    CURSOR_KIND_CUSTOM_RGBA, ClipboardMessage, CursorShapeMessage, FileTransferMessage,
    ImeTextMessage, default_supported_channels,
};
use crate::crypto_pair::{VibeIdentity, parse_authorized_ed25519_pubkey};
use crate::endpoint::{HostBootstrapSnapshot, VibeQuicClient, VibeQuicServer};
use crate::media_caps::{
    AUDIO_LAYOUT_SURROUND_7_1, AUX_KIND_MV_8X8_DELTA, CHROMA_420, CHROMA_444, CODEC_AV1,
    CODEC_HEVC, CapabilityExtension, MediaCapabilityCatalog, SIDEBAND_TLV_DOLBY_VISION_RPU,
    SIDEBAND_TLV_HDR10_PLUS_ST2094_40, TRANSFER_ST2084_PQ, VideoSidebandTlv,
};
use crate::observability::{BottleneckOrigin, VideoE2eTimingExt};
use crate::protocol::{
    AppSummary, HostCapabilities, InputEdgeEvent, InputSnapshotPacket, KeyStateSyncMessage,
    RECONFIG_TIER_ADAPTIVE_CSD_IDR, RECONFIG_TIER_PARAM_ONLY_PFRAME,
    RECONFIG_TIER_SURFACE_CODEC_REINIT, ReconfigureSessionRequest, StartSessionRequest,
    VIDEO_FLAG_END_OF_FRAME, VIDEO_FLAG_KEYFRAME, VideoShardHeader,
};

pub(crate) fn build_test_bootstrap() -> HostBootstrapSnapshot {
    HostBootstrapSnapshot {
        server_uuid: "host-uuid-9001".to_string(),
        host_name: "Studio-RX7900XT".to_string(),
        running_app_id: 0,
        running_app_title: String::new(),
        active_width: 2560,
        active_height: 1440,
        active_fps_x100: 12_000,
        applist_etag: "sha256-applist-v42".to_string(),
        capabilities: HostCapabilities {
            video_codecs_mask: 0x0F,
            hdr10_capable: true,
            virtual_display_capable: true,
            ltr_frame_repair_capable: true,
            dynamic_session_reconfigure: true,
            max_quic_datagram_payload: 1200,
            supported_extension_channels: default_supported_channels(),
            media_catalog: Some(MediaCapabilityCatalog::default_desktop_host_catalog()),
            toggleable_e2e_observability: true,
        },
        apps: vec![
            AppSummary {
                app_id: 1,
                app_uuid: "app-1".to_string(),
                title: "Desktop (Virtual 144Hz)".to_string(),
                hdr_supported: true,
            },
            AppSummary {
                app_id: 2,
                app_uuid: "app-2".to_string(),
                title: "Cyberpunk 2077".to_string(),
                hdr_supported: true,
            },
        ],
    }
}

#[tokio::test]
async fn test_vsp1_v11_cpace_pake_enrollment_uri_3tier_reconfigure_timing_probe_and_seq_isolation()
{
    let server_id = VibeIdentity::generate("vibepollo-host").unwrap();
    let client_id = VibeIdentity::generate("artemis-android").unwrap();

    let server = VibeQuicServer::bind(
        "127.0.0.1:0".parse().unwrap(),
        server_id.clone(),
        build_test_bootstrap(),
    )
    .expect("QUIC server bind");
    let addr = server.local_addr();

    // 1. Verify 1-attempt atomic PIN burn on failed CPace PAKE guess:
    server.set_pairing_pin(Some("8426".to_string()));
    let wrong_guess =
        VibeQuicClient::pair_with_server(addr, &client_id, "dev-1", "Artemis", "9999").await;
    assert!(wrong_guess.is_err(), "Wrong PIN must fail CPace PAKE");
    let replay_right_after_burn =
        VibeQuicClient::pair_with_server(addr, &client_id, "dev-1", "Artemis", "8426").await;
    assert!(
        replay_right_after_burn.is_err(),
        "Armed short PIN MUST be atomically burned after 1 failed online guess!"
    );

    // 2. Verify Zero-MITM `vsp://pair?host=...&fp=<64-hex>&token=<128b>` Pinned-Fingerprint Enrollment:
    let (_parsed_uri, uri_str) = server.arm_one_time_enrollment_uri(None).unwrap();
    let fake_fp = "00".repeat(32);
    let tampered_uri = uri_str.replace(&server_id.ed25519_pubkey_hex(), &fake_fp);
    assert!(
        VibeQuicClient::pair_with_enrollment_uri(&tampered_uri, &client_id, "dev-1", "Artemis")
            .await
            .is_err()
    );
    let (_, clean_uri) = server.arm_one_time_enrollment_uri(None).unwrap();
    let pinned_ed =
        VibeQuicClient::pair_with_enrollment_uri(&clean_uri, &client_id, "dev-1", "Artemis")
            .await
            .expect("vsp://pair pinned enrollment must succeed");
    assert_eq!(pinned_ed, server_id.ed25519_pubkey);

    let auth_line = client_id.to_authorized_key_line();
    assert_eq!(
        parse_authorized_ed25519_pubkey(&auth_line).unwrap(),
        client_id.ed25519_pubkey
    );

    let client = VibeQuicClient::connect_pinned(addr, &client_id, pinned_ed)
        .await
        .expect("1-RTT Zero-PIN Ed25519 connect (0-RTT disabled)");
    client.set_raw_shard_tap(true);

    let initial_presence = client.subscribe_presence().await.unwrap();
    assert_eq!(initial_presence.event_kind, 1);

    let boot1 = client.fetch_bootstrap("").await.unwrap();
    assert_eq!(boot1.apps.len(), 2);
    let boot2 = client.fetch_bootstrap("sha256-applist-v42").await.unwrap();
    assert!(boot2.applist_unmodified && boot2.apps.is_empty());

    // 3. Verify realistic OS default catalog negotiation:
    let mut client_cat = MediaCapabilityCatalog::default_desktop_host_catalog();
    client_cat.extensions.push(CapabilityExtension {
        namespace_uri: "urn:vsp:ext:qualcomm-gsr".to_string(),
        version: 1,
        critical: false,
        payload: vec![1, 2],
    });
    let start_resp = client
        .start_session(&StartSessionRequest {
            app_id: 2,
            width: 2560,
            height: 1440,
            fps_x100: 12_000,
            codec: CODEC_HEVC,
            enable_hdr10: true,
            target_max_bitrate_kbps: 80_000,
            min_floor_bitrate_kbps: 5_000,
            audio_channels: 8,
            request_virtual_display: true,
            virtual_display_as_secondary: false,
            adjust_physical_display: false,
            stretch_to_fit: false,
            mtu_payload_size: 1200,
            prefer_local_cursor_channel: true,
            client_media_catalog: Some(client_cat),
            request_mic_uplink: true,
            enable_wire_observability: false,
            observability_sample_interval: 1,
            track_id: 0,
            host_dpi_scale_percent: 150,
            allow_single_session_relay: false,
            relay_max_bitrate_kbps: 12_000,
        })
        .await
        .unwrap();
    assert!(start_resp.accepted);
    let neg_v = start_resp.negotiated_video.unwrap();
    assert_eq!(neg_v.codec, CODEC_AV1);
    assert_eq!(neg_v.bit_depth, 10);
    assert_eq!(neg_v.chroma_subsampling, CHROMA_444);
    assert_eq!(neg_v.color_transfer, TRANSFER_ST2084_PQ);
    assert_eq!(neg_v.active_ltr_slots, 2);
    assert!(neg_v.sub_frame_delivery);
    assert!(!neg_v.npu_mv_assist_active);

    let neg_a = start_resp.negotiated_audio.unwrap();
    assert_eq!(neg_a.downlink_channel_layout, AUDIO_LAYOUT_SURROUND_7_1);
    assert!(!neg_a.spatial_objects_active);
    assert!(neg_a.uplink_mic_active && neg_a.host_software_aec_active);

    // 4. Verify 3-Tier ReconfigureSession:
    let tier1 = client
        .reconfigure_session(&ReconfigureSessionRequest {
            width: 2560,
            height: 1440,
            fps_x100: 6_000,
            enable_hdr10: true,
            target_max_bitrate_kbps: 50_000,
            min_floor_bitrate_kbps: 4_000,
            reason: 2,
            track_id: 0,
            codec: 0,
            bit_depth: 10,
            chroma_subsampling: CHROMA_444,
            host_dpi_scale_percent: 175,
        })
        .await
        .unwrap();
    assert_eq!(tier1.refresh_tier, RECONFIG_TIER_PARAM_ONLY_PFRAME);
    assert_eq!(tier1.new_media_epoch, 1);
    assert_eq!(tier1.active_dpi_scale_percent, 175);

    let tier2 = client
        .reconfigure_session(&ReconfigureSessionRequest {
            width: 1440,
            height: 2560,
            fps_x100: 12_000,
            enable_hdr10: true,
            target_max_bitrate_kbps: 65_000,
            min_floor_bitrate_kbps: 4_000,
            reason: 1,
            track_id: 0,
            codec: 0,
            bit_depth: 10,
            chroma_subsampling: CHROMA_444,
            host_dpi_scale_percent: 225,
        })
        .await
        .unwrap();
    assert_eq!(tier2.refresh_tier, RECONFIG_TIER_ADAPTIVE_CSD_IDR);
    assert_eq!(tier2.new_media_epoch, 2);
    assert!(!tier2.inline_codec_csd.is_empty());

    let tier3 = client
        .reconfigure_session(&ReconfigureSessionRequest {
            width: 3840,
            height: 2160,
            fps_x100: 12_000,
            enable_hdr10: false,
            target_max_bitrate_kbps: 90_000,
            min_floor_bitrate_kbps: 5_000,
            reason: 5,
            track_id: 0,
            codec: CODEC_HEVC,
            bit_depth: 8,
            chroma_subsampling: CHROMA_420,
            host_dpi_scale_percent: 150,
        })
        .await
        .unwrap();
    assert_eq!(tier3.refresh_tier, RECONFIG_TIER_SURFACE_CODEC_REINIT);
    assert_eq!(tier3.new_media_epoch, 3);
    assert_eq!(tier3.active_chroma, CHROMA_420);

    // 5. Verify Loss-Proof Cumulative Mouse + 3-Slot Edge Ring + KeyStateSync:
    client
        .send_input_snapshot(&InputSnapshotPacket {
            track_id: 0,
            controller_id: 0,
            edge_count: 1,
            input_seq: 1,
            client_ts_us: 1_000,
            button_flags: 0,
            lt: 0,
            rt: 0,
            lx: 0,
            ly: 0,
            rx: 0,
            ry: 0,
            accum_mouse_x: 100,
            accum_mouse_y: 200,
            edges: [
                InputEdgeEvent::new(true, 1, 0x57),
                InputEdgeEvent::empty(),
                InputEdgeEvent::empty(),
            ],
            pointer_mode_and_mods: 0,
        })
        .unwrap();
    // Simulate packet #2 (accum_mouse_x=140, y=180) LOST in network! Send packet #3 (accum_mouse_x=175, y=160):
    client
        .send_input_snapshot(&InputSnapshotPacket {
            track_id: 0,
            controller_id: 0,
            edge_count: 2,
            input_seq: 3,
            client_ts_us: 16_000,
            button_flags: 0,
            lt: 0,
            rt: 0,
            lx: 0,
            ly: 0,
            rx: 0,
            ry: 0,
            accum_mouse_x: 175,
            accum_mouse_y: 160,
            edges: [
                InputEdgeEvent::new(false, 2, 0x57),
                InputEdgeEvent::new(true, 1, 0x57),
                InputEdgeEvent::empty(),
            ],
            pointer_mode_and_mods: 0,
        })
        .unwrap();
    client
        .send_key_state_sync(&KeyStateSyncMessage {
            track_id: 0,
            sync_seq: 1,
            all_keys_up: true,
            modifiers_mask: 0,
            pressed_vk_codes: Vec::new(),
        })
        .await
        .unwrap();

    // 6. Verify VCH1 channels + Cursor LRU deduplication:
    client
        .send_ime_utf8(&ImeTextMessage {
            action: 2,
            text_utf8: "你好 VSP/1 v1.1！".to_string(),
            cursor_char_offset: 0,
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
            total_bytes: 5,
            sha256: vec![0xAA; 32],
            chunk_offset: 0,
            data: b"hello".to_vec(),
        })
        .await
        .unwrap();
    client
        .send_file_transfer_msg(&FileTransferMessage {
            transfer_id: 7,
            action: 3,
            file_name: "clip.bin".to_string(),
            total_bytes: 128,
            chunk_offset: 0,
            sha256: vec![0xBB; 32],
            chunk_bytes: vec![0x42; 128],
        })
        .await
        .unwrap();

    client.set_cursor_mode(false).await.unwrap();
    assert!(!server.state.streaming_client().unwrap().local_cursor.load(std::sync::atomic::Ordering::Acquire));
    client.set_cursor_mode(true).await.unwrap();
    assert!(server.state.streaming_client().unwrap().local_cursor.load(std::sync::atomic::Ordering::Acquire));
    let rgba_cursor = CursorShapeMessage {
        shape_hash: 0xDEAD_BEEF_1111,
        standard_kind: CURSOR_KIND_CUSTOM_RGBA,
        visible: true,
        width: 16,
        height: 16,
        hotspot_x: 2,
        hotspot_y: 2,
        pixels_rgba: vec![0xFF; 16 * 16 * 4],
        track_id: 1,
        position: Some(0x1234_4321),
    };
    server.push_cursor_shape(&rgba_cursor).await.unwrap();
    server.push_cursor_shape(&rgba_cursor).await.unwrap();

    // 7. Verify observability OFF -> 0 `DGRAM_TIMING_PROBE` packets sent:
    let _unused_hdr_type: Option<VideoShardHeader> = None;
    let (slot0, _) = server
        .send_video_frame_packetized(
            0,
            10,
            VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_END_OF_FRAME,
            true,
            None,
            0,
            Some(VideoE2eTimingExt {
                host_capture_dur_us: 900,
                host_encode_queue_us: 200,
                host_encode_dur_us: 2_500,
                host_pacer_hold_us: 100,
            }),
            &[],
            &[&[0x00, 0x00, 0x00, 0x01, 0x26]],
        )
        .unwrap();
    assert_eq!(slot0, 0);
    let (slot1, _) = server
        .send_video_frame_packetized(0, 11, VIDEO_FLAG_END_OF_FRAME, true, None, 0, None, &[], &[&[0x11]])
        .unwrap();
    let (slot2, _) = server
        .send_video_frame_packetized(0, 12, VIDEO_FLAG_END_OF_FRAME, true, None, 0, None, &[], &[&[0x22]])
        .unwrap();
    assert_eq!(slot1, 1);
    assert_eq!(slot2, 0, "2-slot ping-pong LTR wraps 0 -> 1 -> 0");

    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(
        server.latest_pointer_delta(),
        (75, -40),
        "Cumulative mouse recovered 100% of dropped packet #2 travel!"
    );
    assert_eq!(
        server.latest_pointer_delta(),
        (0, 0),
        "std::mem::take MUST atomically clear accumulated pointer delta after drain!"
    );
    assert!(server.pop_latest_key_sync().unwrap().all_keys_up);
    assert_eq!(server.pop_latest_ime().unwrap().text_utf8, "你好 VSP/1 v1.1！");
    assert!(server.pop_latest_clipboard().is_some());
    assert!(server.pop_latest_file_msg().is_some());

    {
        let mut cq = client.received_cursors.lock().unwrap();
        let c1 = cq.pop_front().unwrap();
        let c2 = cq.pop_front().unwrap();
        assert_eq!(c1.pixels_rgba.len(), 1024);
        assert_eq!(c1.track_id, 1);
        assert!(c2.pixels_rgba.is_empty());
    }
    assert!(client.received_timing_probes.lock().unwrap().is_empty());
    {
        let rq = client.received_reassembled_frames.lock().unwrap();
        assert!(rq.iter().any(|f| f.track_id == 0 && f.frame_id == 10));
    }

    // 8. Turn observability ON + send multi-shard frame + verify standalone `DGRAM_TIMING_PROBE (0x08)`:
    client.set_observability_config(true, 1, true).await.unwrap();
    let sidebands = vec![
        VideoSidebandTlv {
            tlv_type: SIDEBAND_TLV_HDR10_PLUS_ST2094_40,
            flags: 0,
            value: Bytes::from_static(&[0xB5, 0x00, 0x3C, 0x00, 0x01, 0x04]),
        },
        VideoSidebandTlv {
            tlv_type: SIDEBAND_TLV_DOLBY_VISION_RPU,
            flags: 0,
            value: Bytes::from_static(&[0x19, 0x08, 0x09]),
        },
    ];
    server
        .send_video_frame_packetized(
            0,
            20,
            VIDEO_FLAG_END_OF_FRAME,
            false,
            None,
            1,
            Some(VideoE2eTimingExt {
                host_capture_dur_us: 1_100,
                host_encode_queue_us: 300,
                host_encode_dur_us: 14_500,
                host_pacer_hold_us: 200,
            }),
            &sidebands,
            &[&[0xAA, 0xBB, 0xCC, 0xDD]],
        )
        .unwrap();
    server
        .send_video_aux_shard(AUX_KIND_MV_8X8_DELTA, 20, 0, 1, 4096, &[0x10, 0x20])
        .unwrap();

    let audio_seq1 = server
        .send_audio_frame_spatial(
            0x00FF,
            8_192,
            5_000,
            2,
            &[SpatialAudioObject {
                object_id: 7,
                spread_and_flags: 1,
                azimuth_cdeg: -4_500,
                elevation_cdeg: 1_500,
                distance_log8: 120,
                gain_half_db: -2,
            }],
            &[0xF8, 0xFF, 0xFE],
        )
        .unwrap();
    assert_eq!(audio_seq1, 1);

    client
        .send_uplink_mic_frame(
            &AudioUplinkMicHeader {
                flags: MIC_FLAG_VAD_SPEECH | MIC_FLAG_OPUS_INBAND_FEC,
                mic_seq: 65_535,
                tw_seq: 1,
                client_capture_ts_us: 25_000,
                render_ref_audio_seq: audio_seq1,
                acoustic_echo_delay_us: 3_200,
            },
            &[0x48, 0x11],
        )
        .unwrap();
    client
        .send_uplink_mic_frame(
            &AudioUplinkMicHeader {
                flags: MIC_FLAG_CLIENT_HW_AEC_ACTIVE | MIC_FLAG_VAD_SPEECH,
                mic_seq: 0,
                tw_seq: 2,
                client_capture_ts_us: 30_000,
                render_ref_audio_seq: audio_seq1,
                acoustic_echo_delay_us: 0,
            },
            &[0x48, 0x22],
        )
        .unwrap();

    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(client.received_timing_probes.lock().unwrap().len(), 1);
    let diag = client
        .analyze_timed_video_shard(0, 20, 400, 1_800, 8_333)
        .expect("E2E diagnostic from standalone DGRAM_TIMING_PROBE");
    assert_eq!(diag.frame_id, 20);
    assert_eq!(diag.host_encode_dur_us, 14_500);
    assert_eq!(diag.bottleneck, BottleneckOrigin::HostEncoderSaturated);

    let mic1 = server.pop_latest_uplink_mic().expect("mic #65535");
    assert_eq!(mic1.matched_downlink_ref_seq, Some(1));
    let mic2 = server.pop_latest_uplink_mic().expect("mic #0");
    assert!(mic2.bypass_host_software_aec);

    client.close();
    server.shutdown();
}

#[tokio::test]
async fn test_unified_controller_wait_pin_and_simultaneous_qr_key_coexistence() {
    use crate::pake_pair::is_strict_physical_lan_source;

    assert!(is_strict_physical_lan_source("192.168.1.25:47999".parse().unwrap()));
    assert!(is_strict_physical_lan_source("10.0.0.15:47999".parse().unwrap()));
    assert!(is_strict_physical_lan_source("127.0.0.1:47999".parse().unwrap()));
    assert!(!is_strict_physical_lan_source("10.144.144.2:47999".parse().unwrap()));
    assert!(!is_strict_physical_lan_source("100.64.0.9:47999".parse().unwrap()));
    assert!(!is_strict_physical_lan_source("198.18.0.1:47999".parse().unwrap()));
    assert!(!is_strict_physical_lan_source("203.0.113.42:47999".parse().unwrap()));

    let srv_id = VibeIdentity::generate("unified-host").unwrap();
    let cli_pin_id = VibeIdentity::generate("lan-controller").unwrap();
    let cli_qr_id = VibeIdentity::generate("qr-controller").unwrap();
    let server = std::sync::Arc::new(
        VibeQuicServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            srv_id.clone(),
            build_test_bootstrap(),
        )
        .unwrap(),
    );
    let addr = server.local_addr();

    // Arm QR key on host FIRST; controller then initiates a waiting 6-digit PIN session (`wait:482915`)
    // and host confirms `482915` 120ms later — neither secret clobbers the other!
    let (_parsed_qr, qr_uri) = server.arm_one_time_enrollment_uri(None).unwrap();
    let invitation = server.state.invitation.read().unwrap().status();

    let srv_clone = server.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(120)).await;
        srv_clone.set_pairing_pin(Some("482 915".to_string()));
    });

    let paired_by_pin = VibeQuicClient::pair_with_server(
        addr,
        &cli_pin_id,
        "ctrl-pin-1",
        "Desktop-LAN",
        "wait:482915",
    )
    .await
    .expect("Controller-generated 6-digit PIN must succeed once host enters PIN");
    assert_eq!(paired_by_pin, srv_id.ed25519_pubkey);
    assert_eq!(server.state.invitation.read().unwrap().status(), invitation);

    // Meanwhile the armed QR / pairing key is STILL intact and valid for a QR client!
    let paired_by_qr = VibeQuicClient::pair_with_enrollment_uri(
        &qr_uri,
        &cli_qr_id,
        "ctrl-qr-2",
        "Android-Scanner",
    )
    .await
    .expect("Coexisting QR enrollment key must still succeed");
    assert_eq!(paired_by_qr, srv_id.ed25519_pubkey);
    assert_eq!(server.state.invitation.read().unwrap().status() & 255, crate::host_pin::Phase::Paired as u64);

    server.shutdown();
}
