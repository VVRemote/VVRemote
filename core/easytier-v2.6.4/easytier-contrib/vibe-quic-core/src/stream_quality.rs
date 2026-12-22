//! Session-local stream notices. Count compressed pictures at dequeue, before
//! intentional render coalescing. No probes, timers, or wire-format changes.
use crate::seq_arith::seq_gt_u32;
use std::sync::atomic::Ordering::Acquire;
use std::time::{Duration, Instant};

const NETWORK: i32 = 1;
const DELIVERY: i32 = 2;
const DECODER: i32 = 3;

#[derive(Default)]
struct Window {
    frames: u32,
    missing: u64,
    queue_us: u64,
    decode_us: u64,
    decoded: u32,
}

#[derive(Default)]
pub(crate) struct StreamQuality {
    previous: Option<(u8, u32)>,
    path: Option<u64>,
    last: Option<Instant>,
    baseline_us: u32,
    window: Window,
    bad: u8,
    good: u8,
    reason: i32,
    shown: Option<Instant>,
    active: i32,
}

impl StreamQuality {
    pub(crate) fn received(&mut self, epoch: u8, id: u32, queued: Instant, now: Instant) {
        if let Some((prev_epoch, prev)) = self.previous {
            if epoch != prev_epoch {
                *self = Self::default();
            } else if seq_gt_u32(id, prev) {
                self.window.missing += u64::from(id.wrapping_sub(prev) - 1);
            } else {
                return;
            }
        }
        self.previous = Some((epoch, id));
        self.window.frames += 1;
        self.window.queue_us += now
            .saturating_duration_since(queued)
            .as_micros()
            .min(1_000_000) as u64;
    }

    pub(crate) fn decoded(&mut self, epoch: u8, us: u32) {
        if us > 0 && self.previous.is_some_and(|(e, _)| e == epoch) {
            self.window.decoded += 1;
            self.window.decode_us += u64::from(us);
        }
    }

    fn sample(&mut self, now: Instant, path: u64, fps_x100: u32, timing: i64, loss: i64) -> i32 {
        let elapsed = self.last.map(|t| now.saturating_duration_since(t));
        if self.path != Some(path) || elapsed.is_some_and(|dt| dt > Duration::from_millis(2500)) {
            // Warm up after launch, handover or a suspended foreground.
            *self = Self {
                path: Some(path),
                last: Some(now),
                ..Default::default()
            };
            return 0;
        }
        if elapsed.is_some_and(|dt| dt < Duration::from_millis(850)) {
            return self.active;
        }
        self.last = Some(now);
        let window = std::mem::take(&mut self.window);
        let frames = u64::from(window.frames);
        let missing = window.missing;
        let period = 100_000_000 / u64::from(fps_x100.clamp(1500, 24000));
        let rtt = if timing > 0 { (timing >> 32) as u32 } else { 0 };
        let jitter = if timing > 0 { timing as u32 } else { u32::MAX };
        let inflated =
            self.baseline_us > 0 && rtt > self.baseline_us + (self.baseline_us / 2).max(8_000);
        let lost = (loss as u64) >> 32;
        let total = u64::from(loss as u32);
        let lossy = loss >= 0 && total >= 64 && lost >= 2 && lost * 100 >= total;
        let gaps = frames >= 4 && missing >= 3 && missing * 100 >= (frames + missing) * 5;
        let decoder_slow =
            window.decoded >= 4 && window.decode_us >= u64::from(window.decoded) * period * 3 / 2;
        let queued = frames >= 4 && window.queue_us > frames * period;
        let reason = if !gaps {
            0
        } else if decoder_slow || queued {
            DECODER
        } else if lossy || inflated || (8_000..u32::MAX).contains(&jitter) {
            NETWORK
        } else {
            // Large reliable frames have no datagram loss sample. A sequence
            // gap alone does not identify the network as its cause.
            DELIVERY
        };
        if rtt > 0 && frames >= 4 && !gaps {
            self.baseline_us = if self.baseline_us == 0 {
                rtt
            } else {
                self.baseline_us.saturating_add(1_000).min(rtt)
            };
        }
        if reason == 0 {
            self.bad = 0;
            self.good = self.good.saturating_add(1);
            if self.good >= 2 {
                self.active = 0;
            }
        } else {
            self.good = 0;
            self.bad = self.bad.saturating_add(1);
            if self.bad == 2
                && self
                    .shown
                    .is_none_or(|t| now.duration_since(t) >= Duration::from_secs(60))
            {
                self.active = if reason == self.reason {
                    reason
                } else {
                    DELIVERY
                };
                self.shown = Some(now);
            }
        }
        self.reason = reason;
        if self
            .shown
            .is_some_and(|t| now.duration_since(t) >= Duration::from_secs(6))
        {
            self.active = 0;
        }
        self.active
    }
}

/// Call at most once per second while streaming. Values match the desktop C
/// header and the Android warning presenter. A missing client is silent.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_stream_quality(handle: u64) -> i32 {
    crate::ffi_catch!(0, || {
        let Some(c) = crate::get_client(handle) else {
            return 0;
        };
        let timing = c.network_timing_us();
        let loss = c.media_loss_window();
        let path = c.last_path_generation.load(Acquire);
        let limits = &c.video_limits;
        let fps = limits.fps_x100.load(Acquire);
        let mut playback = limits.playback.lock().unwrap();
        playback
            .quality
            .sample(Instant::now(), path, fps, timing, loss)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tick(
        q: &mut StreamQuality,
        time: Instant,
        gaps: u64,
        rtt_us: i64,
        loss: i64,
        decode_us: u64,
    ) -> i32 {
        q.window = Window {
            frames: 80,
            missing: gaps,
            decoded: 80,
            decode_us: 80 * decode_us,
            queue_us: 0,
        };
        q.sample(time, 0, 14400, (rtt_us << 32) | i64::from(u32::MAX), loss)
    }

    #[test]
    fn separates_media_gaps_network_delay_and_slow_decoding() {
        let t = Instant::now();
        let sec = Duration::from_secs(1);
        for (rtt, loss, decode, expected) in [
            (9_000, 1000, 700, DELIVERY),
            (9_000, -1, 700, DELIVERY),
            (25_000, 1000, 700, NETWORK),
            (9_000, (12 << 32) | 1000, 700, NETWORK),
            (9_000, 1000, 15_000, DECODER),
        ] {
            let mut q = StreamQuality::default();
            assert_eq!(tick(&mut q, t, 0, 9000, 0, 700), 0);
            assert_eq!(tick(&mut q, t + sec, 0, 9000, 0, 700), 0);
            assert_eq!(tick(&mut q, t + sec * 2, 12, rtt, loss, decode), 0);
            assert_eq!(tick(&mut q, t + sec * 3, 10, rtt, loss, decode), expected);
            assert_eq!(tick(&mut q, t + sec * 4, 0, 9000, 0, 700), expected);
            assert_eq!(tick(&mut q, t + sec * 5, 0, 9000, 0, 700), 0);
            for i in 6..12 {
                assert_eq!(tick(&mut q, t + sec * i, 15, rtt, loss, decode), 0);
            }
        }
    }
    #[test]
    fn sustained_gap_appears_once_then_expires_even_if_congestion_persists() {
        let t = Instant::now();
        let mut q = StreamQuality::default();
        for i in 0..=85 {
            let actual = tick(&mut q, t + Duration::from_secs(i), 15, 9_000, -1, 400);
            assert_eq!(actual, if (2..8).contains(&i) { DELIVERY } else { 0 });
        }
        assert_eq!(q.sample(t + Duration::from_secs(86), 1, 14400, -1, -1), 0);
    }
    #[test]
    fn idle_steady_motion_isolated_gaps_and_sequence_wrap_are_silent() {
        let mut q = StreamQuality::default();
        let now = Instant::now();
        for id in [u32::MAX - 1, u32::MAX, 0, 1, 1, 0, 2] {
            q.received(1, id, now, now);
        }
        assert_eq!((q.window.frames, q.window.missing), (5, 0));
        q.received(1, 18, now, now);
        assert_eq!(q.window.missing, 15);
        q.received(2, 39, now, now);
        assert_eq!((q.window.frames, q.window.missing), (1, 0));
        for i in 0..=5 {
            assert_eq!(
                tick(
                    &mut q,
                    now + Duration::from_secs(i),
                    if i == 3 { 20 } else { 0 },
                    120_000,
                    (20 << 32) | 100,
                    400
                ),
                0
            );
        }
        for i in 6..10 {
            assert_eq!(q.sample(now + Duration::from_secs(i), 0, 14400, -1, -1), 0);
        }
    }
}
