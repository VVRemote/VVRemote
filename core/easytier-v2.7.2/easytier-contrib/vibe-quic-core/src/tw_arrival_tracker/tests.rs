use super::*;
use crate::protocol::TransportFeedbackPacket;
use crate::reassembler::{REPAIR_FEEDBACK_RETRY_INTERVAL, VideoFrameReassembler};
use std::sync::Mutex;
use std::time::Instant;

fn feed(t: &mut TwSeqArrivalTracker, ids: impl IntoIterator<Item = u32>) {
    for id in ids {
        let us = t.unique_datagrams + 1;
        t.record_arrival(id, us, us, if id % 3 == 0 { 120 } else { 1144 });
    }
}

#[test]
fn a_late_packet_repairs_only_its_own_undrained_gap() {
    let mut t = TwSeqArrivalTracker::new();
    feed(&mut t, [100]);
    feed(&mut t, 102..=109);
    feed(&mut t, [101, 101]); // exactly eight behind, plus a duplicate
    let (received, lost, _) = t.drain_window_snapshot(0);
    assert_eq!((received, lost), (10, 0));
    feed(&mut t, 111..=118);
    assert_eq!(t.drain_window_snapshot(0).1, 1);
    feed(&mut t, 120..=127);
    feed(&mut t, [110, 99]); // already reported and before the first observation
    assert_eq!(t.drain_window_snapshot(0).1, 1);
    assert_eq!(t.drain_window_snapshot(0).1, 0);
}

#[test]
fn big_advances_count_real_holes_once_without_charging_prehistory() {
    for first in [100u32, u32::MAX - 110] {
        for delta in [119u32, 120, 121, 126, 127, 128, 129, 130, 100_000] {
            let mut t = TwSeqArrivalTracker::new();
            let last = first.wrapping_add(delta);
            feed(&mut t, [first, last]);
            let missing = (delta - 1).min(128) as u16;
            assert_eq!(t.drain_window_snapshot(0).1, missing - 7);
            // Fill the reorder tail before it matures. The expired holes
            // reported above cannot be charged again on the next big jump.
            feed(&mut t, (1..8).map(|k| last.wrapping_sub(k)));
            feed(&mut t, [last.wrapping_add(128)]);
            assert_eq!(t.drain_window_snapshot(0).1, 120);
            feed(&mut t, (129..=135).map(|k| last.wrapping_add(k)));
            assert_eq!(t.drain_window_snapshot(0).1, 7);
        }
    }
    let mut t = TwSeqArrivalTracker::new();
    feed(&mut t, [100, 103, 230]); // 101 and 102 fall out on the 127-slot shift
    assert_eq!(t.drain_window_snapshot(0).1, 121);
}

#[test]
fn timer_repair_drains_once_and_preserves_newest_samples_in_multitrack_mtu() {
    let mut reasm = VideoFrameReassembler::new();
    let tracker = Mutex::new(TwSeqArrivalTracker::new());
    let now = Instant::now();
    let mtu = 300;
    feed(&mut tracker.lock().unwrap(), (1..=60).filter(|&id| id != 6));
    for track in [0, 1] {
        reasm.track_gates.entry(track).or_default().trigger_repair();
    }
    let first = reasm
        .take_repair_with_arrivals_at(|| 1, now, &tracker, mtu)
        .unwrap();
    let wire = first.encode_bounded(mtu);
    assert!(wire.len() <= mtu);
    let first = TransportFeedbackPacket::decode(wire).unwrap();
    assert!(first.requests_ltr_repair());
    assert_eq!(first.extra_track_blocks.len(), 1);
    assert_eq!(
        (first.received_packets_window, first.lost_packets_window),
        (59, 1)
    );
    assert_eq!(first.samples.len(), 12);
    assert_eq!(
        (first.samples[0].tw_seq, first.samples[11].tw_seq),
        (49, 60)
    );

    feed(&mut tracker.lock().unwrap(), [61]);
    assert!(
        reasm
            .take_repair_with_arrivals_at(|| unreachable!(), now, &tracker, mtu)
            .is_none()
    );
    let next = reasm
        .take_repair_with_arrivals_at(|| 2, now + REPAIR_FEEDBACK_RETRY_INTERVAL, &tracker, mtu)
        .unwrap();
    assert_eq!(
        (next.received_packets_window, next.lost_packets_window),
        (1, 0)
    );
    assert_eq!(next.samples[0].tw_seq, 61);
    assert_eq!(
        tracker.lock().unwrap().drain_window_snapshot(12),
        (0, 0, vec![])
    );
}

#[test]
fn reset_clears_pre_migration_loss_and_handles_post_reset_stragglers() {
    let mut t = TwSeqArrivalTracker::new();
    assert!(!t.has_observed_media());

    // Pre-migration arrivals with both matured and unmatured gaps plus evicted gaps.
    feed(&mut t, [100, 120, 260, 265]);
    assert!(t.has_observed_media());
    // reset_media_stats preserves observed-media flag even though unique_datagrams resets to 0.
    t.reset_media_stats();
    assert!(t.has_observed_media());

    // Full reset clears all pre-migration loss, pending counts, samples, and observed flag.
    t.reset();
    assert!(!t.has_observed_media());
    assert_eq!(t.pending_received_count(), 0);
    assert_eq!(t.drain_window_snapshot(16), (0, 0, vec![]));

    // New-path packets followed by an old-path straggler (within 128 and beyond 128) must not
    // underflow or fabricate loss.
    feed(&mut t, [500, 501, 502, 495, 300]);
    let (recv, lost, samples) = t.drain_window_snapshot(16);
    assert_eq!(recv, 4); // 500, 501, 502, 495 (300 is beyond_window)
    assert_eq!(lost, 0);
    assert_eq!(samples.len(), 4);
}

#[test]
fn timer_expiry_and_stream_ingest_repair_paths_drain_loss_telemetry_within_mtu() {
    use crate::dgram_video::VideoStreamFrameHeader;
    use crate::protocol::{VIDEO_FLAG_END_OF_FRAME, VIDEO_FLAG_KEYFRAME};
    use bytes::Bytes;
    use std::time::Duration;

    let stream_hdr = |frame_id: u32, flags: u8| VideoStreamFrameHeader {
        track_id: 0,
        frame_id,
        flags,
        epoch_and_ltr: 0,
        payload_len: 4,
        reserved: 0,
        send_ts_us: 1_000,
    };

    // 1. Timer-driven repair path: reorder hold expiry (`flush_expired_holds_at`)
    let mut reasm_timer = VideoFrameReassembler::new();
    let tracker_timer = Mutex::new(TwSeqArrivalTracker::new());
    let t0 = Instant::now();
    assert_eq!(
        reasm_timer
            .ingest_assembled_stream_frame_at(
                stream_hdr(0, VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_END_OF_FRAME),
                Vec::new(),
                Bytes::from_static(b"idr0"),
                t0,
            )
            .len(),
        1
    );
    // Out-of-order P-frame (skipping frame_id=1) is held in the reorder gate.
    assert!(
        reasm_timer
            .ingest_assembled_stream_frame_at(
                stream_hdr(2, VIDEO_FLAG_END_OF_FRAME),
                Vec::new(),
                Bytes::from_static(b"pf02"),
                t0,
            )
            .is_empty()
    );
    assert!(reasm_timer.next_hold_expiry().is_some());
    // Record arrivals with a matured loss gap (missing seq 5 and 6).
    feed(
        &mut tracker_timer.lock().unwrap(),
        (1..=40).filter(|&id| id != 5 && id != 6),
    );
    let t_exp = t0 + Duration::from_millis(20);
    reasm_timer.flush_expired_holds_at(t_exp);
    assert!(reasm_timer.needs_ltr_repair(0));

    let single_mtu = TransportFeedbackPacket::MAX_SAFE_FEEDBACK_BYTES;
    let timer_fb = reasm_timer
        .take_repair_with_arrivals_at(|| 10, t_exp, &tracker_timer, single_mtu)
        .expect("timer expiry must emit repair feedback");
    let timer_wire = timer_fb.encode_bounded(single_mtu);
    assert!(timer_wire.len() <= single_mtu);
    let timer_dec = TransportFeedbackPacket::decode(timer_wire).unwrap();
    assert!(timer_dec.requests_ltr_repair());
    assert_eq!(timer_dec.received_packets_window, 38);
    assert_eq!(timer_dec.lost_packets_window, 2);
    assert_eq!(timer_dec.samples.len(), 38);

    // 2. Stream-driven repair path: `ingest_assembled_stream_frame_at` overflowing reorder hold
    let mut reasm_stream = VideoFrameReassembler::new();
    let tracker_stream = Mutex::new(TwSeqArrivalTracker::new());
    assert_eq!(
        reasm_stream
            .ingest_assembled_stream_frame_at(
                stream_hdr(0, VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_END_OF_FRAME),
                Vec::new(),
                Bytes::from_static(b"idr0"),
                t0,
            )
            .len(),
        1
    );
    feed(
        &mut tracker_stream.lock().unwrap(),
        (1..=35).filter(|&id| id != 4),
    );
    // Skipping frame_id=1 and pushing MAX_REORDER_HOLD_FRAMES + 1 consecutive P-frames
    // overflows the hold ring and triggers repair directly on the stream ingestion path.
    for fid in 2..=(crate::reassembler::MAX_REORDER_HOLD_FRAMES as u32 + 2) {
        assert!(
            reasm_stream
                .ingest_assembled_stream_frame_at(
                    stream_hdr(fid, VIDEO_FLAG_END_OF_FRAME),
                    Vec::new(),
                    Bytes::from_static(b"pfrm"),
                    t0,
                )
                .is_empty()
        );
    }
    assert!(reasm_stream.needs_ltr_repair(0));

    let tight_mtu = 300;
    let stream_fb = reasm_stream
        .take_repair_with_arrivals_at(|| 11, t0, &tracker_stream, tight_mtu)
        .expect("stream-driven overflow must emit repair feedback");
    let stream_wire = stream_fb.encode_bounded(tight_mtu);
    assert!(stream_wire.len() <= tight_mtu);
    let stream_dec = TransportFeedbackPacket::decode(stream_wire).unwrap();
    assert!(stream_dec.requests_ltr_repair());
    assert_eq!(stream_dec.received_packets_window, 34);
    assert_eq!(stream_dec.lost_packets_window, 1);
    assert_eq!(
        stream_dec.samples.len(),
        VspMtuPolicy::compute_feedback_sample_cap(1, tight_mtu)
    );
}
