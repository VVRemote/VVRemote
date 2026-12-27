use super::enqueue_ready_and_broadcast_anchor;
use crate::client::DEFAULT_CLIENT_REASSEMBLED_QUEUE_CAP as CAP;
use crate::dgram_video::{MAX_STREAM_VIDEO_FRAME_BYTES, VideoStreamFrameHeader};
use crate::protocol::VIDEO_FLAG_KEYFRAME;
use crate::reassembler::{MAX_REORDER_HOLD_FRAMES, VideoFrameReassembler};
use crate::video_queue::QueueLimits;
use bytes::Bytes;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Instant;

// Keep the IDR queued, then let the missing predecessor release a full run.
// All synthetic packets share a reassembly time so no reorder timeout fires.
fn check_run(held: usize, cap: usize, bytes: usize, accepted: bool) {
    let mut gate = VideoFrameReassembler::new_for_client_queue();
    let limits = QueueLimits::default();
    limits.cap.store(cap, Relaxed);
    let queue = Mutex::new(VecDeque::new());
    let signal = Default::default();
    let (anchor, _) = tokio::sync::watch::channel(None);
    let at = Instant::now();
    let payload = Bytes::from(vec![0x41; bytes]);
    let last = 2 + held as u32;
    for id in [1].into_iter().chain(3..=last).chain([2]) {
        let frames = gate.ingest_assembled_stream_frame_at(
            VideoStreamFrameHeader {
                track_id: 0,
                flags: if id == 1 { VIDEO_FLAG_KEYFRAME } else { 0 },
                epoch_and_ltr: 0x10,
                reserved: 0,
                frame_id: id,
                payload_len: bytes as u32,
                send_ts_us: 0,
            },
            Vec::new(),
            payload.clone(),
            at,
        );
        if id == 2 {
            assert_eq!(frames.len(), held + 1);
        }
        enqueue_ready_and_broadcast_anchor(&mut gate, frames, &limits, &queue, &signal, &anchor);
    }
    let mut q = queue.lock().unwrap();
    if !accepted {
        assert!(q.is_empty() && gate.needs_ltr_repair(0));
        assert_eq!(limits.repairs.load(Relaxed), 1);
        return;
    }
    assert!(q.iter().map(|f| f.frame_id).eq(1..=last));
    assert_eq!(limits.skipped.load(Relaxed), 0);
    assert!(!gate.needs_ltr_repair(0));
    // An ordinary following picture may arrive before the decoder wakes.
    let mut next = q.back().unwrap().clone();
    next.frame_id += 1;
    limits.note_release(q.len(), 1);
    q.push_back(next);
    let head = q.front().unwrap().queued_at.unwrap();
    limits.rate(14_400);
    assert!(!limits.enforce(&mut q, &mut gate, head));
    assert_eq!(limits.depth.load(Relaxed), last as usize + 1);
    // Ready-queue age is never reset by a late predecessor.
    assert!(limits.enforce(&mut q, &mut gate, head + limits.lifetime()));
    assert!(q.is_empty() && gate.needs_ltr_repair(0));
    assert_eq!(limits.skipped.load(Relaxed), u64::from(last + 1));
}

#[test]
fn queued_reference_and_released_run_survive_together() {
    for held in [CAP - 2, CAP - 1, CAP, MAX_REORDER_HOLD_FRAMES] {
        check_run(held, CAP, 128, true);
    }
}

#[test]
fn reordered_predictions_respect_explicit_cap_and_memory_budget() {
    check_run(CAP - 1, 2, 128, false);
    check_run(
        MAX_REORDER_HOLD_FRAMES,
        CAP,
        MAX_STREAM_VIDEO_FRAME_BYTES as usize,
        false,
    );
}
