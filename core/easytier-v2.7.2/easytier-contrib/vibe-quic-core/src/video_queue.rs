//! One freshness contract for the Rust, desktop C and Android JNI consumers.
//! Only uncompressed pictures may be replaced arbitrarily. The ready queue
//! contains *compressed* access units and therefore trims at an IDR or asks
//! for repair rather than feeding an orphan prediction to the decoder.
use crate::client::{DEFAULT_CLIENT_REASSEMBLED_QUEUE_CAP, VibeQuicClient};
use crate::protocol::VIDEO_FLAG_KEYFRAME;
use crate::reassembler::{MAX_REORDER_HOLD_FRAMES, ReassembledVideoFrame, VideoFrameReassembler};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering::*};
use std::time::{Duration, Instant};

type Queue = VecDeque<ReassembledVideoFrame>;

// Moving held pictures into the ready queue must not increase its worst-case
// compressed payload budget (one predecessor and a full reorder window).
const MAX_READY_BYTES: usize =
    (MAX_REORDER_HOLD_FRAMES + 1) * crate::dgram_video::MAX_STREAM_VIDEO_FRAME_BYTES as usize;

// Maximum extra burst slots above DEFAULT_CLIENT_REASSEMBLED_QUEUE_CAP so a full
// reorder recovery batch (1 predecessor + MAX_REORDER_HOLD_FRAMES held frames)
// fits even when the ready queue is already at cap (9 + 33 = 42 frames).
const MAX_BURST_CREDIT: usize = MAX_REORDER_HOLD_FRAMES + 1;

pub(crate) struct QueueLimits {
    pub cap: AtomicUsize,
    pub depth: AtomicUsize,
    burst: [AtomicU8; 256],
    pub playback: std::sync::Mutex<crate::playback::Playback>,
    pub fps_x100: AtomicU32,
    pub received: AtomicU64,
    pub skipped: AtomicU64,
    pub repairs: AtomicU64,
    pub max_age_us: AtomicU32,
}

impl Default for QueueLimits {
    fn default() -> Self {
        Self {
            cap: AtomicUsize::new(DEFAULT_CLIENT_REASSEMBLED_QUEUE_CAP),
            depth: AtomicUsize::new(0),
            burst: [const { AtomicU8::new(0) }; 256],
            playback: Default::default(),
            fps_x100: AtomicU32::new(6000),
            received: AtomicU64::new(0),
            skipped: AtomicU64::new(0),
            repairs: AtomicU64::new(0),
            max_age_us: AtomicU32::new(0),
        }
    }
}

impl QueueLimits {
    pub fn rate(&self, fps_x100: u32) {
        self.fps_x100.store(fps_x100.clamp(1500, 24000), Release);
    }

    pub fn lifetime(&self) -> Duration {
        // Three frame periods, capped at 45 ms even at the lowest stream rate.
        let us = 300_000_000 / self.fps_x100.load(Acquire);
        Duration::from_micros(u64::from(us.min(45_000)))
    }

    // A single completed frame can unlock up to 32 held predictions (33 frames
    // including the predecessor). Size burst credit using queued depth when a
    // multi-frame batch arrives under the default cap, never extend lifetime,
    // and retire one extra slot on each decoder pull.
    pub(crate) fn note_release(&self, track: u8, queue: &Queue, released: usize) {
        let burst = &self.burst[usize::from(track)];
        let cap = self.cap.load(Acquire);
        if cap != DEFAULT_CLIENT_REASSEMBLED_QUEUE_CAP {
            burst.store(0, Relaxed);
            return;
        }
        let credit = usize::from(burst.load(Relaxed));
        if credit == 0 && released <= 1 {
            return;
        }
        let queued = queue.iter().filter(|f| f.track_id == track).count();
        let mut next = credit.min(queued);
        if released > 1 {
            let needed = (queued + released).saturating_sub(cap);
            next = (next + released - 1).max(needed).min(MAX_BURST_CREDIT);
        }
        if next != credit {
            burst.store(next as u8, Relaxed);
        }
    }

    fn stale_track(&self, q: &Queue, now: Instant) -> Option<u8> {
        let limit = self.lifetime();
        let cap = self.cap.load(Acquire);
        // Independent count and burst limits per track, but one compressed
        // payload budget for the whole connection. Walk the queue only once.
        let mut counts = [0u8; 256];
        let mut bytes = 0usize;
        for frame in q {
            let id = usize::from(frame.track_id);
            if counts[id] == 0
                && frame.queued_at.is_some_and(|at| now.saturating_duration_since(at) >= limit)
            {
                return Some(frame.track_id);
            }
            counts[id] += 1;
            bytes = bytes.saturating_add(frame.payload.len());
            let overflow = usize::from(counts[id]) > cap
                && (cap != DEFAULT_CLIENT_REASSEMBLED_QUEUE_CAP
                    || usize::from(counts[id]) > cap + usize::from(self.burst[id].load(Relaxed)));
            if overflow || bytes > MAX_READY_BYTES {
                return Some(frame.track_id);
            }
        }
        None
    }

    fn stale(&self, q: &Queue, now: Instant) -> bool {
        self.stale_track(q, now).is_some()
    }

    pub fn enforce(&self, q: &mut Queue, reasm: &mut VideoFrameReassembler, now: Instant) -> bool {
        let mut repair = false;
        while let Some(track) = self.stale_track(q, now) {
            let Some(first_idx) = q.iter().position(|f| f.track_id == track) else {
                break;
            };
            if let Some(start) = q[first_idx].queued_at {
                self.max_age_us.fetch_max(age_us(now, start), Relaxed);
            }
            let limit = self.lifetime();
            // A fresh IDR makes every older picture on *this* track
            // dispensable. An LTR repair can still reference a dropped slot.
            let anchor = q.iter().enumerate().rev().find_map(|(index, f)| {
                (index > first_idx
                    && f.track_id == track
                    && f.flags & VIDEO_FLAG_KEYFRAME != 0
                    && f.queued_at
                        .is_some_and(|time| now.saturating_duration_since(time) < limit))
                .then_some(index)
            });
            let before = q.len();
            let mut index = 0;
            q.retain(|f| {
                let discard = f.track_id == track && index < anchor.unwrap_or(before);
                index += 1;
                if discard && anchor.is_none() {
                    reasm.notify_queued_frame_dropped(f);
                }
                !discard
            });
            self.skipped.fetch_add((before - q.len()) as u64, Relaxed);
            let burst = &self.burst[usize::from(track)];
            if anchor.is_none() {
                burst.store(0, Relaxed);
                repair = true;
                self.repairs.fetch_add(1, Relaxed);
            } else {
                // Retire credit for the discarded prefix and protect only the
                // remaining fresh IDR chain. Recheck age and global bytes above.
                let remaining = q.iter().filter(|f| f.track_id == track).count();
                let cap = self.cap.load(Acquire);
                let credit = if cap == DEFAULT_CLIENT_REASSEMBLED_QUEUE_CAP {
                    remaining.saturating_sub(cap).min(MAX_BURST_CREDIT)
                } else {
                    0
                };
                burst.store(credit as u8, Relaxed);
            }
        }
        self.depth.store(q.len(), Release);
        repair
    }
}

pub(crate) fn age_us(now: Instant, since: Instant) -> u32 {
    now.saturating_duration_since(since)
        .as_micros()
        .min(u128::from(u32::MAX)) as u32
}

#[derive(Debug)]
pub struct RequiredVideoBuffer {
    pub bytes: usize,
    pub id: u32,
    pub flags: u8,
    pub slot: u8,
}

impl VibeQuicClient {
    pub(crate) fn configure_video_queue(&self, fps_x100: u32) {
        self.video_limits.rate(fps_x100);
        // Only a missing reference waits. A complete chain always passes
        // immediately. Keep one frame of actual wire reorder tolerance.
        let us = (100_000_000 / fps_x100.max(1)).clamp(4_000, 12_000);
        self.reassembler
            .lock()
            .unwrap()
            .set_reorder_hold_timeout(Duration::from_micros(u64::from(us)));
        self.rx_wakeup_notify.notify_one();
    }

    /// Leave a valid head in place on ENOSPC. No secondary packet copy.
    pub fn next_video(
        &self,
        capacity: usize,
    ) -> Result<Option<ReassembledVideoFrame>, RequiredVideoBuffer> {
        let mut q = self.received_reassembled_frames.lock().unwrap();
        if self.video_limits.stale(&q, Instant::now()) {
            // The receiver always takes the dependency gate before the queue.
            drop(q);
            let mut reasm = self.reassembler.lock().unwrap();
            q = self.received_reassembled_frames.lock().unwrap();
            if self
                .video_limits
                .enforce(&mut q, &mut reasm, Instant::now())
            {
                self.rx_wakeup_notify.notify_one();
            }
        }
        while q.front().is_some_and(|f| f.payload.is_empty()) {
            q.pop_front();
        }
        let Some(front) = q.front() else {
            return Ok(None);
        };
        if front.payload.len() > capacity {
            return Err(RequiredVideoBuffer {
                bytes: front.payload.len(),
                id: front.frame_id,
                flags: front.flags,
                slot: front.mark_slot,
            });
        }
        let frame = q.pop_front().unwrap();
        let burst = &self.video_limits.burst[usize::from(frame.track_id)];
        let credit = burst.load(Relaxed);
        if credit > 0 {
            burst.store(credit - 1, Relaxed);
        }
        let now = Instant::now();
        self.video_limits.depth.store(q.len(), Release);
        drop(q);
        if frame.track_id==0 { self.timing.on_pull(frame.media_epoch_low4,frame.frame_id); }
        if let Some(start) = frame.queued_at {
            self.video_limits
                .max_age_us
                .fetch_max(age_us(now, start), Relaxed);
            self.video_limits.playback.lock().unwrap().pull(
                frame.track_id,
                frame.media_epoch_low4,
                frame.frame_id,
                start,
                now,
            );
        }
        Ok(Some(frame))
    }
}
