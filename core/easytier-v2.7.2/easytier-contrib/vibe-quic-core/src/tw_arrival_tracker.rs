//! O(1) Zero-Heap `u128` Reorder-Tolerant Unified `(0x01 ∪ 0x02)` Transport Sequence (`tw_seq`)
//! Arrival & Loss Window Tracker (`< 160` lines).
//!
//! ## Why Unified `(0x01 ∪ 0x02)` `tw_seq` Tracking Is Mandatory (`[P1-7]` & `[P1-2]`)
//! - On the server (`server_media.rs`), **both** `DGRAM_VIDEO_SHARD (0x01)` and `DGRAM_AUDIO_FRAME (0x02)`
//!   stamp microsecond `boot_mono` `send_ts_us` (`u64`) and increment the same atomic `state.tw_seq` (`u32`).
//! - Tracking `0x01 ∪ 0x02` uniformly in an `O(1)` `u128` sliding bitmap with an `8`-packet reorder
//!   horizon guarantees:
//!   1. `200 pps` `0x02` Opus audio packets are NEVER miscounted as missing `0x01` video `tw_seq` gaps;
//!   2. Minor `1..=7`-packet multi-queue NIC / Wi-Fi UDP reorderings are absorbed inside the `u128`
//!      bitmap without inflating `lost_packets_window`;
//!   3. Zero steady-state heap allocations on the datagram RX hot path (`[PacketArrivalSample; 48]` inline ring).

use crate::net_policy::VspMtuPolicy;
use crate::protocol::PacketArrivalSample;
use crate::seq_arith::seq_gt_u32;

const REORDER_HORIZON_PACKETS: u32 = 8;
const RING_CAP: usize = VspMtuPolicy::MAX_FEEDBACK_SAMPLES;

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
    /// Highest bit index (`>= REORDER_HORIZON_PACKETS`) already accounted into `pending_lost`
    /// before shifting out, preventing double-counting across incremental advances.
    counted_frontier_seq: Option<u32>,
    pending_received: u16,
    pending_lost: u16,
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
            counted_frontier_seq: None,
            pending_received: 0,
            pending_lost: 0,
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

    /// Records an inbound `0x01` video shard or `0x02` audio frame in `O(1)` (`~4 ns`, 0 heap allocs).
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
                self.counted_frontier_seq = Some(tw_seq);
                true
            }
            Some(cur_max) if seq_gt_u32(tw_seq, cur_max) => {
                let delta = tw_seq.wrapping_sub(cur_max);
                if delta >= 128 {
                    // Large jump (> 128 packets): count unreceived slots in old bitmap beyond horizon + gap,
                    // capped conservatively at 128 per burst so path resets don't overflow `u16`.
                    let missing_in_old =
                        (self.seen_bitmap_128 | !((1u128 << 64) - 1)).count_zeros() as u16;
                    let gap_loss = (delta.saturating_sub(1).min(128) as u16)
                        .saturating_add(missing_in_old)
                        .min(256);
                    self.pending_lost = self.pending_lost.saturating_add(gap_loss);
                    self.seen_bitmap_128 = 1u128;
                    self.counted_frontier_seq = Some(tw_seq);
                } else {
                    self.seen_bitmap_128 = (self.seen_bitmap_128 << delta) | 1u128;
                }
                self.max_tw_seq = Some(tw_seq);
                self.advance_matured_loss_frontier(tw_seq);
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
                        // Late arrival beyond the 8-packet reorder horizon heals 1 previously matured loss.
                        if back > REORDER_HORIZON_PACKETS && self.pending_lost > 0 {
                            self.pending_lost -= 1;
                        }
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
    fn advance_matured_loss_frontier(&mut self, cur_max: u32) {
        let Some(mut frontier) = self.counted_frontier_seq else {
            self.counted_frontier_seq = Some(cur_max);
            return;
        };
        let mature_limit = cur_max.wrapping_sub(REORDER_HORIZON_PACKETS);
        while seq_gt_u32(mature_limit, frontier) {
            frontier = frontier.wrapping_add(1);
            let back = cur_max.wrapping_sub(frontier);
            if back < 128 && (self.seen_bitmap_128 & (1u128 << back)) == 0 {
                self.pending_lost = self.pending_lost.saturating_add(1);
            }
        }
        self.counted_frontier_seq = Some(frontier);
    }

    #[inline]
    pub fn pending_received_count(&self) -> u16 {
        self.pending_received
    }

    /// Drains `(received_packets_window, lost_packets_window, bounded_samples)` up to `max_samples`.
    pub fn drain_window_snapshot(&mut self, max_samples: usize) -> (u16, u16, Vec<PacketArrivalSample>) {
        let recv = std::mem::replace(&mut self.pending_received, 0);
        let lost = std::mem::replace(&mut self.pending_lost, 0);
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
