//! One freshness contract for the Rust, desktop C and Android JNI consumers.
//! Only uncompressed pictures may be replaced arbitrarily. The ready queue
//! contains *compressed* access units and therefore trims at an IDR or asks
//! for repair rather than feeding an orphan prediction to the decoder.
use crate::client::{DEFAULT_CLIENT_REASSEMBLED_QUEUE_CAP, VibeQuicClient};
use crate::protocol::VIDEO_FLAG_KEYFRAME;
use crate::reassembler::{ReassembledVideoFrame, VideoFrameReassembler};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::*};
use std::time::{Duration, Instant};

type Queue = VecDeque<ReassembledVideoFrame>;

pub(crate) struct QueueLimits {
    pub cap: AtomicUsize,
    pub depth: AtomicUsize,
    pub burst: AtomicUsize,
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
            burst: AtomicUsize::new(0),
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

    fn stale(&self, q: &Queue, now: Instant) -> bool {
        q.len() > self.cap.load(Acquire).max(self.burst.load(Acquire))
            || q.front()
                .and_then(|f| f.queued_at)
                .is_some_and(|start| now.saturating_duration_since(start) >= self.lifetime())
    }

    pub fn enforce(&self, q: &mut Queue, reasm: &mut VideoFrameReassembler, now: Instant) -> bool {
        let mut repair = false;
        while self.stale(q, now) {
            let Some(front) = q.front() else { break };
            let track = front.track_id;
            if let Some(start) = front.queued_at {
                self.max_age_us.fetch_max(age_us(now, start), Relaxed);
            }
            let limit = self.lifetime();
            // A fresh IDR makes every older picture on *this* track
            // dispensable. An LTR repair can still reference a dropped slot.
            let anchor = q.iter().enumerate().rev().find_map(|(index, f)| {
                (index != 0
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
            if anchor.is_none() {
                repair = true;
                self.repairs.fetch_add(1, Relaxed);
            }
            self.skipped.fetch_add((before - q.len()) as u64, Relaxed);
        }
        if q.len() <= self.cap.load(Relaxed) { self.burst.store(0, Release); }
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
        if q.len() <= self.video_limits.cap.load(Relaxed) { self.video_limits.burst.store(0, Release); }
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
