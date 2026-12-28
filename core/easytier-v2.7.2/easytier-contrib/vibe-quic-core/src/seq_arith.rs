//! RFC 1982 Serial Number Arithmetic for `u16` (`mic_seq` 10.9-min wraparound),
//! `u32` (`tw_seq`, `downlink_audio_seq`, `frame_id`, `input_seq`, `feedback_seq`),
//! 4-bit `media_epoch_low4` (`0..=15`), and cyclic 253-state `wire_path_epoch` (`1..=253`,
//! delegating directly to `crate::net_policy::VspEpochRingPolicy`).

use crate::net_policy::VspEpochRingPolicy;

/// Returns `true` iff `s1` is strictly newer than `s2` in 16-bit RFC 1982 serial space.
#[inline]
pub const fn seq_gt_u16(s1: u16, s2: u16) -> bool {
    seq_diff_u16(s1, s2) > 0
}

/// Returns `true` iff `s1` is newer than or equal to `s2` in 16-bit RFC 1982 serial space.
#[inline]
pub const fn seq_ge_u16(s1: u16, s2: u16) -> bool {
    seq_diff_u16(s1, s2) >= 0
}

/// Signed forward distance `s1 - s2` in 16-bit RFC 1982 serial space (`[-32768, +32767]`).
#[inline]
pub const fn seq_diff_u16(s1: u16, s2: u16) -> i16 {
    s1.wrapping_sub(s2) as i16
}

/// Returns `true` iff `s1` is strictly newer than `s2` in 32-bit RFC 1982 serial space.
#[inline]
pub const fn seq_gt_u32(s1: u32, s2: u32) -> bool {
    seq_diff_u32(s1, s2) > 0
}

/// Returns `true` iff `s1` is newer than or equal to `s2` in 32-bit RFC 1982 serial space.
#[inline]
pub const fn seq_ge_u32(s1: u32, s2: u32) -> bool {
    seq_diff_u32(s1, s2) >= 0
}

/// Signed forward distance `s1 - s2` in 32-bit RFC 1982 serial space.
#[inline]
pub const fn seq_diff_u32(s1: u32, s2: u32) -> i32 {
    s1.wrapping_sub(s2) as i32
}

/// Steps backward by `step_back` sequence numbers across the `0` wraparound boundary
/// (replacing `saturating_sub`, which falsely clamps to `0` near `u32` wraparound).
#[inline]
pub const fn seq_step_back_u32(seq: u32, step_back: u32) -> u32 {
    seq.wrapping_sub(step_back)
}

/// Returns `true` iff 4-bit `candidate` (`0..=15`) is strictly newer than `current` (`0..=15`)
/// in modular 4-bit RFC 1982 serial space (forward half-window `1..=7`).
#[inline]
pub const fn epoch4_is_newer(candidate: u8, current: u8) -> bool {
    let diff = (candidate & 0x0F).wrapping_sub(current & 0x0F) & 0x0F;
    diff >= 1 && diff <= 7
}

/// Delegates 253-state `wire_path_epoch` half-ring comparison (`0..=126` forward steps) to `VspEpochRingPolicy`.
#[inline]
pub const fn wire_epoch253_is_newer_or_eq(candidate: u8, current: u8) -> bool {
    VspEpochRingPolicy::is_newer_or_eq(candidate, current)
}

/// Delegates strict 253-state `wire_path_epoch` advance (`1..=126` forward steps) to `VspEpochRingPolicy`.
#[inline]
pub const fn wire_epoch253_is_newer(candidate: u8, current: u8) -> bool {
    VspEpochRingPolicy::is_strictly_newer(candidate, current)
}

/// Computes exact loss-proof mouse delta from 32-bit wrapping cumulative coordinates.
#[derive(Debug, Clone, Copy, Default)]
pub struct CumulativePointerTracker {
    initialized: bool,
    last_seq: u32,
    last_accum_x: i32,
    last_accum_y: i32,
}

impl CumulativePointerTracker {
    pub const fn new() -> Self {
        Self {
            initialized: false,
            last_seq: 0,
            last_accum_x: 0,
            last_accum_y: 0,
        }
    }

    pub fn accept(&mut self, input_seq: u32, accum_x: i32, accum_y: i32) -> Option<(i32, i32)> {
        if !self.initialized {
            self.initialized = true;
            self.last_seq = input_seq;
            self.last_accum_x = accum_x;
            self.last_accum_y = accum_y;
            return Some((0, 0));
        }
        if !seq_gt_u32(input_seq, self.last_seq) {
            return None;
        }
        let dx = accum_x.wrapping_sub(self.last_accum_x);
        let dy = accum_y.wrapping_sub(self.last_accum_y);
        self.last_seq = input_seq;
        self.last_accum_x = accum_x;
        self.last_accum_y = accum_y;
        Some((dx, dy))
    }
}

#[test]
fn wrapped_serial_order_distinguishes_equal_and_half_range() {
    for (delta16, delta32, newer, equal_or_newer) in [
        (0, 0, false, true),
        (1, 1, true, true),
        (0x7fff, 0x7fff_ffff, true, true),
        (0x8000, 0x8000_0000, false, false),
        (u16::MAX, u32::MAX, false, false),
    ] {
        let a = u16::MAX.wrapping_add(delta16);
        assert_eq!(seq_gt_u16(a, u16::MAX), newer);
        assert_eq!(seq_ge_u16(a, u16::MAX), equal_or_newer);
        let b = u32::MAX.wrapping_add(delta32);
        assert_eq!(seq_gt_u32(b, u32::MAX), newer);
        assert_eq!(seq_ge_u32(b, u32::MAX), equal_or_newer);
    }
}
