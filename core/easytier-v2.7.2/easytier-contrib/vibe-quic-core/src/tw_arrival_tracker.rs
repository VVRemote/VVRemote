//! Audio and video share one `MediaSequence`. Track actual holes separately
//! from duplicate history so an old packet cannot heal another window's loss.

use crate::net_policy::VspMtuPolicy;
use crate::protocol::PacketArrivalSample;
use crate::seq_arith::seq_gt_u32;

const REORDER_HORIZON_PACKETS: u32 = 8;
const REORDER_MASK: u128 = (1 << REORDER_HORIZON_PACKETS) - 1;
const RING_CAP: usize = VspMtuPolicy::MAX_FEEDBACK_SAMPLES;

#[cfg(test)]
mod tests;

#[derive(Debug, Clone)]
pub struct TwSeqArrivalTracker {
    pub(crate) jitter: crate::media_timing::MediaJitter,
    pub(crate) loss: crate::media_loss::MediaLoss,
    max_tw_seq: Option<u32>,
    pub(crate) unique_datagrams: u64,
    pub(crate) reordered: u64,
    pub(crate) duplicates: u64,
    pub(crate) beyond_window: u64,
    pub(crate) max_back: u32,
    /// Bit `0` = `max_tw_seq`, bit `k` = `max_tw_seq.wrapping_sub(k)` (`0 <= k < 128`).
    seen_bitmap_128: u128,
    /// Same indexing as seen_bitmap_128, only positions skipped since the first arrival.
    unreported_gaps: u128,
    pending_received: u16,
    evicted_gaps: u16,
    samples_ring: [PacketArrivalSample; RING_CAP],
    ring_head: usize,
    ring_len: usize,
}

impl Default for TwSeqArrivalTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl TwSeqArrivalTracker {
    pub const fn new() -> Self {
        Self {
            jitter: crate::media_timing::MediaJitter::new(),
            loss: crate::media_loss::MediaLoss::new(),
            max_tw_seq: None,
            unique_datagrams: 0,
            reordered: 0,
            duplicates: 0,
            beyond_window: 0,
            max_back: 0,
            seen_bitmap_128: 0,
            unreported_gaps: 0,
            pending_received: 0,
            evicted_gaps: 0,
            samples_ring: [PacketArrivalSample {
                tw_seq: 0,
                send_ts_us: 0,
                recv_ts_us: 0,
                wire_bytes: 0,
            }; RING_CAP],
            ring_head: 0,
            ring_len: 0,
        }
    }

    /// Resets sequence loss accounting across major session resets while keeping zero allocations.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub(crate) fn reset_media_stats(&mut self) {
        self.jitter = Default::default();
        self.loss = Default::default();
        self.unique_datagrams = 0;
        self.reordered = 0;
        self.duplicates = 0;
        self.beyond_window = 0;
        self.max_back = 0;
    }

    /// Records an audio frame or video shard in constant time without allocation.
    #[inline]
    pub fn record_arrival(
        &mut self,
        tw_seq: u32,
        send_ts_us: u64,
        recv_ts_us: u64,
        wire_bytes: usize,
    ) {
        let is_new_packet = match self.max_tw_seq {
            None => {
                self.max_tw_seq = Some(tw_seq);
                self.seen_bitmap_128 = 1u128;
                true
            }
            Some(cur_max) if seq_gt_u32(tw_seq, cur_max) => {
                let delta = tw_seq.wrapping_sub(cur_max);
                // Count holes shifted out of history before advancing the window.
                let evicted = if delta == 1 {
                    let old = (self.unreported_gaps >> 127) as u16;
                    self.seen_bitmap_128 = (self.seen_bitmap_128 << 1) | 1;
                    self.unreported_gaps <<= 1;
                    old
                } else if delta >= 128 {
                    // Retain the nearest 127 gaps and cap each jump at 128
                    // new losses, including the one just beyond the bitmap.
                    let old = self.unreported_gaps.count_ones() as u16;
                    self.seen_bitmap_128 = 1u128;
                    self.unreported_gaps = !1u128;
                    old + (delta > 128) as u16
                } else {
                    let old = (self.unreported_gaps >> (128 - delta)).count_ones() as u16;
                    self.seen_bitmap_128 = (self.seen_bitmap_128 << delta) | 1u128;
                    self.unreported_gaps = (self.unreported_gaps << delta) | ((1u128 << delta) - 2);
                    old
                };
                self.evicted_gaps = self.evicted_gaps.saturating_add(evicted);
                self.max_tw_seq = Some(tw_seq);
                true
            }
            Some(cur_max) => {
                let back = cur_max.wrapping_sub(tw_seq);
                if back < 128 {
                    let mask = 1u128 << back;
                    if (self.seen_bitmap_128 & mask) == 0 {
                        self.seen_bitmap_128 |= mask;
                        self.reordered = self.reordered.saturating_add(1);
                        self.max_back = self.max_back.max(back);
                        self.unreported_gaps &= !mask;
                        true
                    } else {
                        self.duplicates = self.duplicates.saturating_add(1);
                        false
                    }
                } else {
                    // No history at this distance: do not claim an exact duplicate.
                    self.beyond_window = self.beyond_window.saturating_add(1);
                    false
                }
            }
        };

        if !is_new_packet {
            return;
        }
        self.unique_datagrams = self.unique_datagrams.saturating_add(1);
        self.jitter.observe(tw_seq, send_ts_us, recv_ts_us);
        self.loss.arrival(tw_seq, recv_ts_us);
        self.pending_received = self.pending_received.saturating_add(1);
        let sample = PacketArrivalSample {
            tw_seq,
            send_ts_us,
            recv_ts_us,
            wire_bytes: wire_bytes.min(u16::MAX as usize) as u16,
        };
        if self.ring_len < RING_CAP {
            let idx = (self.ring_head + self.ring_len) % RING_CAP;
            self.samples_ring[idx] = sample;
            self.ring_len += 1;
        } else {
            self.samples_ring[self.ring_head] = sample;
            self.ring_head = (self.ring_head + 1) % RING_CAP;
        }
    }

    #[inline]
    pub fn pending_received_count(&self) -> u16 {
        self.pending_received
    }

    #[inline]
    pub fn has_observed_media(&self) -> bool {
        self.max_tw_seq.is_some()
    }

    /// Drains `(received_packets_window, lost_packets_window, bounded_samples)` up to `max_samples`.
    pub fn drain_window_snapshot(&mut self, max_samples: usize) -> (u16, u16, Vec<PacketArrivalSample>) {
        let recv = std::mem::replace(&mut self.pending_received, 0);
        let matured = (self.unreported_gaps & !REORDER_MASK).count_ones() as u16;
        let lost = std::mem::take(&mut self.evicted_gaps).saturating_add(matured);
        self.unreported_gaps &= REORDER_MASK;
        let take_n = self.ring_len.min(max_samples.min(RING_CAP));
        let skip = self.ring_len.saturating_sub(take_n);
        let mut out = Vec::with_capacity(take_n);
        for i in 0..take_n {
            let idx = (self.ring_head + skip + i) % RING_CAP;
            out.push(self.samples_ring[idx]);
        }
        self.ring_head = 0;
        self.ring_len = 0;
        (recv, lost, out)
    }
}

#[test]
fn observe_order_separately_from_gaps_and_handle_wraparound() {
    let mut t = TwSeqArrivalTracker::new();
    for (i, seq) in [u32::MAX-1, 1, u32::MAX, 0, 0, 2, 3u32.wrapping_sub(200)].into_iter().enumerate() {
        t.record_arrival(seq, 10 + i as u64, 20 + i as u64, 64);
    }
    assert_eq!((t.reordered, t.duplicates, t.beyond_window, t.max_back), (2, 1, 1, 2));
    t.reset_media_stats();
    assert_eq!((t.reordered, t.duplicates, t.beyond_window, t.max_back), (0, 0, 0, 0));
}
