//! Dual-Track Zero-Copy Video Frame Reassembler (`< 500` lines; LTR/repair queries decoupled
//! into `reasm_feedback.rs`):
//! - **Track A (`VVF1` Unidirectional QUIC Stream)**: Early 24B header validation,
//!   `in_flight_uni_anchor` registration to suppress duplicate PLI/repair feedback storms while
//!   an IDR / `LTR_REPAIR` stream is arriving, and causal convergence with early Track-B P-frames.
//! - **Track B (`1 <= k <= 64` Bounded Datagram)**: Static `u64 + u16` bitmask `DatagramFrameBucket`
//!   with 64-frame sliding dedup and verified hardware DPB `valid_ltr_slots_mask` gating.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use bytes::Bytes;

use crate::dgram_video::{
    ERR_VIDEO_STREAM_STALE_EPOCH, VSP_UNI_VIDEO_MAGIC, VideoShardHeader, VideoStreamFrameHeader,
};
use crate::media_caps::VideoSidebandTlv;
use crate::protocol::{
    TrackDecodeFeedbackBlock, VIDEO_FLAG_END_OF_FRAME, VIDEO_FLAG_KEYFRAME, VIDEO_FLAG_LTR_MARK,
    VIDEO_FLAG_LTR_REPAIR,
};
use crate::reasm_frame_bucket::FrameBucketTable;
use crate::reasm_order_gate::TrackDecodeOrderGate;
pub use crate::reasm_order_gate::{
    INFLIGHT_UNI_STREAM_HOLD_TIMEOUT, INFLIGHT_UNI_STREAM_SUPPRESS_WINDOW,
    RECENT_DELIVERED_DEDUP_WINDOW, REPAIR_QUIESCENT_WAKEUP_GAP, REPAIR_STEADY_STATE_COOLDOWN,
};
use crate::seq_arith::{epoch4_is_newer, seq_gt_u32};

pub const MAX_REORDER_HOLD_FRAMES: usize = 32;
pub const DEFAULT_REORDER_HOLD_TIMEOUT: Duration = Duration::from_millis(4);
pub const CROSS_PATH_REORDER_HOLD_TIMEOUT: Duration = Duration::from_millis(120);
pub const CROSS_PATH_REORDER_WINDOW: Duration = Duration::from_millis(600);
pub const REPAIR_FEEDBACK_RETRY_INTERVAL: Duration = Duration::from_millis(20);
pub const MAX_REPAIR_FEEDBACK_RETRIES: u8 = 8;
pub const EARLY_SOFT_RESET_KEYFRAME_MIN_BACK: u32 = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReassembledVideoFrame {
    /// Time the ordered access unit became eligible for the decoder.
    pub queued_at: Option<Instant>,
    pub track_id: u8,
    pub frame_id: u32,
    pub media_epoch_low4: u8,
    pub flags: u8,
    pub mark_slot: u8,
    pub ref_slot: u8,
    pub slice_count: u8,
    pub sideband_tlvs: Vec<VideoSidebandTlv>,
    pub payload: Bytes,
}

pub struct VideoFrameReassembler {
    pub(crate) buckets: FrameBucketTable,
    pub(crate) track_gates: HashMap<u8, TrackDecodeOrderGate>,
    pub(crate) ready_outbox: VecDeque<ReassembledVideoFrame>,
    pub(crate) hold_timeout: Duration,
    pub(crate) cross_path_hold_until: Option<Instant>,
    pub(crate) auto_confirm_ltr: bool,
    pub(crate) defer_auto_confirm_to_queue: bool,
    pub(crate) latest_decode_time_us: u16,
    pub(crate) frames_held: u64,
    pub(crate) reorder_timeouts: u64,
    pub(crate) reorder_overflows: u64,
    pub(crate) limits: Option<std::sync::Arc<crate::video_queue::QueueLimits>>,
    pub(crate) hold_flush_scratch: Vec<u8>,
}

impl Default for VideoFrameReassembler {
    fn default() -> Self {
        Self::new()
    }
}

impl VideoFrameReassembler {
    pub fn new() -> Self {
        Self {
            buckets: FrameBucketTable::new(),
            track_gates: HashMap::new(),
            ready_outbox: VecDeque::with_capacity(8),
            hold_timeout: DEFAULT_REORDER_HOLD_TIMEOUT,
            cross_path_hold_until: None,
            auto_confirm_ltr: true,
            defer_auto_confirm_to_queue: false,
            latest_decode_time_us: 0,
            frames_held: 0,
            reorder_timeouts: 0,
            reorder_overflows: 0,
            limits: None,
            hold_flush_scratch: Vec::new(),
        }
    }

    pub(crate) fn new_for_client_queue() -> Self {
        let mut r = Self::new();
        // Delivery to the compressed queue is not a decoder acknowledgement.
        // Standalone reassembly tests may still opt into simulated decoding.
        r.auto_confirm_ltr = false;
        r.defer_auto_confirm_to_queue = true;
        r
    }

    #[inline]
    pub fn set_latest_decode_time_us(&mut self, decode_time_us: u32) {
        self.latest_decode_time_us =
            TrackDecodeFeedbackBlock::saturating_decode_time_u16(decode_time_us);
    }

    #[inline]
    pub fn latest_decode_time_us(&self) -> u16 {
        self.latest_decode_time_us
    }

    pub fn set_reorder_hold_timeout(&mut self, timeout: Duration) {
        self.hold_timeout = timeout;
    }

    /// Temporarily widens the causal P-frame reorder hold window to `120 ms` for `600 ms` across
    /// an active `Overlay <-> Physical` path transition so faster-path frames arriving ahead of
    /// in-flight slower-path frames reorder losslessly instead of tripping the `4 ms` loss timer.
    #[inline]
    pub fn arm_cross_path_reorder_window(&mut self, now: Instant) {
        self.cross_path_hold_until = Some(now + CROSS_PATH_REORDER_WINDOW);
    }

    #[inline]
    pub(crate) fn active_hold_timeout(&self, now: Instant) -> Duration {
        if self.cross_path_hold_until.is_some_and(|until| now < until) {
            self.hold_timeout.max(CROSS_PATH_REORDER_HOLD_TIMEOUT)
        } else {
            self.hold_timeout
        }
    }

    pub fn set_auto_confirm_ltr(&mut self, enabled: bool) {
        if self.auto_confirm_ltr && !enabled {
            for gate in self.track_gates.values_mut() {
                gate.scrub_unverified_auto_ltr_slots();
            }
        }
        self.auto_confirm_ltr = enabled;
    }

    #[inline]
    pub fn is_auto_confirm_ltr(&self) -> bool {
        self.auto_confirm_ltr
    }

    pub fn confirm_ltr_decoded(&mut self, track_id: u8, slot: u8, frame_id: u32) -> bool {
        if self.auto_confirm_ltr {
            self.auto_confirm_ltr = false;
            for gate in self.track_gates.values_mut() {
                gate.scrub_unverified_auto_ltr_slots();
            }
        }
        let gate = self.track_gates.entry(track_id).or_default();
        gate.confirm_ltr_slot_ex(slot, frame_id, true)
    }

    pub(crate) fn notify_frame_enqueued(&mut self, frame: &ReassembledVideoFrame) {
        if !self.auto_confirm_ltr {
            return;
        }
        let gate = self.track_gates.entry(frame.track_id).or_default();
        if (frame.flags & VIDEO_FLAG_LTR_MARK) != 0 {
            let _ = gate.confirm_ltr_slot_ex(frame.mark_slot, frame.frame_id, false);
        }
        if gate
            .last_decoded_frame_id
            .is_none_or(|prev| seq_gt_u32(frame.frame_id, prev))
        {
            gate.last_decoded_frame_id = Some(frame.frame_id);
        }
    }

    pub fn notify_queued_frame_dropped(&mut self, dropped: &ReassembledVideoFrame) {
        let gate = self.track_gates.entry(dropped.track_id).or_default();
        gate.revoke_dropped_queued_frame(dropped);
    }

    pub fn notify_stream_frame_started(
        &mut self,
        track_id: u8,
        frame_id: u32,
        flags: u8,
        epoch_low4: u8,
        now: Instant,
    ) -> Result<(), u32> {
        let is_keyframe = (flags & VIDEO_FLAG_KEYFRAME) != 0;
        let gate = self.track_gates.entry(track_id).or_default();
        if let Some(cur_ep) = gate.last_media_epoch_low4 {
            if epoch_low4 != cur_ep {
                if !epoch4_is_newer(epoch_low4, cur_ep) {
                    return Err(ERR_VIDEO_STREAM_STALE_EPOCH);
                }
            } else if let Some(exp) = gate.expected_decode_frame_id {
                let recent_back = exp.wrapping_sub(1).wrapping_sub(frame_id);
                if (gate.was_recently_delivered(frame_id)
                    || recent_back < EARLY_SOFT_RESET_KEYFRAME_MIN_BACK)
                    && recent_back < RECENT_DELIVERED_DEDUP_WINDOW
                    && !(is_keyframe && recent_back >= EARLY_SOFT_RESET_KEYFRAME_MIN_BACK)
                {
                    return Err(ERR_VIDEO_STREAM_STALE_EPOCH);
                }
                if !is_keyframe && seq_gt_u32(exp, frame_id) {
                    return Err(ERR_VIDEO_STREAM_STALE_EPOCH);
                }
            }
        }
        gate.notify_downlink_shard_arrived(now);
        gate.begin_stream(
            frame_id,
            epoch_low4,
            now,
            (flags & (VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_LTR_REPAIR)) != 0,
        );
        Ok(())
    }

    pub fn notify_stream_frame_aborted(&mut self, track_id: u8, frame_id: u32) {
        if let Some(gate) = self.track_gates.get_mut(&track_id) {
            gate.flights.retain(|entry| entry.0 != frame_id);
        }
    }

    pub fn ingest_assembled_stream_frame_at(
        &mut self,
        hdr: VideoStreamFrameHeader,
        sideband_tlvs: Vec<VideoSidebandTlv>,
        payload: Bytes,
        now: Instant,
    ) -> Vec<ReassembledVideoFrame> {
        self.buckets.remove_frame(hdr.track_id, hdr.frame_id);
        self.track_gates
            .entry(hdr.track_id)
            .or_default()
            .notify_downlink_shard_arrived(now);
        let frame = ReassembledVideoFrame {
            queued_at: None,
            track_id: hdr.track_id,
            frame_id: hdr.frame_id,
            media_epoch_low4: hdr.media_epoch_low4(),
            flags: hdr.flags | VIDEO_FLAG_END_OF_FRAME,
            mark_slot: hdr.mark_slot(),
            ref_slot: hdr.ref_slot(),
            slice_count: 1,
            sideband_tlvs,
            payload,
        };
        let out = self.apply_inter_frame_dependency_gate(frame, now);
        if let Some(gate) = self.track_gates.get_mut(&hdr.track_id) {
            gate.flights.retain(|entry| {
                entry.1 != hdr.media_epoch_low4()
                    || (entry.0 != hdr.frame_id
                        && out
                            .last()
                            .is_none_or(|delivered| seq_gt_u32(entry.0, delivered.frame_id)))
            });
        }
        out
    }

    pub fn push_wire_uni_stream_frame_at(
        &mut self,
        raw_vvf1: Bytes,
        now: Instant,
    ) -> Vec<ReassembledVideoFrame> {
        let Some((hdr, tlvs, payload)) = VideoStreamFrameHeader::decode_full_wire(raw_vvf1) else {
            return Vec::new();
        };
        self.ingest_assembled_stream_frame_at(hdr, tlvs, payload, now)
    }

    pub fn pop_ready_frame(&mut self) -> Option<ReassembledVideoFrame> {
        self.ready_outbox.pop_front()
    }

    pub fn push_wire_datagram(&mut self, raw_dgram: Bytes) -> Option<ReassembledVideoFrame> {
        for f in self.push_wire_datagram_ordered_at(raw_dgram, Instant::now()) {
            self.ready_outbox.push_back(f);
        }
        self.ready_outbox.pop_front()
    }

    pub fn push_wire_datagram_ordered(&mut self, raw_dgram: Bytes) -> Vec<ReassembledVideoFrame> {
        self.push_wire_datagram_ordered_at(raw_dgram, Instant::now())
    }

    pub fn push_wire_datagram_ordered_at(
        &mut self,
        raw_dgram: Bytes,
        now: Instant,
    ) -> Vec<ReassembledVideoFrame> {
        if raw_dgram.len() >= VideoStreamFrameHeader::WIRE_LEN
            && raw_dgram[0..4] == VSP_UNI_VIDEO_MAGIC
        {
            return self.push_wire_uni_stream_frame_at(raw_dgram, now);
        }
        let Some((hdr, payload)) = VideoShardHeader::decode_raw(raw_dgram) else {
            return Vec::new();
        };
        self.push_decoded_shard_bytes_ordered_at(hdr, payload, now)
    }

    pub fn push_decoded_shard(
        &mut self,
        hdr: VideoShardHeader,
        stripe: &[u8],
    ) -> Option<ReassembledVideoFrame> {
        for f in self.push_decoded_shard_bytes_ordered_at(
            hdr,
            Bytes::copy_from_slice(stripe),
            Instant::now(),
        ) {
            self.ready_outbox.push_back(f);
        }
        self.ready_outbox.pop_front()
    }

    pub fn push_decoded_shard_ordered_at(
        &mut self,
        hdr: VideoShardHeader,
        stripe: &[u8],
        now: Instant,
    ) -> Vec<ReassembledVideoFrame> {
        self.push_decoded_shard_bytes_ordered_at(hdr, Bytes::copy_from_slice(stripe), now)
    }

    pub fn push_decoded_shard_bytes_ordered_at(
        &mut self,
        hdr: VideoShardHeader,
        stripe: Bytes,
        now: Instant,
    ) -> Vec<ReassembledVideoFrame> {
        self.track_gates
            .entry(hdr.track_id)
            .or_default()
            .notify_downlink_shard_arrived(now);
        let Some(completed) =
            self.buckets
                .reassemble_single_frame_raw(&self.track_gates, hdr, stripe)
        else {
            self.flush_expired_holds_at(now);
            return Vec::new();
        };
        self.apply_inter_frame_dependency_gate(completed, now)
    }

    pub fn flush_expired_holds_at(&mut self, now: Instant) {
        self.hold_flush_scratch.clear();
        for (&tid, gate) in &self.track_gates {
            if gate.hold_len > 0 {
                self.hold_flush_scratch.push(tid);
            }
        }
        if self.hold_flush_scratch.is_empty() {
            return;
        }
        for i in 0..self.hold_flush_scratch.len() {
            let tid = self.hold_flush_scratch[i];
            self.expire_track_holds_if_needed(tid, now, false);
        }
    }

    fn expire_track_holds_if_needed(&mut self, track_id: u8, now: Instant, force_overflow: bool) {
        let base_hold = self.active_hold_timeout(now);
        let mut evict_before: Option<u32> = None;
        if let Some(gate) = self.track_gates.get_mut(&track_id) {
            let eff_timeout = gate.effective_hold_timeout(base_hold, now);
            let timed_out = gate.hold_slots[..gate.hold_len]
                .iter()
                .flatten()
                .any(|h| now.saturating_duration_since(h.arrived_at) >= eff_timeout);
            // One short reorder timeout is a repair hint. Keep the prefix
            // until the existing bounded recovery hold expires; a late
            // predecessor may still unlock the entire intact sequence.
            if self.defer_auto_confirm_to_queue
                && timed_out
                && !force_overflow
                && !gate.needs_ltr_repair
                && !gate.queue_chain_broken
                && gate.expected_decode_frame_id.is_some()
                && eff_timeout < crate::reasm_order_gate::INFLIGHT_UNI_STREAM_HOLD_TIMEOUT
            {
                gate.trigger_repair();
                return;
            }
            if timed_out || (force_overflow && gate.hold_len >= MAX_REORDER_HOLD_FRAMES) {
                if timed_out {
                    self.reorder_timeouts += 1;
                } else {
                    self.reorder_overflows += 1;
                }
                evict_before = gate.earliest_fid();
                gate.clear_holds();
                if !gate.needs_ltr_repair {
                    gate.trigger_repair();
                }
            }
        }
        if let Some(cutoff_fid) = evict_before {
            self.buckets.evict_before(track_id, cutoff_fid);
        }
    }

    #[inline]
    fn deliver_and_drain_consecutive(
        gate: &mut TrackDecodeOrderGate,
        frame: ReassembledVideoFrame,
        auto_confirm_now: bool,
        out: &mut Vec<ReassembledVideoFrame>,
    ) {
        gate.record_delivered(&frame, auto_confirm_now);
        let mut next_exp = frame.frame_id.wrapping_add(1);
        out.push(frame);
        while let Some(next_f) = gate.pop_exact(next_exp) {
            gate.record_delivered(&next_f, auto_confirm_now);
            next_exp = next_f.frame_id.wrapping_add(1);
            out.push(next_f);
        }
        gate.expected_decode_frame_id = Some(next_exp);
    }

    fn apply_inter_frame_dependency_gate(
        &mut self,
        frame: ReassembledVideoFrame,
        now: Instant,
    ) -> Vec<ReassembledVideoFrame> {
        let track_id = frame.track_id;
        self.expire_track_holds_if_needed(track_id, now, false);

        let auto_confirm_now = self.auto_confirm_ltr && !self.defer_auto_confirm_to_queue;
        let is_keyframe = (frame.flags & VIDEO_FLAG_KEYFRAME) != 0;
        let mut out = Vec::new();
        let mut evict_cutoff: Option<u32> = None;
        let mut purge_old_epoch = false;
        let mut purge_all_track_buckets = false;
        {
            let gate = self.track_gates.entry(track_id).or_default();
            match gate.last_media_epoch_low4 {
                None => {
                    gate.last_media_epoch_low4 = Some(frame.media_epoch_low4);
                }
                Some(cur_ep) if frame.media_epoch_low4 == cur_ep => {
                    if let Some(exp) = gate.expected_decode_frame_id {
                        let recent_back = exp.wrapping_sub(1).wrapping_sub(frame.frame_id);
                        if (gate.was_recently_delivered(frame.frame_id)
                            || recent_back < EARLY_SOFT_RESET_KEYFRAME_MIN_BACK)
                            && recent_back < RECENT_DELIVERED_DEDUP_WINDOW
                            && !(is_keyframe && recent_back >= EARLY_SOFT_RESET_KEYFRAME_MIN_BACK)
                        {
                            return Vec::new();
                        }
                        if seq_gt_u32(exp, frame.frame_id) {
                            if is_keyframe {
                                gate.reset_for_new_epoch(cur_ep);
                                purge_all_track_buckets = true;
                            } else {
                                return Vec::new();
                            }
                        }
                    }
                }
                Some(cur_ep) if epoch4_is_newer(frame.media_epoch_low4, cur_ep) => {
                    gate.reset_for_new_epoch(frame.media_epoch_low4);
                    purge_old_epoch = true;
                }
                Some(_) => {
                    return Vec::new();
                }
            }

            let is_verified_ltr_repair = (frame.flags & VIDEO_FLAG_LTR_REPAIR) != 0
                && (gate.valid_ltr_slots_mask & (1u8 << (frame.ref_slot & 0x03))) != 0;

            if is_keyframe || is_verified_ltr_repair {
                evict_cutoff = Some(frame.frame_id);
                gate.retain_strictly_newer_than(frame.frame_id);
                gate.clear_repair_state();
                if is_keyframe {
                    gate.delivered_pending_ltr = [None; 4];
                    gate.confirmed_ltr_slots = [None; 4];
                    gate.confirmed_is_hw = [false; 4];
                    gate.dropped_ltr_frame = [None; 4];
                    gate.valid_ltr_slots_mask = 0;
                    gate.last_acked_ltr = None;
                }
                Self::deliver_and_drain_consecutive(gate, frame, auto_confirm_now, &mut out);
            } else {
                match gate.expected_decode_frame_id {
                    None if !self.defer_auto_confirm_to_queue
                        && !gate.needs_ltr_repair
                        && !gate.is_uni_anchor_active(now) =>
                    {
                        Self::deliver_and_drain_consecutive(
                            gate,
                            frame,
                            auto_confirm_now,
                            &mut out,
                        );
                    }
                    Some(exp) if frame.frame_id == exp && !gate.queue_chain_broken => {
                        if gate.needs_ltr_repair {
                            gate.clear_repair_state();
                        }
                        Self::deliver_and_drain_consecutive(
                            gate,
                            frame,
                            auto_confirm_now,
                            &mut out,
                        );
                    }
                    Some(exp) if seq_gt_u32(exp, frame.frame_id) => {}
                    _ => {
                        self.frames_held += 1;
                        if gate.hold_len >= MAX_REORDER_HOLD_FRAMES {
                            self.reorder_overflows += 1;
                            if gate.needs_ltr_repair {
                                gate.drop_oldest_hold_slot();
                                gate.insert_sorted(now, frame);
                            } else {
                                evict_cutoff = gate.earliest_fid().or(Some(frame.frame_id));
                                gate.clear_holds();
                                gate.trigger_repair();
                            }
                        } else {
                            gate.insert_sorted(now, frame);
                        }
                    }
                }
            }
        }
        if purge_all_track_buckets {
            self.buckets.purge_all_for_track(track_id);
        } else if purge_old_epoch {
            let active_ep = self.track_gates[&track_id].last_media_epoch_low4.unwrap();
            self.buckets.purge_track_except_epoch(track_id, active_ep);
        }
        if let Some(cutoff) = evict_cutoff {
            self.buckets.evict_before(track_id, cutoff);
        }
        out
    }
}
