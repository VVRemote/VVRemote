//! Round 2 Cross-Repo Audit Unit Tests (Part A — Protocol, Input, Gate, Transport & RS-FEC, `< 350` lines).

use std::time::{Duration, Instant};

use bytes::Bytes;
use quinn::SendDatagramError;

use crate::channels::CursorShapeLruTracker;
use crate::desktop_abr::CursorLruByteTracker;
use crate::dgram_feedback::PacketArrivalSample;
use crate::gcc::{LossRecoveryAction, VibeGccController};
use crate::packetizer::{
    DatagramChannel, PacketizeFrameInput, REPAIR_FEEDBACK_RETRY_INTERVAL, VideoFrameReassembler,
    VideoPacketizer,
};
use crate::protocol::{
    CONTROLLER_ID_KEYBOARD_MOUSE, InputEdgeEvent, InputSnapshotPacket, POINTER_HAS_WHEEL_RX_RY,
    TransportFeedbackPacket, VIDEO_FLAG_KEYFRAME, VIDEO_FLAG_LTR_MARK, VIDEO_FLAG_LTR_REPAIR,
};
use crate::rs_fec::{encode_systematic_parity, reconstruct_systematic_bytes};
use crate::server_input::{ServerInputEventQueue, TrackInputAccumulator, VibeCServerInputEvent};
use crate::transport::VibeHybridUdpSocket;
use crate::transport_overlay::AtomicPeerEpochFilter;

struct VecChannel {
    mtu: usize,
    wire: std::sync::Mutex<Vec<Bytes>>,
}

impl DatagramChannel for VecChannel {
    fn max_datagram_size(&self) -> Option<usize> {
        Some(self.mtu)
    }
    fn send_datagram(&self, data: Bytes) -> Result<(), SendDatagramError> {
        self.wire.lock().unwrap().push(data);
        Ok(())
    }
}

#[test]
fn test_cumulative_wheel_delta_gamepad_isolation_inp_r2_01_and_1000hz_mouse_coalescing() {
    let mut acc = TrackInputAccumulator::new();
    let mk_kbm = |seq: u32, cum_wv: i16, cum_wh: i16, has_w: bool, btns: u32| InputSnapshotPacket {
        track_id: 0,
        controller_id: CONTROLLER_ID_KEYBOARD_MOUSE,
        edge_count: 0,
        input_seq: seq,
        client_ts_us: 1_000,
        button_flags: btns,
        lt: 0,
        rt: 0,
        lx: 0,
        ly: 0,
        rx: cum_wv,
        ry: cum_wh,
        accum_mouse_x: seq as i32 * 5,
        accum_mouse_y: 0,
        edges: [InputEdgeEvent::empty(); 3],
        pointer_mode_and_mods: if has_w { POINTER_HAS_WHEEL_RX_RY } else { 0 },
    };

    let (_, ev1) = acc.ingest_snapshot(&mk_kbm(1, 120, -120, true, 0x01));
    assert_eq!((ev1[0].wheel_v_120, ev1[0].wheel_h_120, ev1[0].button_flags), (120, -120, 0x01));
    let (_, ev2) = acc.ingest_snapshot(&mk_kbm(2, 120, -120, true, 0x01));
    assert_eq!((ev2[0].wheel_v_120, ev2[0].wheel_h_120), (0, 0));
    let (_, ev3) = acc.ingest_snapshot(&mk_kbm(3, 360, -240, true, 0x01));
    assert_eq!((ev3[0].wheel_v_120, ev3[0].wheel_h_120), (240, -120));

    let _ = acc.ingest_snapshot(&mk_kbm(4, 32_700, 0, true, 0));
    let wrapped_wv = 32_700i16.wrapping_add(120);
    assert!(wrapped_wv < 0);
    let (_, ev5) = acc.ingest_snapshot(&mk_kbm(5, wrapped_wv, 0, true, 0));
    assert_eq!(ev5[0].wheel_v_120, 120);

    let mut gp_pkt = mk_kbm(6, 0, 0, false, 0x1000);
    gp_pkt.controller_id = 0;
    gp_pkt.accum_mouse_x = 99;
    let (_, gp_evs) = acc.ingest_snapshot(&gp_pkt);
    assert!(gp_evs.is_empty() || gp_evs.iter().all(|e| e.button_flags != 0x1000));

    let mut acc_loss = TrackInputAccumulator::new();
    let mut p_init = mk_kbm(100, 0, 0, false, 0);
    p_init.edge_count = 1;
    p_init.edges[0] = InputEdgeEvent::new(true, 10, 0x41);
    assert_eq!(acc_loss.ingest_snapshot(&p_init).1.len(), 1);

    let mut p_after_blackout = mk_kbm(145, 0, 0, false, 0);
    p_after_blackout.edge_count = 1;
    p_after_blackout.edges[0] = InputEdgeEvent::new(false, (10 + 45) & 0x3F, 0x41);
    let (_, recovered_evs) = acc_loss.ingest_snapshot(&p_after_blackout);
    assert_eq!(recovered_evs.len(), 1);
    assert_eq!((recovered_evs[0].edge_vk_code, recovered_evs[0].edge_is_down), (0x41, 0));

    let mut q = ServerInputEventQueue::with_capacity(512);
    q.push(VibeCServerInputEvent {
        track_id: 0,
        has_key_edge: 1,
        edge_is_down: 1,
        edge_vk_code: 0x57,
        ..Default::default()
    });
    for i in 0..1_500 {
        q.push(VibeCServerInputEvent {
            track_id: 0,
            dx_or_abs_x: 2,
            dy_or_abs_y: if i % 2 == 0 { 1 } else { -1 },
            ..Default::default()
        });
    }
    q.push(VibeCServerInputEvent {
        track_id: 0,
        has_key_edge: 1,
        edge_is_down: 0,
        edge_vk_code: 0x57,
        ..Default::default()
    });

    let first = q.pop_front().expect("key down preserved");
    assert_eq!((first.has_key_edge, first.edge_is_down, first.edge_vk_code), (1, 1, 0x57));
    let coalesced_move = q.pop_front().expect("coalesced 1500 mouse moves in causal order");
    assert_eq!((coalesced_move.has_key_edge, coalesced_move.dx_or_abs_x, coalesced_move.dy_or_abs_y), (0, 3_000, 0));
    let third = q.pop_front().expect("key up preserved without eviction");
    assert_eq!((third.has_key_edge, third.edge_is_down, third.edge_vk_code), (1, 0, 0x57));
    assert!(q.pop_front().is_none());
}

#[test]
fn test_gate_r2_01_02_03_hw_ltr_confirm_zero_loss_repair_feedback_and_multitrack_20ms_retry() {
    let mut reasm = VideoFrameReassembler::new();
    reasm.set_auto_confirm_ltr(false);
    let ch = VecChannel {
        mtu: 1200,
        wire: std::sync::Mutex::new(Vec::new()),
    };
    let tw = crate::packetizer::MediaSequence::new(1);
    let idr = [0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x99];
    VideoPacketizer::send_frame(
        &ch,
        &tw,
        || 1_000,
        &PacketizeFrameInput {
            track_id: 1,
            media_epoch: 1,
            frame_id: 10,
            base_flags: VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_LTR_MARK,
            mark_slot: 2,
            ref_slot: 0,
            fec_pct: 0,
            min_parity_shards: 0,
            sideband_tlvs: &[],
            raw_slices: &[&idr],
            host_timing_probe: None,
        },
    )
    .unwrap();
    let t0 = Instant::now();
    for d in ch.wire.lock().unwrap().drain(..) {
        assert_eq!(reasm.push_wire_datagram_ordered_at(d, t0).len(), 1);
    }
    assert_eq!(reasm.pending_hw_ltr_for_slot(1, 2), Some(10));
    assert_eq!(reasm.confirmed_ltr_for_track(1), None);

    VideoPacketizer::send_frame(
        &ch,
        &tw,
        || 2_000,
        &PacketizeFrameInput {
            track_id: 1,
            media_epoch: 1,
            frame_id: 12,
            base_flags: VIDEO_FLAG_LTR_REPAIR,
            mark_slot: 0,
            ref_slot: 2,
            fec_pct: 0,
            min_parity_shards: 0,
            sideband_tlvs: &[],
            raw_slices: &[&[1, 2, 3, 4]],
            host_timing_probe: None,
        },
    )
    .unwrap();
    for d in ch.wire.lock().unwrap().drain(..) {
        assert!(reasm.push_wire_datagram_ordered_at(d, t0).is_empty());
    }

    let t_4ms = t0 + Duration::from_millis(5);
    reasm.flush_expired_holds_at(t_4ms);
    assert!(reasm.needs_ltr_repair(1));
    let fb1 = reasm
        .take_repair_feedback_packet_at(50, t_4ms)
        .expect("4ms initial REQUEST_REPAIR");
    assert_eq!((fb1.track_id, fb1.received_packets_window, fb1.lost_packets_window), (1, 0, 0));
    assert!(fb1.requests_ltr_repair() && !fb1.has_acked_ltr());

    assert!(
        reasm
            .take_repair_feedback_packet_at(51, t_4ms + Duration::from_millis(10))
            .is_none()
    );
    let fb_retry = reasm
        .take_repair_feedback_packet_at(52, t_4ms + REPAIR_FEEDBACK_RETRY_INTERVAL)
        .expect("20ms periodic REQUEST_REPAIR retry");
    assert_eq!(fb_retry.track_id, 1);
    assert!(fb_retry.requests_ltr_repair());

    let mut gcc = VibeGccController::new(40_000, 4_000, 6_000, 5);
    let dec_before = gcc.on_transport_feedback(
        &TransportFeedbackPacket {
            feedback_seq: 1,
            received_packets_window: 2,
            lost_packets_window: 0,
            decoder_pending_frames: 0,
            track_id: 0,
            ltr_control_byte: 0,
            avg_decode_time_us: 1_500,
            last_acked_ltr_frame_id: 0,
            last_decoded_frame_id: 1,
            samples: vec![
                PacketArrivalSample {
                    tw_seq: 1,
                    send_ts_us: 10_000,
                    recv_ts_us: 20_000,
                    wire_bytes: 1_200,
                },
                PacketArrivalSample {
                    tw_seq: 2,
                    send_ts_us: 26_000,
                    recv_ts_us: 36_000,
                    wire_bytes: 1_200,
                },
            ],
            extra_track_blocks: Vec::new(),
        },
        None,
    );
    let dec_repair = gcc.on_transport_feedback(&fb1, None);
    assert_ne!(dec_repair.recovery_action, LossRecoveryAction::None);
    assert_eq!(dec_repair.loss_ratio, 0.0);
    assert_eq!(
        dec_repair.recommended_encoder_bitrate_kbps,
        dec_before.recommended_encoder_bitrate_kbps
    );

    assert!(reasm.confirm_ltr_decoded(1, 2, 10));
    assert_eq!(reasm.confirmed_ltr_for_track(1), Some((2, 10)));
    let dropped_frame = crate::packetizer::ReassembledVideoFrame {
        queued_at: None,
        track_id: 1,
        frame_id: 10,
        media_epoch_low4: 1,
        flags: VIDEO_FLAG_LTR_MARK,
        mark_slot: 2,
        ref_slot: 0,
        slice_count: 1,
        sideband_tlvs: Vec::new(),
        payload: Bytes::from_static(&[1]),
    };
    reasm.notify_queued_frame_dropped(&dropped_frame);
    assert_eq!(reasm.confirmed_ltr_for_track(1), None);
    assert!(!reasm.confirm_ltr_decoded(1, 2, 10));
}

#[test]
fn test_wrap_r2_01_2way_epoch_filter_quic_initial_fec_and_unified_lru() {
    let filter = AtomicPeerEpochFilter::new();
    let set_of = |p: u32| ((p.wrapping_mul(0x9E37_79B9) >> 27) as usize) & 31;
    let p_a = 101u32;
    let p_b = (102..2000u32).find(|&x| set_of(x) == set_of(p_a)).unwrap();
    let short_1rtt = [0x43u8; 64];
    let fake_small_long_hdr = [0xC3u8; 200];
    let valid_quic_initial = vec![0xC3u8; 1200];

    assert!(filter.accept_inbound(p_a, 10, &short_1rtt));
    filter.commit_authenticated_epoch(p_a, 10, true);
    assert!(filter.accept_inbound(p_b, 20, &short_1rtt));
    filter.commit_authenticated_epoch(p_b, 20, true);
    assert!(!filter.accept_inbound(p_a, 9, &short_1rtt));
    assert!(!filter.accept_inbound(p_b, 19, &short_1rtt));
    assert!(!filter.accept_inbound(p_a, 1, &fake_small_long_hdr));
    assert!(filter.accept_inbound(p_a, 1, &valid_quic_initial));
    filter.commit_authenticated_epoch(p_a, 1, true);
    assert!(filter.accept_inbound(p_a, 1, &short_1rtt));

    let dual_sock = VibeHybridUdpSocket::bind_hybrid("0.0.0.0:0".parse().unwrap(), 2).unwrap();
    assert!(dual_sock.os_local_addr().port() > 0);
    let new_local = dual_sock.rebind_physical_sockets().unwrap();
    assert_eq!(dual_sock.physical_rebind_count(), 1);
    assert!(new_local.port() > 0);

    let (k, m) = (70usize, 4usize);
    let orig: Vec<Bytes> = (0..k)
        .map(|i| Bytes::from(vec![(i as u8).wrapping_mul(7) ^ 0x5A; 96]))
        .collect();
    let orig_refs: Vec<&[u8]> = orig.iter().map(Bytes::as_ref).collect();
    let mut par = vec![Vec::new(); m];
    encode_systematic_parity(&orig_refs, &mut par);

    let mut zero_loss_in: Vec<Option<Bytes>> = orig.iter().cloned().map(Some).collect();
    let ptr0_before = zero_loss_in[0].as_ref().unwrap().as_ptr();
    reconstruct_systematic_bytes(&mut zero_loss_in, k).unwrap();
    assert_eq!(zero_loss_in[0].as_ref().unwrap().as_ptr(), ptr0_before);

    let mut lossy_in: Vec<Option<Bytes>> = orig.iter().cloned().map(Some).collect();
    for p in par {
        lossy_in.push(Some(Bytes::from(p)));
    }
    lossy_in[0] = None;
    lossy_in[33] = None;
    lossy_in[64] = None;
    lossy_in[69] = None;
    reconstruct_systematic_bytes(&mut lossy_in, k).unwrap();
    for i in 0..k {
        assert_eq!(lossy_in[i].as_ref().unwrap(), &orig[i]);
    }

    let mut lru1 = CursorShapeLruTracker::with_max_bytes(4096);
    let mut lru2 = CursorLruByteTracker::with_max_bytes(4096);
    assert!(!lru1.record_cursor(0xAA, 16, 16).0 && lru1.record_cursor(0xAA, 16, 16).0);
    assert!(!lru2.record_cursor(0xAA, 16, 16).0 && lru2.record_cursor(0xAA, 16, 16).0);
    assert_eq!(lru1.used_bytes(), lru2.used_bytes());
}
