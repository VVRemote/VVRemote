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
