//! Smoothed transport RTT and media interarrival jitter are separate values.
//! The latter compares time differences within each endpoint's clock, so a
//! clock offset between phones and hosts cannot distort the reading.
use crate::client::VibeQuicClient;
use crate::seq_arith::seq_gt_u32;
use std::sync::atomic::Ordering;

#[derive(Debug, Clone, Default)]
pub(crate) struct MediaJitter {
    last: Option<(u32, u64, u64)>,
    jitter_x16: Option<(u64, u64)>, // filtered value and timestamp of the last valid delta
}

impl MediaJitter {
    pub(crate) const fn new() -> Self {
        Self {
            last: None,
            jitter_x16: None,
        }
    }

    #[inline]
    pub(crate) fn observe(&mut self, seq: u32, tx: u64, rx: u64) {
        if let Some((previous, sent, received)) = self.last {
            if !seq_gt_u32(seq, previous) {
                return;
            }
            let dt_rx = rx.checked_sub(received);
            let dt_tx = tx.checked_sub(sent);
            if let (Some(r), Some(s)) = (dt_rx, dt_tx) {
                if r <= 1_000_000 && s <= 1_000_000 {
                    // RFC 3550-style 1/16 filter. Skip a sequence gap or a
                    // late datagram without changing the loss feedback.
                    if seq == previous.wrapping_add(1) {
                        let d = r.abs_diff(s);
                        let filtered = match self.jitter_x16 {
                            Some((j, at)) if rx - at <= 2_000_000 => j + d - ((j + 8) >> 4),
                            _ => d * 16,
                        };
                        self.jitter_x16 = Some((filtered, rx));
                    }
                } else {
                    self.jitter_x16 = None;
                }
            } else {
                self.jitter_x16 = None;
            }
        }
        self.last = Some((seq, tx, rx));
    }

    pub(crate) fn value(&self, now: u64) -> Option<u32> {
        let (j, at) = self.jitter_x16?;
        (now.checked_sub(at)? <= 2_000_000).then_some(((j + 8) >> 4) as u32)
    }
}

impl VibeQuicClient {
    /// High word is the current QUIC smoothed RTT in us, low word is the
    /// packet jitter in us (u32::MAX before two suitable media samples).
    /// No timestamps/probes are requested beyond normal media traffic.
    pub fn network_timing_us(&self) -> i64 {
        if self.performance_plan.load(Ordering::Acquire) == 0
            || self.connection.close_reason().is_some()
        {
            return -1;
        }
        let rtt = self.connection.rtt();
        if rtt.is_zero() {
            return -1;
        }
        let us = rtt.as_micros().clamp(1, i32::MAX as u128) as i64;
        let jitter = self
            .tw_arrival_tracker
            .lock()
            .unwrap()
            .jitter
            .value(self.boot_mono.elapsed().as_micros() as u64);
        (us << 32) | i64::from(jitter.unwrap_or(u32::MAX))
    }
}

#[cfg(test)]
mod tests {
    use super::MediaJitter;
    #[test]
    fn repeated_gaps_do_not_keep_an_old_measurement_alive() {
        let mut m = MediaJitter::new();
        m.observe(1, 0, 20);
        m.observe(2, 100, 220);
        for i in 1..=4 {
            m.observe(
                2 + i * 2,
                100 + i as u64 * 600_000,
                220 + i as u64 * 600_000,
            );
        }
        assert_eq!(m.value(2_400_220), None);
        m.observe(11, 2_400_200, 2_400_320);
        assert_eq!(m.value(2_400_320), Some(0));
    }

    #[test]
    fn packet_jitter_ignores_clock_origin_and_late_samples() {
        let mut m = MediaJitter::new();
        assert_eq!(m.value(0), None);
        m.observe(u32::MAX, 8_000_000, 101);
        assert_eq!(m.value(101), None);
        m.observe(0, 8_001_000, 1_401);
        assert_eq!(m.value(1_401), Some(300));
        m.observe(1, 8_002_000, 2_401);
        assert_eq!(m.value(2_401), Some(281));
        m.observe(1, 8_002_000, 8_401);
        m.observe(0, 8_001_000, 9_401);
        assert_eq!(m.value(10_000), Some(281));
        assert_eq!(m.value(3_000_000), None);
        m.observe(2, 11_002_000, 3_002_401);
        assert_eq!(m.value(3_002_401), None);
        m.observe(3, 11_003_000, 3_003_401);
        assert_eq!(m.value(3_003_401), Some(0));
        m.observe(7, 11_004_000, 3_004_501);
        assert_eq!(m.value(3_004_501), Some(0));
        m.observe(8, 12, 3_004_551);
        assert_eq!(m.value(3_004_551), None);
    }
}
