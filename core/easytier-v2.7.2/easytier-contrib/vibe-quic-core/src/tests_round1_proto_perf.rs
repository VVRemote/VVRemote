//! Round 1 Modernization Unit & Integration Tests (Part 2):
//! `CTL-01` (4 MiB / 128B channel cap), `WRAP-01..06` (4-bit media epoch, 1..=253 wire path epoch,
//! 4-slot RFC 1982 `TrackDecodeOrderGate` across `u32::MAX -> 0`, `gcc.rs` `frame_id == 0` LTR ACK
//! & `feedback_seq` monotonicity), 4ms event-driven `tokio::select!` repair trigger,
//! `FEC-01/02/03`, and `rs_fec` Split-Nibble SIMD + 4-slot inverse matrix cache verification.

use std::cell::Cell;
use std::time::{Duration, Instant};

use bytes::{BufMut, Bytes, BytesMut};
use quinn::SendDatagramError;

use crate::crypto_pair::VibeIdentity;
use crate::endpoint::{VibeQuicClient, VibeQuicServer};
use crate::gcc::{LossRecoveryAction, VibeGccController};
use crate::media_caps::{CODEC_HEVC, MediaCapabilityCatalog, VideoSidebandTlv};
use crate::packetizer::{
    DEFAULT_FALLBACK_MAX_DGRAM, DatagramChannel, PacketizeFrameInput, UniVideoStreamMeta,
    VideoFrameReassembler, VideoPacketizer,
};
use crate::protocol::{
    FRAME_BOOTSTRAP_REQUEST, PERM_ALL_DEFAULT, PacketArrivalSample, StartSessionRequest,
    TransportFeedbackPacket, VIDEO_FLAG_END_OF_FRAME, VIDEO_FLAG_KEYFRAME, VIDEO_FLAG_LTR_MARK,
    VIDEO_FLAG_PARITY_SHARD, VideoShardHeader,
};
use crate::rs_fec::{
    encode_systematic_parity, fec_inv_cache_stats_current_thread, gf_mul_add_flat_scalar,
    gf_mul_add_slice, reconstruct_systematic_bytes,
};
use crate::seq_arith::{epoch4_is_newer, wire_epoch253_is_newer, wire_epoch253_is_newer_or_eq};
use crate::tests::build_test_bootstrap;
use crate::transport::{
    InMemoryTunnelPair, InProcessTunnelEndpoint, TransportLinkClass, VibeHybridUdpSocket,
};

#[test]
fn test_wrap01_to_wrap05_epoch_and_rfc1982_4slot_gate_and_gcc_frame0_ltr() {
    assert!(epoch4_is_newer(0, 15));
    assert!(epoch4_is_newer(2, 14));
    assert!(!epoch4_is_newer(15, 0));
    assert!(!epoch4_is_newer(3, 3));

    assert!(wire_epoch253_is_newer(1, 253));
    assert!(wire_epoch253_is_newer_or_eq(1, 253));
    assert!(wire_epoch253_is_newer_or_eq(5, 5));
    assert!(!wire_epoch253_is_newer_or_eq(253, 1));

    let mut reasm = VideoFrameReassembler::new();
    let now = Instant::now();
    let mk_single_shard =
        |fid: u32, epoch_low4: u8, flags: u8, byte: u8| -> (VideoShardHeader, Vec<u8>) {
            let mut stripe = Vec::with_capacity(5);
            stripe.extend_from_slice(&1u32.to_le_bytes());
            stripe.push(byte);
            (
                VideoShardHeader {
                    flags: flags | VIDEO_FLAG_END_OF_FRAME,
                    epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(u32::from(epoch_low4), 0, 0),
                    track_id: 0,
                    tw_seq: 1,
                    send_ts_us: 0,
                    frame_id: fid,
                    shard_idx: 0,
                    data_shards: 1,
                    parity_shards: 0,
                    reserved: 0,
                },
                stripe,
            )
        };

    let (h0, s0) = mk_single_shard(u32::MAX - 1, 15, VIDEO_FLAG_KEYFRAME, 0xA0);
    let out0 = reasm.push_decoded_shard_ordered_at(h0, &s0, now);
    assert_eq!(out0.len(), 1);
    assert_eq!(out0[0].frame_id, u32::MAX - 1);

    let (h3, s3) = mk_single_shard(1, 15, 0, 0xA3);
    let (h2, s2) = mk_single_shard(0, 15, 0, 0xA2);
    assert!(reasm.push_decoded_shard_ordered_at(h3, &s3, now).is_empty());
    assert!(reasm.push_decoded_shard_ordered_at(h2, &s2, now).is_empty());
    assert_eq!(reasm.held_reorder_count(0), 2);
    assert!(reasm.next_hold_expiry().is_some());

    let (h1, s1) = mk_single_shard(u32::MAX, 15, 0, 0xA1);
    let drained = reasm.push_decoded_shard_ordered_at(h1, &s1, now);
    let drained_ids: Vec<u32> = drained.iter().map(|f| f.frame_id).collect();
    assert_eq!(drained_ids, vec![u32::MAX, 0, 1]);
    assert!(reasm.next_hold_expiry().is_none());

    let (h_ep0, s_ep0) = mk_single_shard(2, 0, VIDEO_FLAG_KEYFRAME, 0xB0);
    assert_eq!(reasm.push_decoded_shard_ordered_at(h_ep0, &s_ep0, now).len(), 1);
    let (h_stale15, s_stale15) = mk_single_shard(3, 15, VIDEO_FLAG_KEYFRAME, 0xFF);
    assert!(
        reasm
            .push_decoded_shard_ordered_at(h_stale15, &s_stale15, now)
            .is_empty()
    );

    // WRAP-04 & WRAP-05: `VibeGccController` `frame_id == 0` LTR ACK + `feedback_seq` monotonicity:
    let mut gcc = VibeGccController::new(50_000, 3_000, 6_000, 0);
    let slot0 = gcc.ltr_tracker.record_server_ltr_emitted(0);
    assert_eq!(slot0, 0);

    let fb_ack0 = TransportFeedbackPacket {
        feedback_seq: u32::MAX,
        received_packets_window: 10,
        lost_packets_window: 0,
        decoder_pending_frames: 0,
        track_id: 0,
        ltr_control_byte: TransportFeedbackPacket::pack_ltr_control_v12(false, true, true, 0),
        avg_decode_time_us: 1_200,
        last_acked_ltr_frame_id: 0,
        last_decoded_frame_id: 0,
        samples: Vec::new(),
        extra_track_blocks: Vec::new(),
    };
    let _ = gcc.on_transport_feedback(&fb_ack0, Some(800));
    assert_eq!(
        gcc.ltr_tracker.acked_slot(),
        Some((0, 0)),
        "WRAP-04: frame_id == 0 MUST be accepted as verified LTR reference when has_acked_ltr() is set!"
    );

    let fb_wrap = TransportFeedbackPacket {
        feedback_seq: 0,
        received_packets_window: 8,
        lost_packets_window: 2,
        decoder_pending_frames: 0,
        track_id: 0,
        ltr_control_byte: TransportFeedbackPacket::pack_ltr_control_v12(true, true, true, 0),
        avg_decode_time_us: 1_200,
        last_acked_ltr_frame_id: 0,
        last_decoded_frame_id: 0,
        samples: vec![
            PacketArrivalSample {
                tw_seq: 10,
                send_ts_us: 10_000,
                recv_ts_us: 30_000,
                wire_bytes: 1200,
            },
            PacketArrivalSample {
                tw_seq: 11,
                send_ts_us: 12_000,
                recv_ts_us: 38_000,
                wire_bytes: 1200,
            },
        ],
        extra_track_blocks: Vec::new(),
    };
    let dec_wrap = gcc.on_transport_feedback(&fb_wrap, Some(800));
    assert!(matches!(
        dec_wrap.recovery_action,
        LossRecoveryAction::EncodeLtrRepairPFrame {
            ltr_slot: 0,
            ltr_frame_id: 0,
            ..
        }
    ));

    let prev_bw = dec_wrap.recommended_encoder_bitrate_kbps;
    let mut fb_stale = fb_wrap;
    fb_stale.feedback_seq = u32::MAX - 1;
    fb_stale.lost_packets_window = 50;
    fb_stale.received_packets_window = 1;
    let dec_stale = gcc.on_transport_feedback(&fb_stale, Some(800));
    assert_eq!(dec_stale.recommended_encoder_bitrate_kbps, prev_bw);
}

#[tokio::test]
async fn test_wrap02_hybrid_socket_drops_stale_tunnel_epoch_and_ctl01_and_4ms_proactive_repair() {
    let (tun_srv, tun_cli) = InMemoryTunnelPair::new_pair(101, 202, TransportLinkClass::PunchedP2p);
    let srv_sock =
        VibeHybridUdpSocket::bind_with_tunnel("127.0.0.1:0".parse().unwrap(), 1, Some(tun_srv))
            .unwrap();
    // Addendum #2.2: unauthenticated miss is strictly read-only (zero pre-AEAD slot writes);
    // once post-AEAD commit locks peer 202 at epoch=1, epoch=2 passes and stale epoch=253 drops!
    srv_sock.commit_authenticated_peer_epoch(202, 1, true);
    tun_cli
        .try_send_datagram(
            101,
            1,
            crate::transport::TunnelTrafficClass::LossyVideoBulk,
            Bytes::from_static(&[0x40, 1, 2, 3]),
        )
        .unwrap();
    tun_cli
        .try_send_datagram(
            101,
            253,
            crate::transport::TunnelTrafficClass::LossyVideoBulk,
            Bytes::from_static(&[0x40, 9, 9, 9]),
        )
        .unwrap();
    tun_cli
        .try_send_datagram(
            101,
            2,
            crate::transport::TunnelTrafficClass::LossyVideoBulk,
            Bytes::from_static(&[0x40, 4, 5, 6]),
        )
        .unwrap();

    let mut raw_bufs = [[0u8; 64]; 3];
    let mut slices: Vec<std::io::IoSliceMut<'_>> = raw_bufs
        .iter_mut()
        .map(|b| std::io::IoSliceMut::new(b.as_mut_slice()))
        .collect();
    let mut metas = [quinn::udp::RecvMeta::default(); 3];
    let n = std::future::poll_fn(|cx| {
        quinn::AsyncUdpSocket::poll_recv(&*srv_sock, cx, &mut slices, &mut metas)
    })
    .await
    .unwrap();
    assert_eq!(n, 2);
    assert_eq!(srv_sock.stale_tunnel_epoch_drops(), 1);

    let server_id = VibeIdentity::generate("ctl01-host").unwrap();
    let client_id = VibeIdentity::generate("ctl01-client").unwrap();
    let server = VibeQuicServer::bind(
        "127.0.0.1:0".parse().unwrap(),
        server_id.clone(),
        build_test_bootstrap(),
    )
    .unwrap();
    server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);

    let client =
        VibeQuicClient::connect_pinned(server.local_addr(), &client_id, server_id.ed25519_pubkey)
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
            request_virtual_display: false,
            virtual_display_as_secondary: false,
            adjust_physical_display: false,
            stretch_to_fit: false,
            mtu_payload_size: 1200,
            prefer_local_cursor_channel: false,
            client_media_catalog: Some(MediaCapabilityCatalog::default_desktop_host_catalog()),
            request_mic_uplink: false,
            enable_wire_observability: false,
            observability_sample_interval: 1,
            track_id: 0,
            host_dpi_scale_percent: 100,
            allow_single_session_relay: false,
            relay_max_bitrate_kbps: 10_000,
        })
        .await
        .unwrap();

    // CTL-01a: 4-byte header `[FRAME_BOOTSTRAP_REQUEST, 0xFF, 0xFF, 0xFF]` claiming 16 MiB (> 4 MiB cap):
    {
        let (mut bad_send, mut bad_recv) = client.connection.open_bi().await.unwrap();
        let fake_hdr = [FRAME_BOOTSTRAP_REQUEST, 0xFF, 0xFF, 0xFF];
        bad_send.write_all(&fake_hdr).await.unwrap();
        let _ = bad_send.finish();
        let mut resp_buf = [0u8; 16];
        let n_read = tokio::time::timeout(Duration::from_millis(100), bad_recv.read(&mut resp_buf))
            .await
            .unwrap()
            .unwrap_or(None);
        assert!(n_read.is_none(), "Server MUST reject >4 MiB 4-byte control header immediately!");
    }

    // CTL-01b: Forged VCH1 channel name with length 500 (> MAX_CHANNEL_NAME_LEN = 128) on bi-stream:
    {
        let (mut bad_ch_send, mut bad_ch_recv) = client.connection.open_bi().await.unwrap();
        let mut vch_hdr = Vec::with_capacity(10);
        vch_hdr.extend_from_slice(b"VCH1");
        vch_hdr.extend_from_slice(&500u16.to_be_bytes());
        vch_hdr.extend_from_slice(&[0u8; 4]);
        bad_ch_send.write_all(&vch_hdr).await.unwrap();
        let _ = bad_ch_send.finish();
        let mut resp_buf = [0u8; 16];
        let n_read =
            tokio::time::timeout(Duration::from_millis(100), bad_ch_recv.read(&mut resp_buf))
                .await
                .unwrap()
                .unwrap_or(None);
        assert!(n_read.is_none(), "Server MUST reject >128B VCH1 channel name on bi-stream!");
    }

    // 4ms Event-Driven Micro-Reorder Gate Timeout Test:
    server
        .send_video_frame_packetized(
            0,
            0,
            VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_LTR_MARK | VIDEO_FLAG_END_OF_FRAME,
            true,
            None,
            0,
            None,
            &[],
            &[&[0x00, 0x00, 0x00, 0x01, 0x65]],
        )
        .unwrap();
    // A complete compressed frame does not confirm a decoder reference.
    // Pull it immediately, then simulate the decoder output on the same epoch.
    let first = tokio::time::timeout(Duration::from_millis(35), async {
        loop {
            if let Some(frame) = client.pop_reassembled_video_frame() {
                break frame;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }).await.expect("initial reference did not arrive");
    assert_eq!((first.track_id, first.frame_id), (0, 0));
    assert!(client.video_stage(0, first.frame_id, crate::playback::DECODED, 1_000).is_some());

    server
        .send_video_frame_packetized(0, 2, VIDEO_FLAG_END_OF_FRAME, false, None, 0, None, &[], &[&[0x41, 0x99]])
        .unwrap();
    tokio::time::sleep(Duration::from_millis(45)).await;

    let abr = server.poll_abr_decision();
    assert!(
        matches!(
            abr.recovery_action,
            LossRecoveryAction::EncodeLtrRepairPFrame {
                ltr_slot: 0,
                ltr_frame_id: 0,
                ..
            }
        ),
        "4ms tokio::select! expiry MUST proactively deliver LTR_CTRL_REQUEST_REPAIR for frame_id=0 to server, got {:?}",
        abr.recovery_action
    );

    client.close();
    server.shutdown();
}

struct MockShrinkingChannel {
    advertised_mtu: Cell<usize>,
    wire_limit: Cell<usize>,
    sent_dgrams: std::cell::RefCell<Vec<Bytes>>,
}

impl DatagramChannel for MockShrinkingChannel {
    fn max_datagram_size(&self) -> Option<usize> {
        Some(self.advertised_mtu.get())
    }
    fn send_datagram(&self, data: Bytes) -> Result<(), SendDatagramError> {
        if data.len() > self.wire_limit.get() {
            self.advertised_mtu.set(1200);
            return Err(SendDatagramError::TooLarge);
        }
        self.sent_dgrams.borrow_mut().push(data);
        Ok(())
    }
    fn send_uni_video_stream(
        &self,
        vvf1_frame: Bytes,
        _meta: UniVideoStreamMeta,
        _probe: Option<crate::observability::ObservabilityProbePacket>,
    ) -> Result<bool, String> {
        self.sent_dgrams.borrow_mut().push(vvf1_frame);
        Ok(true)
    }
}

#[test]
fn test_fec01_large_sideband_fec02_too_large_fallback_fec03_overflow_and_rs_fec_simd_cache() {
    let tw_seq = crate::packetizer::MediaSequence::new(1);

    let chan_big = MockShrinkingChannel {
        advertised_mtu: Cell::new(1200),
        wire_limit: Cell::new(1200),
        sent_dgrams: std::cell::RefCell::new(Vec::new()),
    };
    let big_tlv = vec![VideoSidebandTlv {
        tlv_type: 0x01,
        flags: 0,
        value: Bytes::from(vec![0x5A; 48_000]),
    }];
    let big_frame: Vec<u8> = (0..180_000usize).map(|i| (i % 251) as u8).collect();
    let stats_big = VideoPacketizer::send_frame(
        &chan_big,
        &tw_seq,
        || 1_000,
        &PacketizeFrameInput {
            track_id: 0,
            media_epoch: 1,
            frame_id: 10,
            base_flags: VIDEO_FLAG_KEYFRAME,
            mark_slot: 0,
            ref_slot: 0,
            fec_pct: 10,
            min_parity_shards: 1,
            sideband_tlvs: &big_tlv,
            raw_slices: &[big_frame.as_slice()],
            host_timing_probe: None,
        },
    )
    .expect("FEC-01 large sideband frame must packetize cleanly without exceeding GF(2^8)");
    assert!(stats_big.used_uni_stream);

    let mut reasm = VideoFrameReassembler::new();
    let mut recovered_big = None;
    for pkt in chan_big.sent_dgrams.borrow().iter() {
        if let Some(f) = reasm.push_wire_datagram(pkt.clone()) {
            recovered_big = Some(f);
        }
    }
    let rf = recovered_big.expect("reassemble large sideband frame");
    assert_eq!(rf.sideband_tlvs.len(), 1);
    assert_eq!(rf.sideband_tlvs[0].value.len(), 48_000);
    assert_eq!(rf.payload.as_ref(), big_frame.as_slice());

    let chan_shrink = MockShrinkingChannel {
        advertised_mtu: Cell::new(1452),
        wire_limit: Cell::new(1200),
        sent_dgrams: std::cell::RefCell::new(Vec::new()),
    };
    let idr_16k = vec![0x7E; 16_384];
    let stats_shrink = VideoPacketizer::send_frame(
        &chan_shrink,
        &tw_seq,
        || 2_000,
        &PacketizeFrameInput {
            track_id: 0,
            media_epoch: 1,
            frame_id: 11,
            base_flags: VIDEO_FLAG_KEYFRAME,
            mark_slot: 0,
            ref_slot: 0,
            fec_pct: 15,
            min_parity_shards: 1,
            sideband_tlvs: &[],
            raw_slices: &[idr_16k.as_slice()],
            host_timing_probe: None,
        },
    )
    .expect("FEC-02 1-step fallback must save IDR frame on sudden MTU drop 1452 -> 1200");
    assert!(stats_shrink.used_uni_stream);

    let mut recovered_shrink = None;
    for pkt in chan_shrink.sent_dgrams.borrow().iter() {
        if let Some(f) = reasm.push_wire_datagram(pkt.clone()) {
            recovered_shrink = Some(f);
        }
    }
    assert_eq!(recovered_shrink.unwrap().payload.as_ref(), idr_16k.as_slice());

    struct ParityDropChannel {
        sent: std::cell::RefCell<Vec<Bytes>>,
    }
    impl DatagramChannel for ParityDropChannel {
        fn max_datagram_size(&self) -> Option<usize> {
            Some(1200)
        }
        fn send_datagram(&self, data: Bytes) -> Result<(), SendDatagramError> {
            let (hdr, _) = VideoShardHeader::decode_raw(data.clone()).unwrap();
            if (hdr.flags & VIDEO_FLAG_PARITY_SHARD) != 0 {
                return Err(SendDatagramError::TooLarge);
            }
            self.sent.borrow_mut().push(data);
            Ok(())
        }
    }
    let p_chan = ParityDropChannel {
        sent: std::cell::RefCell::new(Vec::new()),
    };
    let p_payload = vec![0x33u8; 4_000];
    let p_stats = VideoPacketizer::send_frame(
        &p_chan,
        &tw_seq,
        || 3_000,
        &PacketizeFrameInput {
            track_id: 0,
            media_epoch: 1,
            frame_id: 12,
            base_flags: 0,
            mark_slot: 0,
            ref_slot: 0,
            fec_pct: 25,
            min_parity_shards: 2,
            sideband_tlvs: &[],
            raw_slices: &[p_payload.as_slice()],
            host_timing_probe: None,
        },
    )
    .unwrap();
    assert_eq!(p_stats.total_parity_shards, 0);
    assert_eq!(p_chan.sent.borrow().len(), p_stats.total_data_shards);
    assert!(DEFAULT_FALLBACK_MAX_DGRAM <= 1200);

    let mut forged = BytesMut::with_capacity(16);
    forged.put_u32_le(u32::MAX);
    forged.extend_from_slice(&[0xAA; 12]);
    let forged_hdr = VideoShardHeader {
        flags: VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_END_OF_FRAME,
        epoch_and_ltr: 0x10,
        track_id: 1,
        tw_seq: 99,
        send_ts_us: 0,
        frame_id: 1,
        shard_idx: 0,
        data_shards: 1,
        parity_shards: 0,
        reserved: 0,
    };
    assert!(reasm.push_decoded_shard(forged_hdr, &forged).is_none());

    for len in [1usize, 15, 16, 17, 63, 64, 193, 517] {
        let src: Vec<u8> = (0..len).map(|i| ((i * 73 + 19) & 0xFF) as u8).collect();
        for coeff in [0u8, 1, 2, 0x53, 0xCA, 0xFF] {
            let mut dst_simd = vec![0xA5u8; len];
            let mut dst_scalar = vec![0xA5u8; len];
            gf_mul_add_slice(&mut dst_simd, &src, coeff);
            gf_mul_add_flat_scalar(&mut dst_scalar, &src, coeff);
            assert_eq!(dst_simd, dst_scalar);
        }
    }

    let (k, m) = (8usize, 3usize);
    let orig_data: Vec<Vec<u8>> = (0..k)
        .map(|r| (0..259usize).map(|c| ((r * 37 + c * 13) & 0xFF) as u8).collect())
        .collect();
    let data_refs: Vec<&[u8]> = orig_data.iter().map(Vec::as_slice).collect();
    let mut parities = vec![Vec::new(); m];
    encode_systematic_parity(&data_refs, &mut parities);

    let (hits_before, _) = fec_inv_cache_stats_current_thread();
    for _round in 0..3 {
        let mut loss_set: Vec<Option<Bytes>> = orig_data
            .iter()
            .map(|d| Some(Bytes::copy_from_slice(d)))
            .chain(parities.iter().map(|p| Some(Bytes::copy_from_slice(p))))
            .collect();
        loss_set[1] = None;
        loss_set[4] = None;
        loss_set[7] = None;
        reconstruct_systematic_bytes(&mut loss_set, k).expect("RS-FEC reconstruct");
        for i in 0..k {
            assert_eq!(loss_set[i].as_ref().unwrap().as_ref(), orig_data[i].as_slice());
        }
    }
    let (hits_after, _) = fec_inv_cache_stats_current_thread();
    assert!(hits_after >= hits_before + 2);
}

mod video_rx;
