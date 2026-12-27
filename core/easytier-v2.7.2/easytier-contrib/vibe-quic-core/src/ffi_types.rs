use std::ffi::{CStr, CString, c_char};
use std::ops::{Deref, DerefMut};
use std::sync::atomic::Ordering;

use crate::crypto_pair::VibeIdentity;
use crate::gcc::{BandwidthUsageState, LossRecoveryAction, VibeAbrDecision};
use crate::{IDENTITIES, NEXT_HANDLE_ID, ffi_catch};

/// 64-byte L1d cache-line alignment wrapper (`PERF-R3-04`) eliminating false sharing across
/// concurrent QUIC TX packetizer, RX datagram dispatcher, and FFI consumer threads.
#[repr(align(64))]
#[derive(Debug, Clone, Copy, Default)]
pub struct CachePadded<T>(pub T);

impl<T> CachePadded<T> {
    #[inline]
    pub const fn new(val: T) -> Self {
        Self(val)
    }
}

impl<T> Deref for CachePadded<T> {
    type Target = T;
    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> DerefMut for CachePadded<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VibeCAbrDecision {
    pub state: i32,
    pub target_max_bitrate_kbps: u32,
    pub min_floor_bitrate_kbps: u32,
    pub recommended_encoder_bitrate_kbps: u32,
    pub single_frame_vbv_bytes: u32,
    pub recommended_fec_pct: u8,
    pub recovery_kind: u8,
    pub repair_ltr_slot: u8,
    pub next_ltr_mark_slot: u8,
    pub repair_ltr_frame_id: u32,
    pub observed_recv_rate_kbps: u32,
    pub trendline_slope_x1000: i32,
    pub gamma_x1000: i32,
    pub loss_permille: u32,
}
const _: () = assert!(std::mem::size_of::<VibeCAbrDecision>() == 44);

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VibeCE2eDiagnostic {
    pub frame_id: u32,
    pub host_capture_dur_us: u32,
    pub host_encode_queue_us: u32,
    pub host_encode_dur_us: u32,
    pub host_pacer_hold_us: u32,
    pub calibrated_net_flight_us: u32,
    pub net_jitter_above_min_us: u32,
    pub client_reassembly_us: u32,
    pub client_decode_queue_us: u32,
    pub client_decode_dur_us: u32,
    pub total_glass_to_glass_us: u32,
    pub bottleneck_origin: u8,
    pub reserved_pad: [u8; 3],
}
const _: () = assert!(std::mem::size_of::<VibeCE2eDiagnostic>() == 48);

/// Cross-language 20-byte C-ABI uplink mic descriptor (`vibe_quic_ffi.h:121-132`), exposing
/// `flags` (`MIC_FLAG_*`, including `MIC_FLAG_CODEC_G711_VM = 0x10`) at offset 10.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VibeCUplinkMicInfo {
    pub mic_seq: u16,
    pub bypass_host_software_aec: u8,
    pub has_matched_downlink_ref: u8,
    pub matched_downlink_ref_seq: u32,
    pub matched_downlink_rms_q15: u16,
    pub flags: u8,
    pub reserved_pad: u8,
    pub effective_filter_tail_us: u32,
    pub opus_len: u32,
}
const _: () = assert!(std::mem::size_of::<VibeCUplinkMicInfo>() == 20);

/// Cross-language 20-byte C-ABI server gamepad snapshot event (`vibe_quic_ffi.h:149-161`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VibeCServerGamepadEvent {
    pub button_flags: u32,
    pub lx: i16,
    pub ly: i16,
    pub rx: i16,
    pub ry: i16,
    pub controller_id: u8,
    pub lt: u8,
    pub rt: u8,
    pub track_id: u8,
    pub reserved: u32,
}
const _: () = assert!(std::mem::size_of::<VibeCServerGamepadEvent>() == 20);

/// Cross-language 40-byte C-ABI live session start/reconfigure notification (`vibe_quic_ffi.h:163-178`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VibeCReconfigureEvent {
    pub width: u32,
    pub height: u32,
    pub fps_x100: u32,
    pub target_max_bitrate_kbps: u32,
    pub min_floor_bitrate_kbps: u32,
    pub codec: u32,
    pub bit_depth: u32,
    pub chroma_subsampling: u32,
    pub host_dpi_scale_percent: u32,
    pub track_id: u8,
    pub enable_hdr10: u8,
    pub refresh_tier: u8,
    pub reserved: u8,
}
const _: () = assert!(std::mem::size_of::<VibeCReconfigureEvent>() == 40);

impl From<VibeAbrDecision> for VibeCAbrDecision {
    fn from(d: VibeAbrDecision) -> Self {
        let (recovery_kind, repair_ltr_slot, repair_ltr_frame_id) = match d.recovery_action {
            LossRecoveryAction::None => (0, 0, 0),
            LossRecoveryAction::EncodeLtrRepairPFrame {
                ltr_slot,
                ltr_frame_id,
                ..
            } => (1, ltr_slot, ltr_frame_id),
            LossRecoveryAction::ColdStartIdrFallback => (2, 0, 0),
            LossRecoveryAction::RequestIntraRefreshWave { wave_frames, .. } => (3, wave_frames, 0),
        };
        Self {
            state: match d.state {
                BandwidthUsageState::Normal => 0,
                BandwidthUsageState::Underusing => 1,
                BandwidthUsageState::Overusing => 2,
            },
            target_max_bitrate_kbps: d.target_max_bitrate_kbps,
            min_floor_bitrate_kbps: d.min_floor_bitrate_kbps,
            recommended_encoder_bitrate_kbps: d.recommended_encoder_bitrate_kbps,
            single_frame_vbv_bytes: d.single_frame_vbv_bytes,
            recommended_fec_pct: d.recommended_fec_pct,
            recovery_kind,
            repair_ltr_slot,
            next_ltr_mark_slot: d.next_ltr_mark_slot,
            repair_ltr_frame_id,
            observed_recv_rate_kbps: d.observed_recv_rate_kbps,
            trendline_slope_x1000: (d.trendline_slope * 1000.0).round() as i32,
            gamma_x1000: (d.adaptive_threshold_gamma * 1000.0).round() as i32,
            loss_permille: (d.loss_ratio * 1000.0).round() as u32,
        }
    }
}

pub(crate) fn cstr_to_string(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    Some(unsafe { CStr::from_ptr(ptr).to_string_lossy().into_owned() })
}

/// Strictly validates UTF-8 via `CStr::to_str()`, rejecting truncated/malformed sequences (zero `U+FFFD` injection).
pub(crate) fn cstr_to_string_strict_utf8(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    unsafe { CStr::from_ptr(ptr) }
        .to_str()
        .ok()
        .map(str::to_owned)
}

pub(crate) fn string_to_c_ptr(s: &str) -> *mut c_char {
    CString::new(s.replace('\0', " "))
        .unwrap_or_default()
        .into_raw()
}

#[unsafe(no_mangle)]
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub extern "C" fn vibe_free_string(ptr: *mut c_char) {
    if ptr.is_null() {
        return;
    }
    ffi_catch!((), || unsafe {
        let _ = CString::from_raw(ptr);
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_identity_generate(
    common_name: *const c_char,
    out_ed25519_pubkey_hex: *mut *mut c_char,
) -> u64 {
    ffi_catch!(0, || {
        let cn = cstr_to_string(common_name).unwrap_or_else(|| "vibe-node".to_string());
        let Ok(id) = VibeIdentity::generate(&cn) else {
            return 0;
        };
        if !out_ed25519_pubkey_hex.is_null() {
            unsafe {
                *out_ed25519_pubkey_hex = string_to_c_ptr(&id.ed25519_pubkey_hex());
            }
        }
        let handle = NEXT_HANDLE_ID.fetch_add(1, Ordering::Relaxed);
        IDENTITIES.insert(handle, id);
        handle
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_identity_generate_or_load(
    common_name: *const c_char,
    saved_pkcs8_hex: *const c_char,
    out_ed25519_pubkey_hex: *mut *mut c_char,
    out_pkcs8_hex: *mut *mut c_char,
) -> u64 {
    ffi_catch!(0, || {
        let cn = cstr_to_string(common_name).unwrap_or_else(|| "vibe-node".to_string());
        let saved = cstr_to_string(saved_pkcs8_hex).unwrap_or_default();
        let id = if !saved.trim().is_empty()
            && let Ok(restored) = VibeIdentity::from_pkcs8_hex(&cn, saved.trim())
        {
            restored
        } else {
            let Ok(fresh) = VibeIdentity::generate(&cn) else {
                return 0;
            };
            fresh
        };
        if !out_ed25519_pubkey_hex.is_null() {
            unsafe {
                *out_ed25519_pubkey_hex = string_to_c_ptr(&id.ed25519_pubkey_hex());
            }
        }
        if !out_pkcs8_hex.is_null() {
            unsafe {
                *out_pkcs8_hex = string_to_c_ptr(&id.pkcs8_der_hex());
            }
        }
        let handle = NEXT_HANDLE_ID.fetch_add(1, Ordering::Relaxed);
        IDENTITIES.insert(handle, id);
        handle
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_identity_destroy(handle: u64) {
    ffi_catch!((), || {
        IDENTITIES.remove(&handle);
        crate::pin_wait::cancel(handle);
    });
}
