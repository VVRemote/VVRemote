//! Dynamic `0..=4` Slot Long-Term Reference (LTR) Tracker with pinned-anchor protection,
//! dual-slot confirmed DPB retention (`bits[3:2]` `valid_slots_low2`), full 32-bit `frame_id`
//! wraparound, and `LTR-R4-01` authoritative client LTR revocation & rollback synchronization.

use serde::{Deserialize, Serialize};

use crate::seq_arith::seq_ge_u32;

pub const MAX_LTR_SLOTS: usize = 4;
pub const DEFAULT_LTR_SLOTS: u8 = 2;

/// Loss recovery action avoiding blind massive IDR storms across all GPU vendors (NVENC, AMD AMF, QSV, VAAPI).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LossRecoveryAction {
    None,
    /// Encode a compact P-frame referencing ONLY a client-acknowledged Long-Term Reference slot!
    EncodeLtrRepairPFrame {
        ltr_slot: u8,
        ltr_frame_id: u32,
        max_repair_bytes: u32,
    },
    /// Rolling Intra-Refresh column wave when hardware exposes `active_ltr_slots == 0`.
    RequestIntraRefreshWave {
        wave_frames: u8,
        single_frame_vbv_bytes: u32,
    },
    /// Fallback cold-start IDR only when LTR slots are enabled (`>= 1`) and no slot has been ACKed yet.
    ColdStartIdrFallback,
}

#[derive(Debug, Clone)]
pub struct LtrSlotTracker {
    active_slots: u8,
    emitted_slot_frame: [Option<u32>; MAX_LTR_SLOTS],
    confirmed_slot_frame: [Option<u32>; MAX_LTR_SLOTS],
    acked_slot: Option<(u8, u32)>,
    next_emit_slot: u8,
    last_allocated_frame: Option<(u32, u8)>,
}

impl Default for LtrSlotTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl LtrSlotTracker {
    pub fn new() -> Self {
        Self::with_max_slots(DEFAULT_LTR_SLOTS)
    }

    pub fn with_max_slots(active_slots: u8) -> Self {
        Self {
            active_slots: active_slots.min(MAX_LTR_SLOTS as u8),
            emitted_slot_frame: [None; MAX_LTR_SLOTS],
            confirmed_slot_frame: [None; MAX_LTR_SLOTS],
            acked_slot: None,
            next_emit_slot: 0,
            last_allocated_frame: None,
        }
    }

    #[inline]
    pub fn active_slots(&self) -> u8 {
        self.active_slots
    }

    #[inline]
    pub fn acked_slot(&self) -> Option<(u8, u32)> {
        self.acked_slot
    }

    #[inline]
    pub fn confirmed_frame_for_slot(&self, slot: u8) -> Option<u32> {
        self.confirmed_slot_frame
            .get(slot as usize)
            .copied()
            .flatten()
    }

    #[inline]
    pub fn valid_confirmed_slots_mask(&self) -> u8 {
        let mut mask = 0u8;
        for (idx, opt) in self.confirmed_slot_frame.iter().enumerate() {
            if opt.is_some() {
                mask |= 1u8 << idx;
            }
        }
        mask
    }

    #[inline]
    pub fn emitted_frame_for_slot(&self, slot: u8) -> Option<u32> {
        self.emitted_slot_frame
            .get(slot as usize)
            .copied()
            .flatten()
    }

    #[inline]
    fn recompute_best_acked_slot(&mut self) {
        let limit = (self.active_slots as usize).min(MAX_LTR_SLOTS);
        let mut best: Option<(u8, u32)> = None;
        for (idx, opt_fid) in self.confirmed_slot_frame[..limit].iter().enumerate() {
            if let Some(fid) = *opt_fid
                && self.emitted_slot_frame[idx] == Some(fid)
            {
                match best {
                    None => best = Some((idx as u8, fid)),
                    Some((_, best_fid)) if seq_ge_u32(fid, best_fid) => {
                        best = Some((idx as u8, fid));
                    }
                    _ => {}
                }
            }
        }
        self.acked_slot = best;
    }

    /// Immediately clears all server confirmed LTR slots when authoritative client feedback
    /// reports `LTR_CTRL_HAS_ACKED_LTR == 0`.
    #[inline]
    pub fn clear_acked_slot(&mut self) {
        self.confirmed_slot_frame = [None; MAX_LTR_SLOTS];
        self.acked_slot = None;
    }

    pub fn set_active_slots(&mut self, active_slots: u8) {
        let clamped = active_slots.min(MAX_LTR_SLOTS as u8);
        if clamped != self.active_slots {
            self.active_slots = clamped;
            self.reset_for_new_epoch();
        }
    }

    pub fn reset_for_new_epoch(&mut self) {
        self.emitted_slot_frame = [None; MAX_LTR_SLOTS];
        self.confirmed_slot_frame = [None; MAX_LTR_SLOTS];
        self.acked_slot = None;
        self.next_emit_slot = 0;
        self.last_allocated_frame = None;
    }

    #[inline]
    pub(crate) fn choose_next_writable_slot(&self) -> u8 {
        if self.active_slots == 0 {
            return 0;
        }
        let mut cand = self.next_emit_slot % self.active_slots;
        if self.active_slots >= 2
            && let Some((pinned, _)) = self.acked_slot
            && cand == pinned
        {
            cand = (cand + 1) % self.active_slots;
        }
        cand
    }

    pub fn record_server_ltr_emitted(&mut self, frame_id: u32) -> u8 {
        if self.active_slots == 0 {
            return 0;
        }
        if let Some((prev_fid, prev_slot)) = self.last_allocated_frame
            && prev_fid == frame_id
        {
            return prev_slot;
        }
        let slot = self.choose_next_writable_slot();
        if self.confirmed_slot_frame[slot as usize].is_some_and(|fid| fid != frame_id) {
            self.confirmed_slot_frame[slot as usize] = None;
        }
        self.emitted_slot_frame[slot as usize] = Some(frame_id);
        self.last_allocated_frame = Some((frame_id, slot));
        // Fall back to any surviving confirmed secondary slot instead of dropping to `None`!
        self.recompute_best_acked_slot();
        let mut next = (slot + 1) % self.active_slots;
        if self.active_slots >= 2
            && let Some((pinned, _)) = self.acked_slot
            && next == pinned
        {
            next = (next + 1) % self.active_slots;
        }
        self.next_emit_slot = next;
        slot
    }

    /// Applies an authoritative client LTR state report including the `bits[3:2]` `valid_slots_low2`
    /// DPB bitmask so surviving secondary confirmed slots (`slot 0` or `slot 1`) remain retained!
    pub fn apply_authoritative_client_ltr_state_with_mask(
        &mut self,
        has_acked_ltr: bool,
        slot: u8,
        frame_id: u32,
        valid_slots_low2: u8,
    ) {
        if !has_acked_ltr || self.active_slots == 0 || slot >= self.active_slots {
            self.clear_acked_slot();
            return;
        }
        let eff_low2 = (valid_slots_low2 & 0x03) | if slot < 2 { 1u8 << slot } else { 0 };
        for s in 0..2usize.min(self.active_slots as usize) {
            if (eff_low2 & (1u8 << s)) == 0 {
                self.confirmed_slot_frame[s] = None;
            } else if self.confirmed_slot_frame[s].is_none()
                && s != (slot as usize)
                && let Some(emitted_fid) = self.emitted_slot_frame[s]
            {
                self.confirmed_slot_frame[s] = Some(emitted_fid);
            }
        }
        if self.emitted_slot_frame[slot as usize] == Some(frame_id) {
            self.confirmed_slot_frame[slot as usize] = Some(frame_id);
        } else {
            self.confirmed_slot_frame[slot as usize] = None;
        }
        self.recompute_best_acked_slot();
        if let Some((pinned, _)) = self.acked_slot
            && self.active_slots >= 2
            && self.next_emit_slot == pinned
        {
            self.next_emit_slot = (pinned + 1) % self.active_slots;
        }
    }

    pub fn apply_authoritative_client_ltr_state(
        &mut self,
        has_acked_ltr: bool,
        slot: u8,
        frame_id: u32,
    ) {
        let mask = if has_acked_ltr && slot < 2 {
            1u8 << slot
        } else {
            0
        };
        self.apply_authoritative_client_ltr_state_with_mask(has_acked_ltr, slot, frame_id, mask);
    }

    /// Legacy non-authoritative LTR ACK (retains monotonic `seq_ge_u32` guard for packets without `0x10`).
    pub fn record_client_ltr_ack(&mut self, slot: u8, frame_id: u32) {
        if self.active_slots == 0 || slot >= self.active_slots {
            return;
        }
        if let Some((_, prev_acked_fid)) = self.acked_slot
            && !seq_ge_u32(frame_id, prev_acked_fid)
        {
            return;
        }
        if let Some(expected) = self.emitted_slot_frame[slot as usize] {
            if expected == frame_id {
                self.confirmed_slot_frame[slot as usize] = Some(frame_id);
            }
        } else {
            self.emitted_slot_frame[slot as usize] = Some(frame_id);
            self.confirmed_slot_frame[slot as usize] = Some(frame_id);
        }
        self.recompute_best_acked_slot();
        if self.active_slots >= 2
            && let Some((pinned, _)) = self.acked_slot
            && self.next_emit_slot == pinned
        {
            self.next_emit_slot = (pinned + 1) % self.active_slots;
        }
    }

    pub fn plan_loss_recovery(
        &self,
        single_frame_vbv_bytes: u32,
        congested: bool,
    ) -> LossRecoveryAction {
        if self.active_slots == 0 {
            return LossRecoveryAction::RequestIntraRefreshWave {
                wave_frames: 6,
                single_frame_vbv_bytes: single_frame_vbv_bytes.max(8_000),
            };
        }
        match self.acked_slot {
            Some((slot, frame_id)) => {
                let cap = if congested {
                    single_frame_vbv_bytes
                } else {
                    (single_frame_vbv_bytes as u64 * 135 / 100) as u32
                };
                LossRecoveryAction::EncodeLtrRepairPFrame {
                    ltr_slot: slot,
                    ltr_frame_id: frame_id,
                    max_repair_bytes: cap.max(8_000),
                }
            }
            None => LossRecoveryAction::ColdStartIdrFallback,
        }
    }
}
