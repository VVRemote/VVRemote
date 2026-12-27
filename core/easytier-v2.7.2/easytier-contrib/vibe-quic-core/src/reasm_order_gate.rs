//! Fixed 8-slot RFC 1982 `TrackDecodeOrderGate` (`< 415` lines) with:
//! - `LTR-R4-01`: Strict `delivered_pending_ltr[s] == Some(frame_id)` confirmation matching &
//!   64-frame bounded recent-delivered deduplication window (`RECENT_DELIVERED_DEDUP_WINDOW = 64`).
//! - `LTR-R4-02`: `last_downlink_shard_at` distinguishing `>= 250ms` quiescent wakeup from `< 250ms`
//!   continuous damaged stream (`320ms` `~3Hz` steady-state cooldown).
//! - Dual-Track `VVF1` Convergence: `in_flight_uni_anchor` suppresses duplicate `REQUEST_REPAIR`
//!   storms while a Track-A `KEYFRAME` / `LTR_REPAIR` stream is actively arriving and extends
//!   cross-track P-frame reorder holding to `80ms`.

use std::time::{Duration, Instant};

use crate::protocol::VIDEO_FLAG_LTR_MARK;
use crate::reassembler::{
    MAX_REORDER_HOLD_FRAMES, MAX_REPAIR_FEEDBACK_RETRIES, REPAIR_FEEDBACK_RETRY_INTERVAL,
    ReassembledVideoFrame,
};
use crate::seq_arith::{seq_ge_u32, seq_gt_u32};

pub const RECENT_DELIVERED_DEDUP_WINDOW: u32 = 64;
pub const REPAIR_QUIESCENT_WAKEUP_GAP: Duration = Duration::from_millis(250);
pub const REPAIR_STEADY_STATE_COOLDOWN: Duration = Duration::from_millis(320);
pub const INFLIGHT_UNI_STREAM_SUPPRESS_WINDOW: Duration = Duration::from_millis(240);
pub const INFLIGHT_UNI_ANCHOR_HOLD_TIMEOUT: Duration = Duration::from_millis(240);
pub const INFLIGHT_UNI_STREAM_HOLD_TIMEOUT: Duration = Duration::from_millis(80);

pub(crate) struct HeldReorderFrame {
    pub arrived_at: Instant,
    pub frame: ReassembledVideoFrame,
}

#[derive(Default)]
pub(crate) struct TrackDecodeOrderGate {
    pub expected_decode_frame_id: Option<u32>,
    pub last_delivered_max_fid: Option<u32>,
    pub delivered_recent_mask: u64,
    pub last_media_epoch_low4: Option<u8>,
    pub delivered_pending_ltr: [Option<u32>; 4],
    pub confirmed_ltr_slots: [Option<u32>; 4],
    pub confirmed_is_hw: [bool; 4],
    pub dropped_ltr_frame: [Option<u32>; 4],
    pub valid_ltr_slots_mask: u8,
    pub needs_ltr_repair: bool,
    pub queue_chain_broken: bool,
    pub pending_repair_feedback: bool,
    pub last_repair_feedback_at: Option<Instant>,
    pub last_downlink_shard_at: Option<Instant>,
    // (frame, epoch, start, recovery). Completion of N+1 must not
    // withdraw pending stream N's reorder protection.
    pub flights: Vec<(u32, u8, Instant, bool)>,
    pub repair_retry_count: u8,
    pub last_decoded_frame_id: Option<u32>,
    pub last_acked_ltr: Option<(u8, u32)>,
    pub hold_slots: [Option<HeldReorderFrame>; MAX_REORDER_HOLD_FRAMES],
    pub hold_len: usize,
}

impl TrackDecodeOrderGate {
    #[inline]
    pub fn clear_holds(&mut self) {
        for slot in &mut self.hold_slots {
            *slot = None;
        }
        self.hold_len = 0;
    }

    pub fn reset_for_new_epoch(&mut self, epoch_low4: u8) {
        self.clear_holds();
        self.expected_decode_frame_id = None;
        self.last_delivered_max_fid = None;
        self.delivered_recent_mask = 0;
        self.delivered_pending_ltr = [None; 4];
        self.confirmed_ltr_slots = [None; 4];
        self.confirmed_is_hw = [false; 4];
        self.dropped_ltr_frame = [None; 4];
        self.valid_ltr_slots_mask = 0;
        self.flights.retain(|f| f.1 == epoch_low4);
        self.clear_repair_state();
        self.last_acked_ltr = None;
        self.last_decoded_frame_id = None;
        self.last_media_epoch_low4 = Some(epoch_low4);
    }

    pub fn begin_stream(&mut self, id: u32, epoch: u8, now: Instant, recovery: bool) {
        self.flights.retain(|f| f.0 != id && now.saturating_duration_since(f.2) < INFLIGHT_UNI_STREAM_SUPPRESS_WINDOW);
        if self.flights.len() >= crate::reassembler::MAX_REORDER_HOLD_FRAMES { self.flights.remove(0); }
        self.flights.push((id, epoch, now, recovery));
    }

    fn anchor_started(&self, now: Instant) -> Option<Instant> {
        self.flights.iter().filter(|f| f.3 && now.saturating_duration_since(f.2)
            < INFLIGHT_UNI_STREAM_SUPPRESS_WINDOW).map(|f| f.2).min()
    }

    #[inline]
    pub fn is_uni_anchor_active(&self, now: Instant) -> bool {
        self.anchor_started(now).is_some()
    }

    #[inline]
    pub fn is_uni_stream_active(&self, now: Instant) -> bool {
        self.flights.iter().any(|f| self.expected_decode_frame_id.is_none_or(|id| f.0 == id)
            && now.saturating_duration_since(f.2) < INFLIGHT_UNI_STREAM_SUPPRESS_WINDOW)
    }

    #[inline]
    pub fn effective_hold_timeout(&self, base_timeout: Duration, now: Instant) -> Duration {
        if self.is_uni_anchor_active(now) {
            base_timeout.max(INFLIGHT_UNI_ANCHOR_HOLD_TIMEOUT)
        } else if self.is_uni_stream_active(now)
            || self.expected_decode_frame_id.is_none()
            || self.needs_ltr_repair
        {
            base_timeout.max(INFLIGHT_UNI_STREAM_HOLD_TIMEOUT)
        } else {
            base_timeout
        }
    }

    pub fn drop_oldest_hold_slot(&mut self) {
        if self.hold_len == 0 {
            return;
        }
        for i in 1..self.hold_len {
            self.hold_slots[i - 1] = self.hold_slots[i].take();
        }
        self.hold_slots[self.hold_len - 1] = None;
        self.hold_len -= 1;
    }

    #[inline]
    pub fn mark_delivered_in_recent_mask(&mut self, fid: u32) {
        match self.last_delivered_max_fid {
            None => {
                self.last_delivered_max_fid = Some(fid);
                self.delivered_recent_mask = 1;
            }
            Some(max_fid) if fid == max_fid => {
                self.delivered_recent_mask |= 1;
            }
            Some(max_fid) if seq_gt_u32(fid, max_fid) => {
                let shift = fid.wrapping_sub(max_fid);
                self.delivered_recent_mask = if shift >= 64 {
                    1
                } else {
                    (self.delivered_recent_mask << shift) | 1
                };
                self.last_delivered_max_fid = Some(fid);
            }
            Some(max_fid) => {
                let back = max_fid.wrapping_sub(fid);
                if back < 64 {
                    self.delivered_recent_mask |= 1u64 << back;
                }
            }
        }
    }

    #[inline]
    pub fn was_recently_delivered(&self, fid: u32) -> bool {
        let Some(max_fid) = self.last_delivered_max_fid else {
            return false;
        };
        if seq_gt_u32(fid, max_fid) {
            return false;
        }
        let back = max_fid.wrapping_sub(fid);
        back < RECENT_DELIVERED_DEDUP_WINDOW && ((self.delivered_recent_mask >> back) & 1) != 0
    }

    pub fn scrub_unverified_auto_ltr_slots(&mut self) {
        for s in 0..4 {
            if !self.confirmed_is_hw[s] {
                self.confirmed_ltr_slots[s] = None;
                self.valid_ltr_slots_mask &= !(1u8 << s);
            }
        }
        self.recompute_latest_confirmed_ltr();
    }

    #[inline]
    pub fn trigger_repair(&mut self) {
        if !self.needs_ltr_repair {
            self.pending_repair_feedback = true;
            self.last_repair_feedback_at = None;
            self.repair_retry_count = 0;
        } else if self.confirmed_ltr_slots.iter().all(Option::is_none) {
            self.pending_repair_feedback = true;
        }
        self.needs_ltr_repair = true;
    }

    #[inline]
    pub fn notify_downlink_shard_arrived(&mut self, now: Instant) {
        let prev_at = self.last_downlink_shard_at.replace(now);
        if self.needs_ltr_repair
            && self.repair_retry_count >= MAX_REPAIR_FEEDBACK_RETRIES
            && prev_at.is_none_or(|prev| {
                now.saturating_duration_since(prev) >= REPAIR_QUIESCENT_WAKEUP_GAP
            })
        {
            self.repair_retry_count = 0;
            self.pending_repair_feedback = true;
        }
    }

    #[inline]
    pub fn clear_repair_state(&mut self) {
        self.needs_ltr_repair = false;
        self.queue_chain_broken = false;
        self.pending_repair_feedback = false;
        self.last_repair_feedback_at = None;
        self.repair_retry_count = 0;
    }

    #[inline]
    pub fn current_repair_retry_interval(&self) -> Duration {
        let shift = self.repair_retry_count.saturating_sub(2).min(4);
        REPAIR_FEEDBACK_RETRY_INTERVAL * (1u32 << shift)
    }

    #[inline]
    pub fn should_emit_repair_feedback(&self, now: Instant) -> bool {
        if !self.needs_ltr_repair || self.is_uni_anchor_active(now) {
            return false;
        }
        if self.pending_repair_feedback {
            return true;
        }
        if self.repair_retry_count >= MAX_REPAIR_FEEDBACK_RETRIES {
            let fresh_shard_since_fb = self.last_downlink_shard_at.is_some_and(|st| {
                self.last_repair_feedback_at.is_none_or(|ft| st > ft)
            });
            return fresh_shard_since_fb
                && self.last_repair_feedback_at.is_none_or(|ft| {
                    now.saturating_duration_since(ft) >= REPAIR_STEADY_STATE_COOLDOWN
                });
        }
        let interval = self.current_repair_retry_interval();
        self.last_repair_feedback_at
            .is_none_or(|t| now.saturating_duration_since(t) >= interval)
    }

    #[inline]
    pub fn record_repair_feedback_emitted(&mut self, now: Instant) {
        if self.pending_repair_feedback {
            self.pending_repair_feedback = false;
        } else {
            self.repair_retry_count = self.repair_retry_count.saturating_add(1);
        }
        self.last_repair_feedback_at = Some(now);
    }

    #[inline]
    pub fn earliest_fid(&self) -> Option<u32> {
        if self.hold_len == 0 {
            None
        } else {
            self.hold_slots[0].as_ref().map(|h| h.frame.frame_id)
        }
    }

    pub fn earliest_expiry(&self, hold_timeout: Duration) -> Option<Instant> {
        let now = Instant::now();
        let eff_hold = self.effective_hold_timeout(hold_timeout, now);
        let mut min_exp: Option<Instant> = None;
        for h in self.hold_slots[..self.hold_len].iter().flatten() {
            let exp = h.arrived_at + eff_hold;
            min_exp = Some(min_exp.map_or(exp, |cur| cur.min(exp)));
        }
        if let Some(started) = self.anchor_started(now) {
            let suppress_end = started + INFLIGHT_UNI_STREAM_SUPPRESS_WINDOW;
            min_exp = Some(min_exp.map_or(suppress_end, |cur| cur.min(suppress_end)));
        } else if self.needs_ltr_repair
            && (self.pending_repair_feedback
                || self.repair_retry_count < MAX_REPAIR_FEEDBACK_RETRIES)
        {
            let repair_exp = match (self.pending_repair_feedback, self.last_repair_feedback_at) {
                (true, _) | (false, None) => now,
                (false, Some(last_t)) => last_t + self.current_repair_retry_interval(),
            };
            min_exp = Some(min_exp.map_or(repair_exp, |cur| cur.min(repair_exp)));
        }
        min_exp
    }

    pub fn insert_sorted(&mut self, arrived_at: Instant, frame: ReassembledVideoFrame) {
        if self.hold_len >= MAX_REORDER_HOLD_FRAMES {
            return;
        }
        for existing in self.hold_slots[..self.hold_len].iter().flatten() {
            if existing.frame.frame_id == frame.frame_id {
                return;
            }
        }
        let mut pos = self.hold_len;
        for i in 0..self.hold_len {
            let cur_fid = self.hold_slots[i].as_ref().unwrap().frame.frame_id;
            if seq_gt_u32(cur_fid, frame.frame_id) {
                pos = i;
                break;
            }
        }
        for j in (pos..self.hold_len).rev() {
            self.hold_slots[j + 1] = self.hold_slots[j].take();
        }
        self.hold_slots[pos] = Some(HeldReorderFrame { arrived_at, frame });
        self.hold_len += 1;
    }

    pub fn pop_exact(&mut self, target_fid: u32) -> Option<ReassembledVideoFrame> {
        let pos = (0..self.hold_len).find(|&i| {
            self.hold_slots[i]
                .as_ref()
                .is_some_and(|h| h.frame.frame_id == target_fid)
        })?;
        let removed = self.hold_slots[pos].take().unwrap().frame;
        for j in pos..(self.hold_len - 1) {
            self.hold_slots[j] = self.hold_slots[j + 1].take();
        }
        self.hold_len -= 1;
        Some(removed)
    }

    pub fn retain_strictly_newer_than(&mut self, cutoff_fid: u32) {
        let mut write_idx = 0usize;
        for read_idx in 0..self.hold_len {
            if let Some(h) = self.hold_slots[read_idx].take()
                && seq_gt_u32(h.frame.frame_id, cutoff_fid)
            {
                self.hold_slots[write_idx] = Some(h);
                write_idx += 1;
            }
        }
        self.hold_len = write_idx;
    }

    pub(crate) fn recompute_latest_confirmed_ltr(&mut self) {
        let mut best: Option<(u8, u32)> = None;
        for (idx, opt_fid) in self.confirmed_ltr_slots.iter().enumerate() {
            if let Some(fid) = *opt_fid {
                match best {
                    None => best = Some((idx as u8, fid)),
                    Some((_, best_fid)) if seq_ge_u32(fid, best_fid) => {
                        best = Some((idx as u8, fid));
                    }
                    _ => {}
                }
            }
        }
        self.last_acked_ltr = best;
    }

    #[inline]
    pub fn record_delivered(&mut self, f: &ReassembledVideoFrame, auto_confirm_now: bool) {
        self.mark_delivered_in_recent_mask(f.frame_id);
        if (f.flags & VIDEO_FLAG_LTR_MARK) != 0 {
            let s = (f.mark_slot & 0x03) as usize;
            self.delivered_pending_ltr[s] = Some(f.frame_id);
            self.dropped_ltr_frame[s] = None;
            if auto_confirm_now {
                let _ = self.confirm_ltr_slot_ex(s as u8, f.frame_id, false);
            } else {
                self.confirmed_ltr_slots[s] = None;
                self.confirmed_is_hw[s] = false;
                self.valid_ltr_slots_mask &= !(1u8 << s);
                self.recompute_latest_confirmed_ltr();
            }
        }
        if auto_confirm_now {
            self.last_decoded_frame_id = Some(f.frame_id);
        }
    }

    // Account for every real output, including those between periodic feedback
    // packets and those immediately superseded by a newer displayed picture.
    // None means the output no longer belongs to this generation.
    pub(crate) fn decoded_output(&mut self, epoch: u8, id: u32) -> Option<bool> {
        if self.last_media_epoch_low4 != Some(epoch) || !self.was_recently_delivered(id) {
            return None;
        }
        if self.last_decoded_frame_id.is_none_or(|prev| seq_gt_u32(id, prev)) {
            self.last_decoded_frame_id = Some(id);
        }
        let Some(slot) = self.delivered_pending_ltr.iter().position(|&pending| pending == Some(id)) else {
            return Some(false);
        };
        if self.confirmed_is_hw[slot] && self.confirmed_ltr_slots[slot] == Some(id) {
            return Some(false);
        }
        Some(self.confirm_ltr_slot_ex(slot as u8, id, true))
    }

    pub fn confirm_ltr_slot_ex(&mut self, slot: u8, frame_id: u32, is_hw: bool) -> bool {
        let s = (slot & 0x03) as usize;
        if self.dropped_ltr_frame[s] == Some(frame_id)
            || self.delivered_pending_ltr[s] != Some(frame_id)
        {
            return false;
        }
        self.confirmed_ltr_slots[s] = Some(frame_id);
        self.confirmed_is_hw[s] = is_hw;
        self.valid_ltr_slots_mask |= 1u8 << s;
        self.recompute_latest_confirmed_ltr();
        if self
            .last_decoded_frame_id
            .is_none_or(|prev| seq_gt_u32(frame_id, prev))
        {
            self.last_decoded_frame_id = Some(frame_id);
        }
        true
    }

    pub fn revoke_dropped_queued_frame(&mut self, dropped: &ReassembledVideoFrame) {
        if (dropped.flags & VIDEO_FLAG_LTR_MARK) != 0 {
            let s = (dropped.mark_slot & 0x03) as usize;
            self.dropped_ltr_frame[s] = Some(dropped.frame_id);
            if self.delivered_pending_ltr[s] == Some(dropped.frame_id) {
                self.delivered_pending_ltr[s] = None;
            }
            if self.confirmed_ltr_slots[s] == Some(dropped.frame_id) {
                self.confirmed_ltr_slots[s] = None;
                self.confirmed_is_hw[s] = false;
                self.valid_ltr_slots_mask &= !(1u8 << s);
                self.recompute_latest_confirmed_ltr();
            }
        }
        self.queue_chain_broken = true;
        self.trigger_repair();
    }
}
