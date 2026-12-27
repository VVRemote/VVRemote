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

mod test_alloc_counter {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    thread_local! {
        static COUNTING: Cell<bool> = const { Cell::new(false) };
        static ALLOCS: Cell<usize> = const { Cell::new(0) };
    }

    struct CountingAllocator;

    #[global_allocator]
    static GLOBAL_ALLOC: CountingAllocator = CountingAllocator;

    unsafe impl GlobalAlloc for CountingAllocator {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            COUNTING.with(|c| {
                if c.get() {
                    ALLOCS.with(|a| a.set(a.get() + 1));
                }
            });
            unsafe { System.alloc(layout) }
        }

        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            COUNTING.with(|c| {
                if c.get() {
                    ALLOCS.with(|a| a.set(a.get() + 1));
                }
            });
            unsafe { System.alloc_zeroed(layout) }
        }

        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            COUNTING.with(|c| {
                if c.get() {
                    ALLOCS.with(|a| a.set(a.get() + 1));
                }
            });
            unsafe { System.realloc(ptr, layout, new_size) }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    pub fn measure_allocs<R>(f: impl FnOnce() -> R) -> (R, usize) {
        ALLOCS.with(|a| a.set(0));
        COUNTING.with(|c| c.set(true));
        let res = f();
        COUNTING.with(|c| c.set(false));
        let count = ALLOCS.with(Cell::get);
        (res, count)
    }
}

#[test]
fn test_flush_expired_holds_zero_alloc_steady_state_and_scratch_reuse() {
    let mut reasm = VideoFrameReassembler::new();
    let now = Instant::now();
    let mk_single_shard = |tid: u8, fid: u32, flags: u8| -> (VideoShardHeader, Vec<u8>) {
        let mut stripe = Vec::with_capacity(5);
        stripe.extend_from_slice(&1u32.to_le_bytes());
        stripe.push(0xAA);
        (
            VideoShardHeader {
                flags: flags | VIDEO_FLAG_END_OF_FRAME,
                epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(1, 0, 0),
                track_id: tid,
                tw_seq: fid,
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

    // Deliver keyframes on two tracks so track_gates has multiple entries with hold_len == 0.
    let (h0, s0) = mk_single_shard(0, 0, VIDEO_FLAG_KEYFRAME);
    let (h1, s1) = mk_single_shard(1, 0, VIDEO_FLAG_KEYFRAME);
    assert_eq!(reasm.push_decoded_shard_ordered_at(h0, &s0, now).len(), 1);
    assert_eq!(reasm.push_decoded_shard_ordered_at(h1, &s1, now).len(), 1);
    assert_eq!(reasm.held_reorder_count(0), 0);
    assert_eq!(reasm.held_reorder_count(1), 0);

    // Steady-state flush with zero held frames must perform zero heap allocations.
    let (_, steady_allocs) = test_alloc_counter::measure_allocs(|| {
        for _ in 0..1_000 {
            reasm.flush_expired_holds_at(now);
        }
    });
    assert_eq!(
        steady_allocs, 0,
        "flush_expired_holds_at must allocate 0 times when no frames are held"
    );

    // Create an out-of-order hold on track 0 (frame 2 while expecting frame 1).
    let (h2, s2) = mk_single_shard(0, 2, 0);
    assert!(reasm.push_decoded_shard_ordered_at(h2, &s2, now).is_empty());
    assert_eq!(reasm.held_reorder_count(0), 1);

    // First flush with an active hold primes hold_flush_scratch; subsequent calls reuse it with 0 allocs.
    reasm.flush_expired_holds_at(now + Duration::from_millis(1));
    assert_eq!(reasm.held_reorder_count(0), 1);

    let (_, reuse_allocs) = test_alloc_counter::measure_allocs(|| {
        for _ in 0..100 {
            reasm.flush_expired_holds_at(now + Duration::from_millis(2));
        }
    });
    assert_eq!(
        reuse_allocs, 0,
        "flush_expired_holds_at must reuse hold_flush_scratch without reallocating"
    );

    // Expiring the hold still clears it and triggers repair.
    reasm.flush_expired_holds_at(now + Duration::from_millis(10));
    assert_eq!(reasm.held_reorder_count(0), 0);
    assert!(reasm.needs_ltr_repair(0));
}

#[test]
fn test_recent_frame_spans_fifo_eviction_and_multitrack_lookup() {
    use crate::client_rx::{RECENT_FRAME_SPANS_CAP, RecentFrameSpans};

    let mut spans = RecentFrameSpans::new();
    assert_eq!(spans.len(), 0);
    assert!(spans.get(1, 0, 0).is_none());
    assert!(spans.find_latest_by_track_and_frame(0, 0).is_none());

    // Fill all 64 slots across 2 tracks.
    for i in 0..RECENT_FRAME_SPANS_CAP as u32 {
        let track = (i % 2) as u8;
        let t = u64::from(i) * 100;
        spans.record(track, i, 1, t, t + 10);
    }
    assert_eq!(spans.len(), RECENT_FRAME_SPANS_CAP);

    // Update both the most-recently-written slot (fast path) and an older slot (index path).
    spans.record(1, 63, 1, 6290, 6350);
    let s63 = spans.get(1, 1, 63).expect("frame 63 present");
    assert_eq!(s63.first_recv_us, 6290);
    assert_eq!(s63.last_recv_us, 6350);

    spans.record(0, 10, 1, 950, 1050);
    let s10 = spans.get(1, 0, 10).expect("frame 10 present");
    assert_eq!(s10.first_recv_us, 950);
    assert_eq!(s10.last_recv_us, 1050);
    assert_eq!(spans.len(), RECENT_FRAME_SPANS_CAP);

    // Inserting a 65th frame must evict slot 0 (frame 0, track 0, epoch 1) in exact FIFO order
    // without aliasing the evicted key to the newly inserted frame.
    spans.record(0, 64, 1, 6400, 6410);
    assert_eq!(spans.len(), RECENT_FRAME_SPANS_CAP);
    assert!(spans.get(1, 0, 0).is_none(), "oldest FIFO entry must be evicted");
    assert!(spans.find_latest_by_track_and_frame(0, 0).is_none());
    assert!(spans.get(1, 1, 1).is_some(), "second oldest entry must remain");
    assert_eq!(spans.get(1, 0, 64).unwrap().first_recv_us, 6400);

    // Same (track_id, frame_id) in a newer epoch: find_latest_by_track_and_frame must return the newer epoch.
    spans.record(0, 10, 2, 9000, 9050);
    assert_eq!(spans.get(1, 0, 10).unwrap().first_recv_us, 950);
    assert_eq!(spans.get(2, 0, 10).unwrap().first_recv_us, 9000);
    let latest = spans
        .find_latest_by_track_and_frame(0, 10)
        .expect("latest epoch for (0, 10)");
    assert_eq!(latest.epoch, 2);
    assert_eq!(latest.first_recv_us, 9000);

    // Steady-state churn across 256 additional frames must perform zero heap allocations.
    let (_, churn_allocs) = test_alloc_counter::measure_allocs(|| {
        for i in 100u32..356u32 {
            let track = (i % 4) as u8;
            let epoch = ((i / 64) & 0x0F) as u8;
            for shard in 0u64..4 {
                let ts = u64::from(i) * 100 + shard;
                spans.record(track, i, epoch, ts, ts);
            }
        }
    });
    assert_eq!(
        churn_allocs, 0,
        "RecentFrameSpans must not allocate during steady-state churn"
    );
    assert_eq!(spans.len(), RECENT_FRAME_SPANS_CAP);

    spans.clear();
    assert_eq!(spans.len(), 0);
    assert!(spans.find_latest_by_track_and_frame(3, 355).is_none());
}

#[tokio::test]
async fn test_client_rx_wakeup_and_vvf1_stream_start_expiry_timeliness() {
    use crate::dgram_video::VideoStreamFrameHeader;

    let server_id = VibeIdentity::generate("rx-wakeup-host").unwrap();
    let client_id = VibeIdentity::generate("rx-wakeup-client").unwrap();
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

    // Part A: External reassembler mutation + rx_wakeup_notify during datagram silence
    // must wake the receive loop and emit repair feedback promptly.
    {
        let mut reasm = client.reassembler.lock().unwrap();
        let gate = reasm.track_gates.entry(0).or_default();
        gate.trigger_repair();
    }
    client.rx_wakeup_notify.notify_one();

    let mut got_wakeup_repair = false;
    let deadline = Instant::now() + Duration::from_millis(250);
    while Instant::now() < deadline {
        if !matches!(
            server.poll_abr_decision().recovery_action,
            LossRecoveryAction::None
        ) {
            got_wakeup_repair = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        got_wakeup_repair,
        "rx_wakeup_notify must refresh maybe_expiry and emit repair feedback during datagram silence"
    );

    // Part B: VVF1 uni-stream start must wake the loop (extending hold window) and stream abort
    // must wake the loop again so the held frame expires promptly instead of waiting for 80ms+.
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
    let frame0 = tokio::time::timeout(Duration::from_millis(250), async {
        loop {
            if let Some(frame) = client.pop_reassembled_video_frame() {
                break frame;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("initial keyframe did not arrive");
    assert_eq!((frame0.track_id, frame0.frame_id), (0, 0));
    assert!(client.video_stage(0, frame0.frame_id, crate::playback::DECODED, 1_000).is_some());
    server.state.latest_abr.write().unwrap().recovery_action = LossRecoveryAction::None;

    // Open a VVF1 uni-stream for frame 1 and send only its 24-byte header (stalled body).
    let peer = server.state.streaming_client().unwrap();
    let mut uni_send = peer.conn.open_uni().await.unwrap();
    let vvf1_hdr = VideoStreamFrameHeader {
        flags: VIDEO_FLAG_END_OF_FRAME,
        epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(u32::from(frame0.media_epoch_low4), 0, 0),
        track_id: 0,
        reserved: 0,
        frame_id: 1,
        payload_len: 1024,
        send_ts_us: 0,
    };
    let mut hdr_buf = [0u8; VideoStreamFrameHeader::WIRE_LEN];
    vvf1_hdr.write_into_slice(&mut hdr_buf);
    uni_send.write_all(&hdr_buf).await.unwrap();

    // Wait until client registers frame 1 in flights via notify_stream_frame_started.
    let flight_deadline = Instant::now() + Duration::from_millis(250);
    while Instant::now() < flight_deadline {
        let active = client
            .reassembler
            .lock()
            .unwrap()
            .track_gates
            .get(&0)
            .is_some_and(|g| !g.flights.is_empty());
        if active {
            break;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert!(
        client
            .reassembler
            .lock()
            .unwrap()
            .track_gates
            .get(&0)
            .is_some_and(|g| !g.flights.is_empty()),
        "VVF1 stream header should register an in-flight stream on the client reassembler"
    );

    // Send out-of-order P-frame 2 via datagram; it must be held while stream 1 is in flight.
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
            &[&[0x41, 0x99]],
        )
        .unwrap();
    let hold_deadline = Instant::now() + Duration::from_millis(250);
    while Instant::now() < hold_deadline {
        if client.reassembler.lock().unwrap().held_reorder_count(0) == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert_eq!(client.reassembler.lock().unwrap().held_reorder_count(0), 1);

    // Wait 25ms (> 12ms base hold timeout, < 80ms in-flight uni-stream hold timeout):
    // frame 2 must remain held while stream 1 is active.
    tokio::time::sleep(Duration::from_millis(25)).await;
    assert_eq!(client.reassembler.lock().unwrap().held_reorder_count(0), 1);
    assert!(!client.reassembler.lock().unwrap().needs_ltr_repair(0));

    // Abort the stalled VVF1 stream: UniStreamInflightGuard::drop must call
    // notify_stream_frame_aborted + wakeup_notify.notify_one(), shortening the expiry
    // and triggering repair feedback promptly during datagram silence.
    let _ = uni_send.reset(quinn::VarInt::from_u32(1));
    drop(uni_send);

    let mut got_abort_repair = false;
    let abort_deadline = Instant::now() + Duration::from_millis(250);
    while Instant::now() < abort_deadline {
        if !matches!(
            server.poll_abr_decision().recovery_action,
            LossRecoveryAction::None
        ) {
            got_abort_repair = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        got_abort_repair,
        "aborting in-flight VVF1 stream must wake client_rx and trigger repair feedback promptly"
    );

    client.close();
    server.shutdown();
}

#[test]
fn bench_video_rx_10000_shards_optimized() {
    use std::sync::Mutex;
    use crate::client_rx::{RecentFrameSpans, record_frame_span};

    const FRAMES: u32 = 1_000;
    const SHARDS_PER_FRAME: u8 = 10;
    const SHARD_PAYLOAD_LEN: usize = 1000;

    let mut wire_shards: Vec<Bytes> =
        Vec::with_capacity((FRAMES as usize) * (SHARDS_PER_FRAME as usize));
    let body = vec![0x5Au8; SHARD_PAYLOAD_LEN];
    for fid in 0..FRAMES {
        let flags = if fid == 0 {
            VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_END_OF_FRAME
        } else {
            VIDEO_FLAG_END_OF_FRAME
        };
        for sidx in 0..SHARDS_PER_FRAME {
            let mut stripe = Vec::with_capacity(4 + SHARD_PAYLOAD_LEN);
            if sidx == 0 {
                let total_len = (SHARDS_PER_FRAME as u32) * (SHARD_PAYLOAD_LEN as u32) - 4;
                stripe.extend_from_slice(&total_len.to_le_bytes());
                stripe.extend_from_slice(&body[..SHARD_PAYLOAD_LEN - 4]);
            } else {
                stripe.extend_from_slice(&body);
            }
            let hdr = VideoShardHeader {
                flags,
                epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(1, 0, 0),
                track_id: 0,
                tw_seq: fid * u32::from(SHARDS_PER_FRAME) + u32::from(sidx),
                send_ts_us: 0,
                frame_id: fid,
                shard_idx: sidx,
                data_shards: SHARDS_PER_FRAME,
                parity_shards: 0,
                reserved: 0,
            };
            wire_shards.push(hdr.encode_raw(&stripe));
        }
    }

    let reasm_shared = Mutex::new(VideoFrameReassembler::new());
    let spans_q = Mutex::new(RecentFrameSpans::new());
    let now = Instant::now();

    let mut reasm_locks: usize = 0;
    let mut completed_frames: usize = 0;
    let start = Instant::now();
    let (_, total_allocs) = test_alloc_counter::measure_allocs(|| {
        let mut _maybe_expiry = {
            reasm_locks += 1;
            reasm_shared.lock().unwrap().next_hold_expiry()
        };
        for (i, dgram) in wire_shards.into_iter().enumerate() {
            let recv_us = i as u64;
            if let Some((tid, fid)) = VideoShardHeader::peek_track_and_frame(&dgram) {
                record_frame_span(&spans_q, tid, fid, dgram[2] >> 4, recv_us, recv_us);
            }
            {
                reasm_locks += 1;
                let mut reasm = reasm_shared.lock().unwrap();
                let ready = reasm.push_wire_datagram_ordered_at(dgram, now);
                completed_frames += ready.len();
                _maybe_expiry = reasm.next_hold_expiry();
            }
        }
    });
    let elapsed = start.elapsed();

    let mut flush_reasm = VideoFrameReassembler::new();
    let (h0, s0) = (
        VideoShardHeader {
            flags: VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_END_OF_FRAME,
            epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(1, 0, 0),
            track_id: 0,
            tw_seq: 1,
            send_ts_us: 0,
            frame_id: 0,
            shard_idx: 0,
            data_shards: 1,
            parity_shards: 0,
            reserved: 0,
        },
        vec![1, 0, 0, 0, 0xAA],
    );
    assert_eq!(
        flush_reasm.push_decoded_shard_ordered_at(h0, &s0, now).len(),
        1
    );
    let flush_start = Instant::now();
    let (_, flush_allocs) = test_alloc_counter::measure_allocs(|| {
        for _ in 0..9_000 {
            flush_reasm.flush_expired_holds_at(now);
        }
    });
    let flush_elapsed = flush_start.elapsed();

    eprintln!(
        "[OPTIMIZED_BENCH] shards=10000 frames={} reasm_locks={} total_allocs={} elapsed_us={} | flush_9000_allocs={} flush_9000_us={}",
        completed_frames,
        reasm_locks,
        total_allocs,
        elapsed.as_micros(),
        flush_allocs,
        flush_elapsed.as_micros(),
    );
    assert_eq!(completed_frames, FRAMES as usize);
    assert_eq!(reasm_locks, 10_001);
    assert_eq!(flush_allocs, 0);
}
