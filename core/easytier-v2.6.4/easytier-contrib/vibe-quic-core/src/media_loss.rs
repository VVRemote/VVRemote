//! Passive pre-FEC media datagram gaps, independent of video frame IDs,
//! QUIC reliable streams and the congestion controller's drain schedule.
use crate::client::VibeQuicClient;
use crate::seq_arith::seq_gt_u32;
use std::sync::atomic::Ordering;

const BUCKET_US: u64 = 250_000;
const N: usize = 8;
const STALE_US: u64 = BUCKET_US * N as u64;

#[derive(Clone, Copy, Debug, Default)]
struct Bucket {
    tick: u64,
    first: u32,
    expected: u32,
    received: u32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct MediaLoss {
    latest: Option<(u32, u64)>,
    bins: [Bucket; N],
}

impl MediaLoss {
    pub(crate) const fn new() -> Self {
        Self {
            latest: None,
            bins: [Bucket {
                tick: 0,
                first: 0,
                expected: 0,
                received: 0,
            }; N],
        }
    }

    // The transport tracker has already removed duplicates. Only a late
    // arrival needs a search, and may heal only its own bucket.
    #[inline]
    pub(crate) fn arrival(&mut self, seq: u32, now: u64) {
        let tick = now / BUCKET_US;
        let mut first = seq;
        if let Some((max, at)) = self.latest {
            if now < at || now - at >= STALE_US {
                *self = Self::new();
            } else if seq_gt_u32(seq, max) {
                first = max.wrapping_add(1);
            } else {
                for b in &mut self.bins {
                    if seq.wrapping_sub(b.first) < b.expected && b.received < b.expected {
                        b.received += 1;
                        break;
                    }
                }
                return;
            }
        }
        let b = &mut self.bins[tick as usize % N];
        if b.expected == 0 || b.tick != tick {
            *b = Bucket {
                tick,
                first,
                ..Bucket::default()
            };
        }
        b.expected = b.expected.saturating_add(seq.wrapping_sub(first) + 1);
        b.received = b.received.saturating_add(1);
        self.latest = Some((seq, now));
    }

    fn snapshot(&self, now: u64) -> i64 {
        let tick = now / BUCKET_US;
        let mut received = 0u64;
        let mut total = 0u64;
        for b in &self.bins {
            if tick.wrapping_sub(b.tick) < N as u64 {
                total += u64::from(b.expected);
                received += u64::from(b.received);
            }
        }
        if total < 2 || total > i32::MAX as u64 || total < received {
            return -1;
        }
        (((total - received) << 32) | total) as i64
    }
}

impl VibeQuicClient {
    /// High word: missing sequence positions. Low word: expected datagrams.
    /// Return -1 if no recent interval exists, including all-reliable video.
    pub fn media_loss_window(&self) -> i64 {
        if self.performance_plan.load(Ordering::Acquire) == 0
            || self.connection.close_reason().is_some()
        {
            return -1;
        }
        self.tw_arrival_tracker
            .lock()
            .unwrap()
            .loss
            .snapshot(self.boot_mono.elapsed().as_micros() as u64)
    }
}

#[cfg(test)]
mod tests {
    use crate::tw_arrival_tracker::TwSeqArrivalTracker;

    #[test]
    fn lost_datagrams_are_not_lost_frames_or_feedback_drains() {
        let mut tw = TwSeqArrivalTracker::new();
        assert_eq!(tw.loss.snapshot(0), -1);
        let mut seq = u32::MAX - 18;
        for i in 0..10_000u64 {
            if i != 52 {
                tw.record_arrival(seq, i * 100, i * 100, 1176);
            }
            if i % 17 == 0 {
                tw.drain_window_snapshot(5);
            }
            seq = seq.wrapping_add(1);
        }
        assert_eq!(tw.loss.snapshot(1_000_000), (1i64 << 32) | 10_000);
        assert_eq!(tw.loss.snapshot(3_000_000), -1);
        tw.record_arrival(seq.wrapping_add(1000), 3_100_000, 3_100_000, 64);
        assert_eq!(tw.loss.snapshot(3_100_000), -1);
    }

    #[test]
    fn reordering_heals_only_the_original_bucket_and_resets_on_path_change() {
        let mut tw = TwSeqArrivalTracker::new();
        for (seq, time) in [(7, 1), (10, 2), (12, 300_000), (12, 300_001), (8, 300_002)] {
            tw.record_arrival(seq, time, time, 128);
        }
        assert_eq!(tw.loss.snapshot(300_003), (2i64 << 32) | 6);
        tw.record_arrival(9, 5, 300_004, 128);
        assert_eq!(tw.loss.snapshot(300_005), (1i64 << 32) | 6);
        assert_eq!(tw.loss.snapshot(2_000_000), (1i64 << 32) | 2);
        tw.record_arrival(11, 9, 2_000_010, 128);
        assert_eq!(tw.loss.snapshot(2_000_011), 2);
        tw.reset_media_stats();
        assert_eq!(tw.loss.snapshot(2_000_012), -1);
    }
}
