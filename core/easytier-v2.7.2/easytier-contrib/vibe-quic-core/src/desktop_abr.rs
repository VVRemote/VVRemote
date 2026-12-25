//! Unified Rust Desktop `0-FPS` Stillness Gate (`DesktopIdleGate`), Zero-Copy ROI QP Map Builder,
//! Low-Latency SPS VUI Calculator (`SpsVuiLowLatencyParams`), and Unified `CursorLruByteTracker` Re-export.

pub use crate::channels::{
    CursorShapeLruTracker as CursorLruByteTracker, MAX_CURSOR_LRU_BYTES as CURSOR_LRU_RAW_CAP_BYTES,
    MAX_CURSOR_LRU_ENTRIES as CURSOR_LRU_MAX_SLOTS,
};
use crate::seq_arith::{seq_ge_u32, seq_gt_u32};

const DEFAULT_IDLE_GRACE_US: u64 = 120_000;
const MIN_PTO_US: u64 = 25_000;
const MAX_BASE_PTO_US: u64 = 250_000;
const MAX_TAIL_PTO_RETRIES: u8 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum DesktopIdlePhase {
    ActiveStream = 0,
    GraceCountdown = 1,
    TailConfirmWait = 2,
    DeepSleepZeroFps = 3,
}

/// Distinguishes genuine static desktop (`Healthy` + `dirty_rect_count == 0`) from Windows Secure
/// Desktop (`Winlogon` / UAC / Lock screen `DXGI_ERROR_ACCESS_LOST`) and UIPI elevated foreground windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum DesktopCaptureHealth {
    #[default]
    Healthy = 0,
    AccessLostSecureDesktop = 1,
    ElevatedForegroundUipiBlocked = 2,
}

impl DesktopCaptureHealth {
    #[inline]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::AccessLostSecureDesktop,
            2 => Self::ElevatedForegroundUipiBlocked,
            _ => Self::Healthy,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IdleGateTickInput {
    pub now_us: u64,
    pub dirty_rect_count: u32,
    pub srtt_us: u64,
    pub client_has_decoded: bool,
    pub client_last_decoded_frame_id: u32,
    pub loss_repair_requested: bool,
    pub acked_ltr_slot: Option<u8>,
    pub capture_health: DesktopCaptureHealth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdleGateTickOutput {
    pub phase: DesktopIdlePhase,
    pub should_encode_frame: bool,
    pub wakeup_from_deep_sleep: bool,
    pub force_ltr_repair_pto: bool,
    pub pto_ref_ltr_slot: Option<u8>,
    pub force_intra_fallback: bool,
    pub min_parity_shards: u8,
    pub privilege_blocked_kind: u8,
    pub anchor_still_frame_id: Option<u32>,
    pub latest_emitted_frame_id: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct DesktopIdleGate {
    phase: DesktopIdlePhase,
    grace_duration_us: u64,
    grace_started_us: u64,
    anchor_still_frame_id: Option<u32>,
    latest_emitted_frame_id: Option<u32>,
    client_confirmed_frame_id: Option<u32>,
    pto_deadline_us: u64,
    pto_retry_count: u8,
}

impl Default for DesktopIdleGate {
    fn default() -> Self {
        Self::new(DEFAULT_IDLE_GRACE_US)
    }
}

impl DesktopIdleGate {
    pub fn new(grace_duration_us: u64) -> Self {
        Self {
            phase: DesktopIdlePhase::ActiveStream,
            grace_duration_us: grace_duration_us.max(16_000),
            grace_started_us: 0,
            anchor_still_frame_id: None,
            latest_emitted_frame_id: None,
            client_confirmed_frame_id: None,
            pto_deadline_us: 0,
            pto_retry_count: 0,
        }
    }

    #[inline]
    pub fn phase(&self) -> DesktopIdlePhase {
        self.phase
    }
    #[inline]
    pub fn anchor_still_frame_id(&self) -> Option<u32> {
        self.anchor_still_frame_id
    }
    #[inline]
    pub fn latest_emitted_frame_id(&self) -> Option<u32> {
        self.latest_emitted_frame_id
    }

    pub fn notify_frame_emitted(&mut self, frame_id: u32, is_dirty_content: bool) {
        self.latest_emitted_frame_id = Some(frame_id);
        if is_dirty_content || self.anchor_still_frame_id.is_none() {
            self.anchor_still_frame_id = Some(frame_id);
        }
    }

    #[inline]
    fn compute_pto_us(srtt_us: u64, retry: u8) -> u64 {
        let base = ((srtt_us.max(4_000) * 3) / 2).clamp(MIN_PTO_US, MAX_BASE_PTO_US);
        base.saturating_mul(1u64 << (retry.min(4) as u32))
    }

    #[inline]
    fn client_confirmed_anchor(&self) -> bool {
        match (self.client_confirmed_frame_id, self.anchor_still_frame_id) {
            (Some(c_fid), Some(anchor_fid)) => seq_ge_u32(c_fid, anchor_fid),
            (_, None) => true,
            (None, Some(_)) => false,
        }
    }

    #[inline]
    fn make_out(
        &self,
        encode: bool,
        wake: bool,
        pto: bool,
        ref_slot: Option<u8>,
        intra: bool,
        parity: u8,
    ) -> IdleGateTickOutput {
        IdleGateTickOutput {
            phase: self.phase,
            should_encode_frame: encode,
            wakeup_from_deep_sleep: wake,
            force_ltr_repair_pto: pto,
            pto_ref_ltr_slot: ref_slot,
            force_intra_fallback: intra,
            min_parity_shards: parity,
            privilege_blocked_kind: 0,
            anchor_still_frame_id: self.anchor_still_frame_id,
            latest_emitted_frame_id: self.latest_emitted_frame_id,
        }
    }

    pub fn step(&mut self, input: IdleGateTickInput) -> IdleGateTickOutput {
        if input.client_has_decoded {
            self.client_confirmed_frame_id = match self.client_confirmed_frame_id {
                Some(prev) if !seq_gt_u32(input.client_last_decoded_frame_id, prev) => Some(prev),
                _ => Some(input.client_last_decoded_frame_id),
            };
        }
        if input.capture_health != DesktopCaptureHealth::Healthy {
            let was_sleep = self.phase == DesktopIdlePhase::DeepSleepZeroFps;
            self.phase = DesktopIdlePhase::ActiveStream;
            self.pto_retry_count = 0;
            self.pto_deadline_us = 0;
            let can_encode =
                input.capture_health == DesktopCaptureHealth::ElevatedForegroundUipiBlocked
                    && (input.dirty_rect_count > 0 || input.loss_repair_requested);
            let mut out = self.make_out(can_encode, was_sleep, false, None, false, 0);
            out.privilege_blocked_kind = input.capture_health as u8;
            return out;
        }
        if input.dirty_rect_count > 0 || input.loss_repair_requested {
            let was_sleep = self.phase == DesktopIdlePhase::DeepSleepZeroFps;
            self.phase = DesktopIdlePhase::ActiveStream;
            self.pto_retry_count = 0;
            self.pto_deadline_us = 0;
            let r_slot = input
                .loss_repair_requested
                .then_some(input.acked_ltr_slot)
                .flatten();
            let intra = input.loss_repair_requested && input.acked_ltr_slot.is_none();
            return self.make_out(
                true,
                was_sleep,
                input.loss_repair_requested,
                r_slot,
                intra,
                u8::from(input.loss_repair_requested),
            );
        }

        match self.phase {
            DesktopIdlePhase::ActiveStream => {
                self.phase = DesktopIdlePhase::GraceCountdown;
                self.grace_started_us = input.now_us;
                if self.anchor_still_frame_id.is_none() {
                    self.anchor_still_frame_id = self.latest_emitted_frame_id;
                }
                self.make_out(true, false, false, None, false, 0)
            }
            DesktopIdlePhase::GraceCountdown => {
                if input.now_us.saturating_sub(self.grace_started_us) < self.grace_duration_us {
                    return self.make_out(true, false, false, None, false, 0);
                }
                if self.client_confirmed_anchor() {
                    self.phase = DesktopIdlePhase::DeepSleepZeroFps;
                    self.pto_retry_count = 0;
                    return self.make_out(false, false, false, None, false, 0);
                }
                self.phase = DesktopIdlePhase::TailConfirmWait;
                self.pto_retry_count = 0;
                self.pto_deadline_us = input.now_us + Self::compute_pto_us(input.srtt_us, 0);
                self.make_out(false, false, false, None, false, 0)
            }
            DesktopIdlePhase::TailConfirmWait => {
                if self.client_confirmed_anchor() {
                    self.phase = DesktopIdlePhase::DeepSleepZeroFps;
                    self.pto_retry_count = 0;
                    return self.make_out(false, false, false, None, false, 0);
                }
                if input.now_us >= self.pto_deadline_us {
                    if self.pto_retry_count >= MAX_TAIL_PTO_RETRIES {
                        self.phase = DesktopIdlePhase::DeepSleepZeroFps;
                        return self.make_out(false, false, false, None, false, 0);
                    }
                    let retry_idx = self.pto_retry_count;
                    self.pto_retry_count += 1;
                    self.pto_deadline_us =
                        input.now_us + Self::compute_pto_us(input.srtt_us, retry_idx + 1);
                    return self.make_out(
                        true,
                        false,
                        true,
                        input.acked_ltr_slot,
                        input.acked_ltr_slot.is_none(),
                        1,
                    );
                }
                self.make_out(false, false, false, None, false, 0)
            }
            DesktopIdlePhase::DeepSleepZeroFps => {
                self.make_out(false, false, false, None, false, 0)
            }
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoiDirtyRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

pub struct RoiQpMapBuilder;

impl RoiQpMapBuilder {
    pub const QP_DELTA_CURSOR_FOCUS: i8 = -6;
    pub const QP_DELTA_DIRTY_TEXT: i8 = -4;
    pub const QP_DELTA_STATIC_BG: i8 = 2;

    #[inline]
    pub fn grid_dimensions(frame_width: u32, frame_height: u32, block_size: u32) -> (usize, usize) {
        let bs = block_size.max(8) as usize;
        (
            (frame_width.max(1) as usize).div_ceil(bs),
            (frame_height.max(1) as usize).div_ceil(bs),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn write_qp_map(
        frame_width: u32,
        frame_height: u32,
        block_size: u32,
        cursor_xy: Option<(i32, i32)>,
        cursor_radius_px: u32,
        dirty_rects: &[RoiDirtyRect],
        out_map: &mut [i8],
    ) -> Result<usize, String> {
        let bs = block_size.max(8);
        let (cols, rows) = Self::grid_dimensions(frame_width, frame_height, bs);
        let total = cols
            .checked_mul(rows)
            .ok_or_else(|| "ROI grid overflow".to_string())?;
        if out_map.len() < total {
            return Err(format!("ROI buffer too small: {} < {}", out_map.len(), total));
        }
        out_map[..total].fill(Self::QP_DELTA_STATIC_BG);

        for rect in dirty_rects {
            if rect.width == 0 || rect.height == 0 {
                continue;
            }
            let (c0, r0) = (
                ((rect.x / bs) as usize).min(cols),
                ((rect.y / bs) as usize).min(rows),
            );
            let c1 = (rect.x.saturating_add(rect.width).div_ceil(bs) as usize).min(cols);
            let r1 = (rect.y.saturating_add(rect.height).div_ceil(bs) as usize).min(rows);
            for r in r0..r1 {
                for cell in &mut out_map[r * cols + c0..r * cols + c1] {
                    *cell = (*cell).min(Self::QP_DELTA_DIRTY_TEXT);
                }
            }
        }
        if let Some((cx, cy)) = cursor_xy
            && cursor_radius_px > 0
        {
            let rad = (cursor_radius_px.min(65_535)) as i64;
            let (cx64, cy64, bs64) = (cx as i64, cy as i64, bs as i64);
            let (r_sq, half) = (rad * rad, bs64 / 2);
            let min_c = (((cx64 - rad).max(0) as u64 / (bs as u64)) as usize).min(cols);
            let max_c = (((cx64 + rad).max(0) as u64).div_ceil(bs as u64) as usize).min(cols);
            let min_r = (((cy64 - rad).max(0) as u64 / (bs as u64)) as usize).min(rows);
            let max_r = (((cy64 + rad).max(0) as u64).div_ceil(bs as u64) as usize).min(rows);
            for r in min_r..max_r {
                let dy = (r as i64) * bs64 + half - cy64;
                for c in min_c..max_c {
                    let dx = (c as i64) * bs64 + half - cx64;
                    if dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy)) <= r_sq {
                        out_map[r * cols + c] = Self::QP_DELTA_CURSOR_FOCUS;
                    }
                }
            }
        }
        Ok(total)
    }

    #[allow(clippy::too_many_arguments)]
    pub unsafe fn write_qp_map_raw(
        frame_width: u32,
        frame_height: u32,
        block_size: u32,
        cursor_xy: Option<(i32, i32)>,
        cursor_radius_px: u32,
        dirty_rects: &[RoiDirtyRect],
        out_ptr: *mut i8,
        out_cap: usize,
    ) -> Result<usize, String> {
        if out_ptr.is_null() || out_cap > isize::MAX as usize {
            return Err("out_ptr is null or out_cap exceeds isize::MAX".to_string());
        }
        let buf = unsafe { std::slice::from_raw_parts_mut(out_ptr, out_cap) };
        Self::write_qp_map(
            frame_width,
            frame_height,
            block_size,
            cursor_xy,
            cursor_radius_px,
            dirty_rects,
            buf,
        )
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpsVuiLowLatencyParams {
    pub bitstream_restriction_flag: u8,
    pub motion_vectors_over_pic_boundaries_flag: u8,
    pub max_bytes_per_pic_denom: u8,
    pub max_bits_per_mb_denom: u8,
    pub log2_max_mv_length_horizontal: u8,
    pub log2_max_mv_length_vertical: u8,
    pub num_reorder_frames: u8,
    pub max_dec_frame_buffering: u8,
}

impl SpsVuiLowLatencyParams {
    #[inline]
    pub const fn compute(active_ltr_slots: u32) -> Self {
        let clamped_ltr = if active_ltr_slots > 4 {
            4
        } else {
            active_ltr_slots as u8
        };
        Self {
            bitstream_restriction_flag: 1,
            motion_vectors_over_pic_boundaries_flag: 1,
            max_bytes_per_pic_denom: 0,
            max_bits_per_mb_denom: 0,
            log2_max_mv_length_horizontal: 15,
            log2_max_mv_length_vertical: 15,
            num_reorder_frames: 0,
            max_dec_frame_buffering: clamped_ltr + 1,
        }
    }
}
