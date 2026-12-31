//! Dual-Track QUIC Framing Verification Suite (`VVF1` Unidirectional Stream + `k <= 64` Bounded Datagram):
//! 1. 24-byte `VideoStreamFrameHeader` (`VVF1`) & 24-byte `VideoShardHeader` natural alignment,
//!    boundary `k = 64` (`u64` + `u16` static bitmask, 16-shard erasure recovery) vs `k = 65`
//!    automatic Track-A `VVF1` promotion, and mid-frame `TooLarge` zero-split promotion.
//! 2. `ActiveUniVideoCwndGuard` BDP `cwnd` exemption (`12%` Scavenger floor -> `1.5x BDP + 128 KiB`).
//! 3. Live `quinn` `VibeQuicServer` <-> `VibeQuicClient` 512 KiB 4K IDR + HDR10+ Sideband TLV over
//!    `open_uni()` multiplexed alongside `VCH1` (`vsp.cursor.v1`), cross-track causal reorder
//!    convergence `[100 (VVF1), 101..106 (Datagram)]` with zero PLI storm, asymmetric preemption
//!    (`ERR_VIDEO_STREAM_SUPERSEDED` + non-IDR anti-livelock protection), and receiver `STOP_SENDING`
//!    on oversized (`> 4 MiB`) and stale-epoch `VVF1` streams.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::{BufMut, Bytes, BytesMut};
use quinn::SendDatagramError;

use crate::channels::{CURSOR_KIND_CUSTOM_RGBA, CursorShapeMessage};
use crate::congestion::{MIN_CWND_BYTES, SharedGccPacingHandle};
use crate::crypto_pair::VibeIdentity;
use crate::dgram_video::{
    ERR_VIDEO_STREAM_OVERSIZED, ERR_VIDEO_STREAM_STALE_EPOCH, MAX_DGRAM_DATA_SHARDS,
    MAX_DGRAM_PARITY_SHARDS, MAX_STREAM_VIDEO_FRAME_BYTES, SAFE_DGRAM_STRIPE_CAP,
    VSP_UNI_VIDEO_MAGIC, VideoShardHeader, VideoStreamFrameHeader,
};
use crate::endpoint::{VibeQuicClient, VibeQuicServer};
use crate::media_caps::{CODEC_HEVC, SIDEBAND_TLV_HDR10_PLUS_ST2094_40, VideoSidebandTlv};
use crate::observability::ObservabilityProbePacket;
use crate::packetizer::{
    DatagramChannel, PacketizeFrameInput, UniVideoStreamMeta, VideoFrameReassembler,
    VideoPacketizer,
};
use crate::protocol::{
    PERM_ALL_DEFAULT, StartSessionRequest, VIDEO_FLAG_KEYFRAME, VIDEO_FLAG_LTR_MARK,
    VIDEO_FLAG_LTR_REPAIR,
};
use crate::tests_v12::v12_bootstrap;

struct DualCaptureMockChannel {
    max_dgram: AtomicUsize,
    space: AtomicUsize,
    dgrams: Mutex<Vec<Bytes>>,
    uni_streams: Mutex<Vec<(Bytes, UniVideoStreamMeta)>>,
}

impl DatagramChannel for DualCaptureMockChannel {
    fn datagram_space(&self) -> usize { self.space.load(Ordering::Relaxed) }
    fn max_datagram_size(&self) -> Option<usize> {
        Some(self.max_dgram.load(Ordering::Acquire))
    }

    fn send_datagram(&self, data: Bytes) -> Result<(), SendDatagramError> {
        if data.len() > self.max_dgram.load(Ordering::Acquire) {
            return Err(SendDatagramError::TooLarge);
        }
        self.dgrams.lock().unwrap().push(data);
        Ok(())
    }

    fn send_uni_video_stream(
        &self,
        vvf1_frame: Bytes,
        meta: UniVideoStreamMeta,
        probe: Option<ObservabilityProbePacket>,
    ) -> Result<bool, String> {
        self.uni_streams.lock().unwrap().push((vvf1_frame, meta));
        if let Some(p) = probe {
            let _ = self.send_datagram(p.encode());
        }
        Ok(true)
    }
}

#[test]
fn datagram_backlog_promotes_whole_frame_before_spending_sequence() {
    let chan = DualCaptureMockChannel {
        space: AtomicUsize::new(usize::MAX),
        max_dgram: AtomicUsize::new(1200),
        dgrams: Mutex::new(Vec::new()),
        uni_streams: Mutex::new(Vec::new()),
    };
    let seq = crate::packetizer::MediaSequence::new(8);
    let data = vec![23; 62_000];
    let send = |id| VideoPacketizer::send_frame(&chan, &seq, || 73, &PacketizeFrameInput {
        track_id: 0, media_epoch: 1, frame_id: id, base_flags: 0, mark_slot: 0, ref_slot: 0,
        fec_pct: 10, min_parity_shards: 1, sideband_tlvs: &[], raw_slices: &[&data],
        host_timing_probe: None,
    }).unwrap();
    let first = send(1);
    assert!(!first.used_uni_stream && first.total_parity_shards > 0);
    let window = first.total_wire_bytes
        + (first.total_data_shards + first.total_parity_shards - 1) * std::mem::size_of::<Bytes>();
    chan.dgrams.lock().unwrap().clear();
    chan.space.store(window - 1, Ordering::Relaxed);
    assert!(send(2).used_uni_stream);
    assert!(chan.dgrams.lock().unwrap().is_empty());
    let frames = chan.uni_streams.lock().unwrap();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].1.frame_id, 2);
    assert_eq!(&frames[0].0[VideoStreamFrameHeader::WIRE_LEN..], data.as_slice());
    drop(frames);
    chan.space.store(window, Ordering::Relaxed);
    assert!(!send(3).used_uni_stream);
    let next = seq.enqueue(|n| Ok::<_, ()>(n)).unwrap();
    assert_eq!(next as usize, 8 + 2 * (first.total_data_shards + first.total_parity_shards));
}

#[test]
fn test_dual_track_24b_headers_k64_u64_bitmask_rs_fec_and_k65_uni_stream_promotion() {
    assert_eq!(VideoStreamFrameHeader::WIRE_LEN, 24);
    assert_eq!(VideoShardHeader::WIRE_LEN, 24);

    let chan = DualCaptureMockChannel {
        space: AtomicUsize::new(usize::MAX),
        max_dgram: AtomicUsize::new(1200),
        dgrams: Mutex::new(Vec::new()),
        uni_streams: Mutex::new(Vec::new()),
    };
    let tw_seq = crate::packetizer::MediaSequence::new(1);
    let sideband = [VideoSidebandTlv {
        tlv_type: SIDEBAND_TLV_HDR10_PLUS_ST2094_40,
        flags: 0x01,
        value: Bytes::from_static(&[0x10, 0x20, 0x30, 0x40]),
    }];
    let k64_payload: Vec<u8> = (0..71_664).map(|i| ((i * 53 + 17) & 0xFF) as u8).collect();
    let stats_k64 = VideoPacketizer::send_frame(
        &chan,
        &tw_seq,
        || 10_000,
        &PacketizeFrameInput {
            track_id: 0,
            media_epoch: 5,
            frame_id: 42,
            base_flags: VIDEO_FLAG_LTR_MARK,
            mark_slot: 1,
            ref_slot: 0,
            fec_pct: 30,
            min_parity_shards: 4,
            sideband_tlvs: &sideband,
            raw_slices: &[&k64_payload],
            host_timing_probe: None,
        },
    )
    .expect("k=64 P-frame must succeed on Track-B bounded Datagram");

    assert!(!stats_k64.used_uni_stream);
    assert_eq!(stats_k64.total_data_shards, MAX_DGRAM_DATA_SHARDS);
    assert_eq!(stats_k64.total_parity_shards, MAX_DGRAM_PARITY_SHARDS);
    assert!(chan.uni_streams.lock().unwrap().is_empty());

    let wire_shards: Vec<Bytes> = chan.dgrams.lock().unwrap().drain(..).collect();
    assert_eq!(wire_shards.len(), 80);
    for s in &wire_shards {
        assert!(s.len() <= VideoShardHeader::WIRE_LEN + SAFE_DGRAM_STRIPE_CAP);
    }

    let erased_indices = [0usize, 1, 5, 9, 13, 19, 24, 29, 33, 38, 42, 47, 51, 56, 60, 63];
    let mut reasm = VideoFrameReassembler::new();
    let mut recovered = None;
    for (idx, pkt) in wire_shards.into_iter().enumerate() {
        if erased_indices.contains(&idx) {
            continue;
        }
        for f in reasm.push_wire_datagram_ordered(pkt) {
            recovered = Some(f);
        }
    }
    let frame_k64 = recovered.expect("u64 + u16 bitmask RS-FEC must recover 16 erased shards at k=64");
    assert_eq!((frame_k64.frame_id, frame_k64.mark_slot, frame_k64.media_epoch_low4), (42, 1, 5));
    assert_eq!(frame_k64.sideband_tlvs, sideband);
    assert_eq!(frame_k64.payload.as_ref(), k64_payload.as_slice());

    let k65_payload: Vec<u8> = (0..71_665).map(|i| ((i * 71 + 9) & 0xFF) as u8).collect();
    let stats_k65 = VideoPacketizer::send_frame(
        &chan,
        &tw_seq,
        || 20_000,
        &PacketizeFrameInput {
            track_id: 0,
            media_epoch: 5,
            frame_id: 43,
            base_flags: 0,
            mark_slot: 0,
            ref_slot: 1,
            fec_pct: 20,
            min_parity_shards: 1,
            sideband_tlvs: &sideband,
            raw_slices: &[&k65_payload],
            host_timing_probe: None,
        },
    )
    .expect("k=65 oversized P-frame must auto-promote to VVF1 uni-stream");

    assert!(stats_k65.used_uni_stream);
    assert!(chan.dgrams.lock().unwrap().is_empty());
    let uni_captured: Vec<(Bytes, UniVideoStreamMeta)> =
        chan.uni_streams.lock().unwrap().drain(..).collect();
    assert_eq!(uni_captured.len(), 1);
    assert_eq!(&uni_captured[0].0[0..4], &VSP_UNI_VIDEO_MAGIC);
    let out_k65 = reasm.push_wire_datagram_ordered(uni_captured[0].0.clone());
    assert_eq!(out_k65.len(), 1);
    assert_eq!(out_k65[0].payload.as_ref(), k65_payload.as_slice());
    assert_eq!(out_k65[0].sideband_tlvs, sideband);

    let pacing = Arc::new(SharedGccPacingHandle::new(80_000));
    pacing.set_measured_video_kbps(79_000);
    let scavenger_cwnd = pacing.compute_scavenger_cwnd_bytes(20_000);
    assert!(
        scavenger_cwnd <= 96 * 1024,
        "background scavenger cwnd must stay bounded <= 96 KiB during active video, got {}",
        scavenger_cwnd
    );
    {
        let _guard = pacing.enter_video_uni_stream();
        let idr_cwnd = pacing.compute_scavenger_cwnd_bytes(20_000);
        assert!(
            idr_cwnd >= 400 * 1024,
            "Track-A VVF1 cwnd guard must open cwnd to full 1.5x BDP + 128 KiB (>= 400 KiB), got {}",
            idr_cwnd
        );
    }
    assert_eq!(
        pacing.compute_scavenger_cwnd_bytes(20_000).max(MIN_CWND_BYTES),
        scavenger_cwnd,
        "dropping VVF1 guard must snap cwnd back to Scavenger residual floor"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_live_quic_vvf1_512kib_idr_cross_track_convergence_preemption_and_stop_sending() {
    let server_id = VibeIdentity::generate("vvf1-dual-track-host").unwrap();
    let client_id = VibeIdentity::generate("vvf1-dual-track-client").unwrap();
    let server_pub = server_id.ed25519_pubkey;

    let server = VibeQuicServer::bind(
        "127.0.0.1:0".parse().unwrap(),
        server_id,
        v12_bootstrap(),
    )
    .unwrap();
    server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);

    let client = VibeQuicClient::connect_pinned(server.local_addr(), &client_id, server_pub)
        .await
        .unwrap();
    let start = client
        .start_session(&StartSessionRequest {
            app_id: 1,
            width: 3840,
            height: 2160,
            fps_x100: 12000,
            codec: CODEC_HEVC,
            enable_hdr10: true,
            target_max_bitrate_kbps: 80_000,
            min_floor_bitrate_kbps: 5_000,
            audio_channels: 2,
            prefer_local_cursor_channel: true,
            enable_wire_observability: true,
            observability_sample_interval: 1,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(start.accepted);

    let cursor = CursorShapeMessage {
        shape_hash: 901,
        visible: true,
        standard_kind: CURSOR_KIND_CUSTOM_RGBA,
        width: 8,
        height: 8,
        hotspot_x: 1,
        hotspot_y: 1,
        pixels_rgba: vec![0xCC; 8 * 8 * 4],
        track_id: 0,
        position: None,
    };
    server.push_cursor_shape(&cursor).await.unwrap();

    let huge_idr_100: Vec<u8> = (0..524_288).map(|i| ((i * 97 + 13) & 0xFF) as u8).collect();
    let sidebands = vec![VideoSidebandTlv {
        tlv_type: SIDEBAND_TLV_HDR10_PLUS_ST2094_40,
        flags: 0x01,
        value: Bytes::from_static(&[0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF]),
    }];
    let (slot_100, stats_100) = server
        .send_video_frame_packetized(
            0,
            100,
            VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_LTR_MARK,
            true,
            None,
            1,
            None,
            &sidebands,
            &[&huge_idr_100],
        )
        .unwrap();
    assert_eq!(slot_100, 0);
    assert!(stats_100.used_uni_stream);

    for pfid in 101..=106u32 {
        let p_buf = vec![(pfid & 0xFF) as u8; 2048];
        let (_s, p_stats) = server
            .send_video_frame_packetized(0, pfid, 0, false, None, 1, None, &[], &[&p_buf])
            .unwrap();
        assert!(!p_stats.used_uni_stream);
    }

    let deadline = tokio::time::Instant::now() + Duration::from_millis(600);
    while tokio::time::Instant::now() < deadline {
        if client.received_reassembled_frames.lock().unwrap().len() >= 7 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let got_frames: Vec<_> = client
        .received_reassembled_frames
        .lock()
        .unwrap()
        .drain(..)
        .collect();
    let got_ids: Vec<u32> = got_frames.iter().map(|f| f.frame_id).collect();
    assert_eq!(
        got_ids,
        vec![100, 101, 102, 103, 104, 105, 106],
        "512 KiB VVF1 IDR + 6 early Track-B Datagram P-frames MUST converge in strict causal order!"
    );
    assert_eq!(got_frames[0].payload.as_ref(), huge_idr_100.as_slice());
    assert_eq!(got_frames[0].sideband_tlvs, sidebands);
    assert_eq!(client.received_cursors.lock().unwrap().len(), 1);

    // 2. Asymmetric Preemption (`ERR_VIDEO_STREAM_SUPERSEDED`) & Anti-Livelock Guard:
    //    `CONN_STREAM_WINDOW_BYTES` is `16 MiB`; firing `16` x `1.5 MiB` (`24 MiB > 16 MiB`) burst IDRs
    //    (`200..=215`) deterministically saturates `quinn`'s connection flow-control window (`Poll::Pending`)
    //    across both Linux and multi-core Windows runners, causing `disp.queue` to exceed
    //    `MAX_CONCURRENT_KEYFRAME_UNI_STREAMS_PER_TRACK (2)` and evict/reset superseded IDRs!
    let burst_idr_1536k = vec![0x24u8; 1536 * 1024];
    let oversized_non_idr = vec![0x23u8; 120 * 1024];

    for fid in 200..=215u32 {
        let _ = server
            .send_video_frame_packetized(
                0,
                fid,
                VIDEO_FLAG_KEYFRAME,
                false,
                None,
                0,
                None,
                &[],
                &[burst_idr_1536k.as_slice()],
            )
            .unwrap();
    }
    let (_, stats_non_idr) = server
        .send_video_frame_packetized(
            0,
            216,
            VIDEO_FLAG_LTR_REPAIR,
            false,
            Some(0),
            0,
            None,
            &[],
            &[&oversized_non_idr],
        )
        .unwrap();
    assert!(
        stats_non_idr.used_uni_stream,
        "120 KiB non-IDR frame must classify as Track-A VVF1"
    );

    let deadline2 = tokio::time::Instant::now() + Duration::from_millis(2500);
    let mut saw_215 = false;
    while tokio::time::Instant::now() < deadline2 {
        if client
            .received_reassembled_frames
            .lock()
            .unwrap()
            .iter()
            .any(|f| f.frame_id == 215 && f.payload.len() == burst_idr_1536k.len())
        {
            saw_215 = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        saw_215,
        "Latest preempting IDR 215 must survive trailing non-IDR 216 without livelock reset!"
    );
    assert!(
        server.uni_video_preempt_reset_count() >= 1,
        "16-frame rapid 1.5 MiB IDR burst (24 MiB > 16 MiB send_window) must trigger preempt eviction/reset on superseded IDRs"
    );

    // 3. Receiver `STOP_SENDING` Defense (`ERR_VIDEO_STREAM_OVERSIZED` & `ERR_VIDEO_STREAM_STALE_EPOCH`):
    let srv_conn = server
        .state
        .active_connection
        .read()
        .unwrap()
        .clone()
        .unwrap();
    {
        let mut bad_oversized = srv_conn.conn.open_uni().await.unwrap();
        let mut hdr_buf = [0u8; 24];
        let bad_hdr = VideoStreamFrameHeader {
            flags: VIDEO_FLAG_KEYFRAME,
            track_id: 0,
            epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(1, 0, 0),
            reserved: 0,
            frame_id: 999,
            payload_len: MAX_STREAM_VIDEO_FRAME_BYTES + 1024,
            send_ts_us: 1,
        };
        bad_hdr.write_into_slice(&mut hdr_buf);
        bad_oversized.write_all(&hdr_buf).await.unwrap();
        let stopped_code = tokio::time::timeout(Duration::from_millis(300), bad_oversized.stopped())
            .await
            .expect("client must immediately issue STOP_SENDING on > 4 MiB VVF1 header")
            .unwrap();
        assert_eq!(
            stopped_code,
            Some(quinn::VarInt::from_u32(ERR_VIDEO_STREAM_OVERSIZED))
        );
    }
    {
        let mut bad_stale = srv_conn.conn.open_uni().await.unwrap();
        let mut hdr_buf = [0u8; 24];
        let stale_hdr = VideoStreamFrameHeader {
            flags: VIDEO_FLAG_KEYFRAME,
            track_id: 0,
            epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(1, 0, 0),
            reserved: 0,
            frame_id: 215,
            payload_len: 4096,
            send_ts_us: 2,
        };
        stale_hdr.write_into_slice(&mut hdr_buf);
        bad_stale.write_all(&hdr_buf).await.unwrap();
        let stopped_code = tokio::time::timeout(Duration::from_millis(300), bad_stale.stopped())
            .await
            .expect("client must immediately issue STOP_SENDING on stale VVF1 header")
            .unwrap();
        assert_eq!(
            stopped_code,
            Some(quinn::VarInt::from_u32(ERR_VIDEO_STREAM_STALE_EPOCH))
        );
    }

    let mut _dummy = BytesMut::new();
    _dummy.put_u8(0);

    client.close();
    server.shutdown();
}

#[tokio::test]
async fn test_round8_audit_71676_budget_cid8_gcc_stream_stats_causal_100_101_102_weak_retry_and_lan_upgrade() {
    use std::io::IoSliceMut;
    use std::net::SocketAddr;
    use std::sync::Mutex;
    use std::task::{Context, Poll};
    use quinn::udp::RecvMeta;
    use crate::congestion::{
        KeepAliveTier, MAX_CONCURRENT_UNI_STREAMS, SharedGccPacingHandle, VSP_QUIC_CID_LEN,
    };
    use crate::dgram_video::{MAX_DGRAM_FEC_ENVELOPE_BYTES, MAX_DGRAM_RAW_PAYLOAD_NO_SIDEBAND};
    use crate::gcc::{BandwidthUsageState, VibeGccController};
    use crate::transport::{
        InMemoryTunnelPair, InProcessTunnelEndpoint, TransportLinkClass, TunnelTrafficClass,
        encode_stateless_tunnel_ula,
    };
    use crate::transport_ula::ensure_v6_socket_addr;
    use crate::transport_overlay::filter_and_normalize_os_recv_batch;

    assert_eq!(MAX_DGRAM_FEC_ENVELOPE_BYTES, 71_680);
    assert_eq!(MAX_DGRAM_RAW_PAYLOAD_NO_SIDEBAND, 71_676);
    assert_eq!(VSP_QUIC_CID_LEN, 8);
    assert_eq!(MAX_CONCURRENT_UNI_STREAMS, 256);

    let mut exact_71676 = vec![0x5Au8; MAX_DGRAM_RAW_PAYLOAD_NO_SIDEBAND];
    exact_71676[0..4].copy_from_slice(&[0, 0, 0, 1]);
    for b in &mut exact_71676[MAX_DGRAM_RAW_PAYLOAD_NO_SIDEBAND - 19..] {
        *b = 0x00;
    }
    let mk_mock = || DualCaptureMockChannel {
        space: AtomicUsize::new(usize::MAX),
        max_dgram: AtomicUsize::new(1200),
        dgrams: Mutex::new(Vec::new()),
        uni_streams: Mutex::new(Vec::new()),
    };
    let sink = mk_mock();
    let tw = crate::packetizer::MediaSequence::new(1);
    let st_71676 = VideoPacketizer::send_frame(
        &sink,
        &tw,
        || 10_000,
        &PacketizeFrameInput {
            track_id: 0,
            media_epoch: 1,
            frame_id: 1,
            base_flags: 0,
            mark_slot: 0,
            ref_slot: 0,
            fec_pct: 10,
            min_parity_shards: 2,
            sideband_tlvs: &[],
            raw_slices: &[&exact_71676],
            host_timing_probe: None,
        },
    )
    .unwrap();
    assert!(!st_71676.used_uni_stream && st_71676.total_data_shards == 64);
    let mut reasm = VideoFrameReassembler::new();
    let mut got_71676 = None;
    for (idx, pkt) in std::mem::take(&mut *sink.dgrams.lock().unwrap()).into_iter().enumerate() {
        if idx == 0 || idx == 63 {
            continue;
        }
        let out = reasm.push_wire_datagram_ordered(pkt);
        if !out.is_empty() {
            got_71676 = Some(out[0].payload.clone());
        }
    }
    assert_eq!(
        got_71676.as_deref(),
        Some(exact_71676.as_slice()),
        "71,676 B P-frame with 19 trailing 0x00 bytes must restore byte-for-byte after shard 0 + shard 63 erasure!"
    );

    let hdr_tlv = VideoSidebandTlv {
        tlv_type: SIDEBAND_TLV_HDR10_PLUS_ST2094_40,
        flags: 0,
        value: Bytes::from_static(&[1, 2, 3, 4, 5, 6, 7, 8]),
    };
    let sink_sb = mk_mock();
    let st_sb_promote = VideoPacketizer::send_frame(
        &sink_sb,
        &tw,
        || 12_000,
        &PacketizeFrameInput {
            track_id: 0,
            media_epoch: 1,
            frame_id: 2,
            base_flags: 0,
            mark_slot: 0,
            ref_slot: 0,
            fec_pct: 10,
            min_parity_shards: 1,
            sideband_tlvs: &[hdr_tlv],
            raw_slices: &[&exact_71676[..71_670]],
            host_timing_probe: None,
        },
    )
    .unwrap();
    assert!(
        st_sb_promote.used_uni_stream,
        "Sideband TLV shares the 71,680 B FEC envelope and cleanly promotes to Track-A VVF1 at > 71,680 B"
    );

    let pacing = Arc::new(SharedGccPacingHandle::new(50_000));
    pacing.set_measured_video_kbps(45_000);
    pacing.arm_video_uni_serialization_lease(32 * 1024);
    assert!(pacing.is_video_uni_cwnd_elevated());
    tokio::time::sleep(Duration::from_millis(12)).await;
    assert!(
        !pacing.is_video_uni_cwnd_elevated(),
        "BDP cwnd lease must expire right after serialization window so background file streams cannot free-ride!"
    );

    let mut gcc = VibeGccController::new(60_000, 3_000, 6_000, 0);
    let d0 = gcc.observe_quic_stream_stats(12_000, 10, 0, 100_000);
    let d1 = gcc.observe_quic_stream_stats(38_000, 50, 6, 220_000);
    assert_eq!(d1.state, BandwidthUsageState::Overusing);
    assert!(
        d1.recommended_encoder_bitrate_kbps < d0.recommended_encoder_bitrate_kbps,
        "Track-A QUIC stream RTT/loss surge must step VibeGCC down without waiting for Track-B datagram feedback!"
    );

    let mut gate_reasm = VideoFrameReassembler::new();
    let t0 = Instant::now();
    let idr98 = VideoStreamFrameHeader {
        flags: VIDEO_FLAG_KEYFRAME,
        track_id: 0,
        epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(1, 0, 0),
        reserved: 0,
        frame_id: 98,
        payload_len: 0,
        send_ts_us: 1,
    }
    .encode_frame_slices(&[], &[b"idr98"])
    .unwrap();
    assert_eq!(gate_reasm.push_wire_uni_stream_frame_at(idr98, t0).len(), 1);

    let mk_dgram_p = |fid: u32, tag: &[u8]| -> Bytes {
        let s = mk_mock();
        VideoPacketizer::send_frame(
            &s,
            &tw,
            || 1,
            &PacketizeFrameInput {
                track_id: 0,
                media_epoch: 1,
                frame_id: fid,
                base_flags: 0,
                mark_slot: 0,
                ref_slot: 0,
                fec_pct: 0,
                min_parity_shards: 0,
                sideband_tlvs: &[],
                raw_slices: &[tag],
                host_timing_probe: None,
            },
        )
        .unwrap();
        s.dgrams.lock().unwrap().remove(0)
    };
    assert!(gate_reasm.push_wire_datagram_ordered_at(mk_dgram_p(1000, b"gap"), t0).is_empty());
    gate_reasm.flush_expired_holds_at(t0 + Duration::from_millis(10));
    assert!(gate_reasm.needs_ltr_repair(0));

    let t1 = t0 + Duration::from_millis(15);
    assert!(gate_reasm.push_wire_datagram_ordered_at(mk_dgram_p(101, b"p101"), t1).is_empty());
    assert!(gate_reasm.push_wire_datagram_ordered_at(mk_dgram_p(102, b"p102"), t1).is_empty());

    let idr100 = VideoStreamFrameHeader {
        flags: VIDEO_FLAG_KEYFRAME,
        track_id: 0,
        epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(1, 0, 0),
        reserved: 0,
        frame_id: 100,
        payload_len: 0,
        send_ts_us: 2,
    }
    .encode_frame_slices(&[], &[b"idr100"])
    .unwrap();
    let batch_100 = gate_reasm.push_wire_uni_stream_frame_at(idr100, t1 + Duration::from_millis(25));
    let fids_100: Vec<u32> = batch_100.iter().map(|f| f.frame_id).collect();
    assert_eq!(
        fids_100,
        vec![100, 101, 102],
        "Delayed IDR 100 must release early-buffered Track-B P-frames in strict 100 -> 101 -> 102 causal order!"
    );

    let t2 = t1 + Duration::from_millis(30);
    gate_reasm.notify_stream_frame_started(0, 103, 0, 1, t2).unwrap();
    assert!(
        gate_reasm
            .push_wire_datagram_ordered_at(mk_dgram_p(104, b"p104"), t2 + Duration::from_millis(1))
            .is_empty()
    );
    gate_reasm.flush_expired_holds_at(t2 + Duration::from_millis(12));
    assert!(
        !gate_reasm.needs_ltr_repair(0),
        "In-flight oversized non-IDR stream 103 must extend hold timeout beyond 4ms without triggering spurious repair!"
    );
    let big_p103 = VideoStreamFrameHeader {
        flags: 0,
        track_id: 0,
        epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(1, 0, 0),
        reserved: 0,
        frame_id: 103,
        payload_len: 0,
        send_ts_us: 3,
    }
    .encode_frame_slices(&[], &[&vec![0x33u8; 80_000]])
    .unwrap();
    let batch_103 = gate_reasm.push_wire_uni_stream_frame_at(big_p103, t2 + Duration::from_millis(18));
    let fids_103: Vec<u32> = batch_103.iter().map(|f| f.frame_id).collect();
    assert_eq!(fids_103, vec![103, 104]);

    struct DropFirst64ProbeTunnel {
        inner: Arc<InMemoryTunnelPair>,
        dropped_once: Mutex<bool>,
        sent_64b_probes: AtomicU32,
    }
    impl InProcessTunnelEndpoint for DropFirst64ProbeTunnel {
        fn local_peer_id(&self) -> u32 {
            self.inner.local_peer_id()
        }
        fn try_send_datagram(
            &self,
            dst_peer_id: u32,
            wire_path_epoch: u8,
            tc: TunnelTrafficClass,
            payload: Bytes,
        ) -> std::io::Result<()> {
            if wire_path_epoch >= 2 && payload.len() < 200 {
                self.sent_64b_probes.fetch_add(1, Ordering::Relaxed);
                let mut g = self.dropped_once.lock().unwrap();
                if !*g {
                    *g = true;
                    return Ok(());
                }
            }
            self.inner.try_send_datagram(dst_peer_id, wire_path_epoch, tc, payload)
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

    let srv_id = VibeIdentity::generate("srv-r8-retry").unwrap();
    let cli_id = VibeIdentity::generate("cli-r8-retry").unwrap();
    let (tun_s, tun_c_raw) = InMemoryTunnelPair::new_pair(9101, 9102, TransportLinkClass::PunchedP2p);
    let tun_c = Arc::new(DropFirst64ProbeTunnel {
        inner: tun_c_raw,
        dropped_once: Mutex::new(false),
        sent_64b_probes: AtomicU32::new(0),
    });
    let srv = VibeQuicServer::bind_with_tunnel(
        "127.0.0.1:0".parse().unwrap(),
        srv_id.clone(),
        crate::tests_v12::v12_bootstrap(),
        Some(tun_s),
    )
    .unwrap();
    srv.authorize_ed25519_pubkey(cli_id.ed25519_pubkey, PERM_ALL_DEFAULT);
    let cli = VibeQuicClient::connect_pinned_over_tunnel(
        tun_c.clone(),
        9101,
        &cli_id,
        srv_id.ed25519_pubkey,
        KeepAliveTier::ActiveStream,
    )
    .await
    .unwrap();
    let mut req = StartSessionRequest::default();
    req.app_id = 1;
    req.width = 1280;
    req.height = 720;
    req.fps_x100 = 6000;
    req.codec = 2;
    req.target_max_bitrate_kbps = 4_000;
    req.min_floor_bitrate_kbps = 1_500;
    assert!(cli.start_session(&req).await.unwrap().accepted);
    srv.set_desktop_idle(true);
    tokio::time::sleep(Duration::from_millis(15)).await;

    let pre_gen = cli.last_path_generation.load(Ordering::Acquire);
    let _ = cli.bump_tunnel_epoch(9101).unwrap();
    let retry_deadline = tokio::time::Instant::now() + Duration::from_millis(250);
    while tokio::time::Instant::now() < retry_deadline {
        if cli.last_path_generation.load(Ordering::Acquire) > pre_gen {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        cli.last_path_generation.load(Ordering::Acquire) > pre_gen,
        "Conditional 64B weak-net retry must heal 0-FPS idle path handover within < 250ms when packet 1 drops!"
    );
    assert!(tun_c.sent_64b_probes.load(Ordering::Relaxed) >= 2);
    cli.close();
    srv.shutdown();

    let canon_ula = ensure_v6_socket_addr(encode_stateless_tunnel_ula(9101, 1));
    let lan_host: SocketAddr = "192.168.1.50:47999".parse().unwrap();
    let lan_host_v6 = ensure_v6_socket_addr(lan_host);
    let stray_lan: SocketAddr = "192.168.1.254:5353".parse().unwrap();

    let mut b0 = [0x11u8; 64];
    let mut b1 = [0x22u8; 64];
    let mut bufs_pure = [IoSliceMut::new(&mut b0), IoSliceMut::new(&mut b1)];
    let mut meta_pure = [
        RecvMeta { addr: lan_host, len: 64, stride: 64, ecn: None, dst_ip: None },
        RecvMeta { addr: stray_lan, len: 64, stride: 64, ecn: None, dst_ip: None },
    ];
    assert_eq!(
        filter_and_normalize_os_recv_batch(&mut bufs_pure, &mut meta_pure, 2, Some(canon_ula), None),
        0,
        "Pure tunnel client (`override_pair == None`) must reject physical UDP packets"
    );

    let mut c0 = [0x33u8; 64];
    let mut c1 = [0x44u8; 64];
    let mut bufs_hybrid = [IoSliceMut::new(&mut c0), IoSliceMut::new(&mut c1)];
    let mut meta_hybrid = [
        RecvMeta { addr: stray_lan, len: 64, stride: 64, ecn: None, dst_ip: None },
        RecvMeta { addr: lan_host, len: 64, stride: 64, ecn: None, dst_ip: None },
    ];
    let kept = filter_and_normalize_os_recv_batch(
        &mut bufs_hybrid,
        &mut meta_hybrid,
        2,
        Some(canon_ula),
        Some((canon_ula, lan_host_v6)),
    );
    assert_eq!(
        kept, 1,
        "When upgraded to LAN direct (`override_pair = Some`), LAN host packets must pass while stray LAN broadcasts are dropped!"
    );
    assert_eq!(meta_hybrid[0].addr, canon_ula);
    assert_eq!(bufs_hybrid[0][0], 0x44);
}
