//! Decoupled LTR State Accessors & Bounded `DGRAM_TRANSPORT_FEEDBACK (0x04)` Repair Builder
//! for `VideoFrameReassembler`.

use std::time::Instant;

use crate::net_policy::VspMtuPolicy;
use crate::protocol::{TrackDecodeFeedbackBlock, TransportFeedbackPacket};
use crate::reassembler::VideoFrameReassembler;
use crate::tw_arrival_tracker::TwSeqArrivalTracker;

impl VideoFrameReassembler {
    /// Returns the most recently confirmed `(ltr_slot, frame_id)` pair on `track_id`, if any.
    pub fn confirmed_ltr_for_track(&self, track_id: u8) -> Option<(u8, u32)> {
        self.track_gates.get(&track_id).and_then(|g| g.last_acked_ltr)
    }

    /// Returns the 4-bit valid hardware-decoded DPB LTR slot mask (`bit s == 1` iff slot `s` is intact).
    pub fn valid_ltr_slots_mask_for_track(&self, track_id: u8) -> u8 {
        self.track_gates
            .get(&track_id)
            .map_or(0, |g| g.valid_ltr_slots_mask)
    }

    /// Returns the `frame_id` currently awaiting hardware `MediaCodec` confirmation in `slot`.
    pub fn pending_hw_ltr_for_slot(&self, track_id: u8, slot: u8) -> Option<u32> {
        self.track_gates
            .get(&track_id)
            .and_then(|g| g.delivered_pending_ltr[(slot & 0x03) as usize])
    }

    /// Marks `slot` as hardware-decoded in the track's valid LTR mask.
    pub fn mark_ltr_slot_decoded(&mut self, track_id: u8, slot: u8) {
        let s = (slot & 0x03) as usize;
        let gate = self.track_gates.entry(track_id).or_default();
        gate.valid_ltr_slots_mask |= 1u8 << s;
        gate.confirmed_is_hw[s] = true;
    }

    /// Returns `true` iff `track_id` has suffered a reference-chain gap requiring an LTR repair or IDR.
    pub fn needs_ltr_repair(&self, track_id: u8) -> bool {
        self.track_gates
            .get(&track_id)
            .is_some_and(|g| g.needs_ltr_repair)
    }

    /// Returns the next consecutive `frame_id` expected by `track_id`'s causal decode gate.
    pub fn expected_decode_frame_id(&self, track_id: u8) -> Option<u32> {
        self.track_gates
            .get(&track_id)
            .and_then(|g| g.expected_decode_frame_id)
    }

    /// Returns the number of out-of-order P-frames currently buffered in `track_id`'s 8-slot hold ring.
    pub fn held_reorder_count(&self, track_id: u8) -> usize {
        self.track_gates.get(&track_id).map_or(0, |g| g.hold_len)
    }

    /// Computes the earliest `Instant` at which any track's reorder hold timer or repair retry timer expires.
    pub fn next_hold_expiry(&self) -> Option<Instant> {
        let base_hold = self.active_hold_timeout(Instant::now());
        let mut earliest: Option<Instant> = None;
        for gate in self.track_gates.values() {
            if let Some(exp) = gate.earliest_expiry(base_hold) {
                earliest = Some(earliest.map_or(exp, |cur| cur.min(exp)));
            }
        }
        earliest
    }

    pub fn take_repair_feedback_packet(
        &mut self,
        feedback_seq: u32,
    ) -> Option<TransportFeedbackPacket> {
        self.take_repair_feedback_packet_at(feedback_seq, Instant::now())
    }

    pub fn take_repair_feedback_packet_at(
        &mut self,
        feedback_seq: u32,
        now: Instant,
    ) -> Option<TransportFeedbackPacket> {
        self.take_repair_feedback_with_seq_at(|| feedback_seq, now)
    }

    /// Builds an authoritative multi-track `DGRAM_TRANSPORT_FEEDBACK (0x04)` repair request packet
    /// across all damaged display tracks whose backoff/suppression timers permit emission at `now`,
    /// packing dual-slot `bits[3:2]` `valid_slots_low2` and saturating `u16` `avg_decode_time_us`.
    pub fn take_repair_feedback_with_seq_at(
        &mut self,
        alloc_seq: impl FnOnce() -> u32,
        now: Instant,
    ) -> Option<TransportFeedbackPacket> {
        if !self.track_gates.values().any(|g| g.should_emit_repair_feedback(now)) {
            return None;
        }
        let mut blocks = Vec::new();
        let mut tids: Vec<u8> = self.track_gates.keys().copied().collect();
        tids.sort_unstable();
        let (pending, avg_dec_u16) = self.pressure(now);
        for tid in tids {
            let gate = self.track_gates.get_mut(&tid)?;
            if gate.should_emit_repair_feedback(now) {
                gate.record_repair_feedback_emitted(now);
                let (has_ltr, ltr_slot, ltr_fid) = match gate.last_acked_ltr {
                    Some((s, fid)) => (true, s, fid),
                    None => (false, 0, 0),
                };
                let (has_dec, dec_fid) = match gate.last_decoded_frame_id {
                    Some(fid) => (true, fid),
                    None => (false, 0),
                };
                let valid_low2 = gate.valid_ltr_slots_mask & 0x03;
                blocks.push(TrackDecodeFeedbackBlock {
                    track_id: tid,
                    ltr_control_byte: TransportFeedbackPacket::pack_ltr_control_v12_auth_with_mask(
                        true, has_dec, has_ltr, ltr_slot, valid_low2,
                    ),
                    avg_decode_time_us: avg_dec_u16,
                    last_acked_ltr_frame_id: ltr_fid,
                    last_decoded_frame_id: dec_fid,
                });
            }
        }
        let primary = *blocks.first()?;
        Some(TransportFeedbackPacket {
            feedback_seq: alloc_seq(),
            received_packets_window: 0,
            lost_packets_window: 0,
            decoder_pending_frames: pending,
            track_id: primary.track_id,
            ltr_control_byte: primary.ltr_control_byte,
            avg_decode_time_us: primary.avg_decode_time_us,
            last_acked_ltr_frame_id: primary.last_acked_ltr_frame_id,
            last_decoded_frame_id: primary.last_decoded_frame_id,
            samples: Vec::new(),
            extra_track_blocks: blocks[1..].to_vec(),
        })
    }

    /// Timer, reliable stream and datagram repairs share one media window.
    /// A suppressed repair must leave both its sequence and its samples untouched.
    pub(crate) fn take_repair_with_arrivals_at(
        &mut self,
        alloc_seq: impl FnOnce() -> u32,
        now: Instant,
        tracker: &std::sync::Mutex<TwSeqArrivalTracker>,
        mtu: usize,
    ) -> Option<TransportFeedbackPacket> {
        let mut fb = self.take_repair_feedback_with_seq_at(alloc_seq, now)?;
        let cap = VspMtuPolicy::compute_feedback_sample_cap(1 + fb.extra_track_blocks.len(), mtu);
        (fb.received_packets_window, fb.lost_packets_window, fb.samples) =
            tracker.lock().unwrap().drain_window_snapshot(cap);
        Some(fb)
    }

    pub fn build_periodic_feedback_with_seq(
        &self,
        alloc_seq: impl FnOnce() -> u32,
        rcnt: u16,
        lcnt: u16,
        pending_frames: u8,
        samples: Vec<crate::protocol::PacketArrivalSample>,
    ) -> TransportFeedbackPacket {
        let gate = self.track_gates.get(&0);
        let (has_ltr, ltr_slot, ltr_fid) = match gate.and_then(|g| g.last_acked_ltr) {
            Some((s, fid)) => (true, s, fid),
            None => (false, 0, 0),
        };
        let (has_dec, dec_fid) = match gate.and_then(|g| g.last_decoded_frame_id) {
            Some(fid) => (true, fid),
            None => (false, 0),
        };
        let valid_low2 = gate.map_or(0, |g| g.valid_ltr_slots_mask & 0x03);
        TransportFeedbackPacket {
            feedback_seq: alloc_seq(),
            received_packets_window: rcnt,
            lost_packets_window: lcnt,
            decoder_pending_frames: pending_frames,
            track_id: 0,
            ltr_control_byte: TransportFeedbackPacket::pack_ltr_control_v12_auth_with_mask(
                false, has_dec, has_ltr, ltr_slot, valid_low2,
            ),
            avg_decode_time_us: self.latest_decode_time_us,
            last_acked_ltr_frame_id: ltr_fid,
            last_decoded_frame_id: dec_fid,
            samples,
            extra_track_blocks: Vec::new(),
        }
    }
}
