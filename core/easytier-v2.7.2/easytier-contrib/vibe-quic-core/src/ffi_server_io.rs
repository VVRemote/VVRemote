//! Server media, input, key-sync, and IME C-ABI exports (`vibe_server_send_video_frame_packetized`,
//! 14-parameter SSOT `vibe_server_send_video_frame_packetized_ex`, `-22 (-EINVAL)` single-shard guard
//! on `vibe_server_send_video_shard`, `vibe_server_pop_input_event`, 20B `VibeCKeyStateSync` +
//! 4-parameter `vibe_server_pop_key_sync`, `vibe_server_take_pointer_delta_track`,
//! `vibe_server_pop_ime_event`, and `vibe_server_pop_uplink_mic`), with 100% non-null &
//! `<= isize::MAX as usize` byte-length validation before all raw slice operations.

use std::ffi::{c_char, c_int};

use crate::audio_duplex::SpatialAudioObject;
use crate::observability::VideoE2eTimingExt;
use crate::protocol::{VIDEO_FLAG_KEYFRAME, VIDEO_FLAG_LTR_MARK};
use crate::server_input::VibeCServerInputEvent;
use crate::{VibeCAbrDecision, VibeCUplinkMicInfo, ffi_catch, get_server, string_to_c_ptr};

/// POSIX `-EINVAL` (`-22`) returned for invalid shard geometry, oversized `> isize::MAX` lengths, or null non-empty output buffers.
pub const VIBE_ERR_EINVAL: c_int = -22;
/// POSIX `-ENOSPC` (`-28`) returned without popping front when caller's buffer capacity is too small.
pub const VIBE_ERR_ENOSPC: c_int = -28;

const MAX_SAFE_U32_SLICE_LEN: usize = (isize::MAX as usize) / std::mem::size_of::<u32>();

/// Cross-language C-ABI IME event metadata (`vibe_server_pop_ime_event`, 16B).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VibeCImeEvent {
    pub action: u32,
    pub track_id: u32,
    pub cursor_char_offset: i32,
    pub delete_before_chars: u32,
}
const _: () = assert!(std::mem::size_of::<VibeCImeEvent>() == 16);

/// Cross-language C-ABI keyboard state sync metadata (`vibe_quic_ffi.h:188-196`, 20B).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VibeCKeyStateSync {
    pub track_id: u32,
    pub sync_seq: u32,
    pub all_keys_up: u8,
    pub reserved_pad: [u8; 3],
    pub modifiers_mask: u32,
    pub pressed_vk_count: u32,
}
const _: () = assert!(std::mem::size_of::<VibeCKeyStateSync>() == 20);

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_send_video_frame_packetized(
    server_handle: u64,
    track_id: u8,
    frame_id: u32,
    frame_flags: u8,
    fec_pct: u8,
    frame_ptr: *const u8,
    frame_len: usize,
) -> c_int {
    unsafe {
        vibe_server_send_video_frame_packetized_ex(
            server_handle,
            track_id,
            frame_id,
            frame_flags,
            0,
            0,
            fec_pct,
            0,
            0,
            0,
            0,
            0,
            frame_ptr,
            frame_len,
        )
    }
}

/// 14-parameter SSOT video frame packetizer, passing explicit LTR reference override,
/// `min_parity_shards`, and host stage `VideoE2eTimingExt` timings.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn vibe_server_send_video_frame_packetized_ex(
    server_handle: u64,
    track_id: u8,
    frame_id: u32,
    frame_flags: u8,
    has_explicit_ref_slot: u8,
    explicit_ref_slot: u8,
    fec_pct: u8,
    min_parity_shards: u8,
    capture_dur_us: u32,
    encode_queue_us: u32,
    encode_dur_us: u32,
    pacer_hold_us: u32,
    frame_ptr: *const u8,
    frame_len: usize,
) -> c_int {
    ffi_catch!(-1, || {
        if frame_len > isize::MAX as usize {
            return VIBE_ERR_EINVAL;
        }
        if frame_ptr.is_null() && frame_len > 0 {
            return -1;
        }
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        let slice = if frame_len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(frame_ptr, frame_len) }
        };
        let mark_ltr = (frame_flags & VIDEO_FLAG_LTR_MARK) != 0;
        let explicit_ref = (has_explicit_ref_slot != 0).then_some(explicit_ref_slot & 0x03);
        send_video_frame_packetized_impl(
            &srv,
            track_id,
            frame_id,
            frame_flags,
            mark_ltr,
            None,
            explicit_ref,
            fec_pct,
            min_parity_shards,
            capture_dur_us,
            encode_queue_us,
            encode_dur_us,
            pacer_hold_us,
            slice,
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn send_video_frame_packetized_impl(
    srv: &crate::server::VibeQuicServer,
    track_id: u8,
    frame_id: u32,
    frame_flags: u8,
    mark_ltr: bool,
    explicit_mark_slot: Option<u8>,
    explicit_ref: Option<u8>,
    fec_pct: u8,
    min_parity_shards: u8,
    capture_dur_us: u32,
    encode_queue_us: u32,
    encode_dur_us: u32,
    pacer_hold_us: u32,
    slice: &[u8],
) -> c_int {
    let keyframe_floor = usize::from(fec_pct > 0 && (frame_flags & VIDEO_FLAG_KEYFRAME) != 0);
    let min_parity = usize::from(min_parity_shards).max(keyframe_floor);
    let timing = VideoE2eTimingExt {
        host_capture_dur_us: capture_dur_us,
        host_encode_queue_us: encode_queue_us,
        host_encode_dur_us: encode_dur_us,
        host_pacer_hold_us: pacer_hold_us,
    };
    match srv.send_video_frame_packetized_with_ltr(
        track_id,
        frame_id,
        frame_flags,
        mark_ltr,
        explicit_mark_slot,
        explicit_ref,
        Some(fec_pct),
        min_parity,
        Some(timing),
        &[],
        &[slice],
    ) {
        // Superseded reliable frames are not valid decoder references.
        Ok((_slot, stats)) if stats.total_wire_bytes == 0 => 0,
        Ok((_slot, stats)) => {
            let extra = if stats.used_uni_stream {
                min_parity
            } else {
                stats.total_parity_shards
            };
            (stats.total_data_shards + extra) as c_int
        }
        Err(_) => -1,
    }
}

/// Synchronizes server advertised and active LTR slot capacity with the active host encoder.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_set_encoder_ltr_slots(
    server_handle: u64,
    max_ltr_slots: u8,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        srv.set_encoder_ltr_slots(max_ltr_slots);
        0
    })
}

/// Encoder-synchronized video frame packetizer passing explicit encoder-reported mark and repair LTR slots.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn vibe_server_send_video_frame_packetized_ltr(
    server_handle: u64,
    track_id: u8,
    frame_id: u32,
    frame_flags: u8,
    has_explicit_mark_slot: u8,
    explicit_mark_slot: u8,
    has_explicit_ref_slot: u8,
    explicit_ref_slot: u8,
    fec_pct: u8,
    min_parity_shards: u8,
    capture_dur_us: u32,
    encode_queue_us: u32,
    encode_dur_us: u32,
    pacer_hold_us: u32,
    frame_ptr: *const u8,
    frame_len: usize,
) -> c_int {
    ffi_catch!(-1, || {
        if frame_len > isize::MAX as usize {
            return VIBE_ERR_EINVAL;
        }
        if frame_ptr.is_null() && frame_len > 0 {
            return -1;
        }
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        let slice = if frame_len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(frame_ptr, frame_len) }
        };
        let mark_ltr = (frame_flags & VIDEO_FLAG_LTR_MARK) != 0;
        let explicit_mark = (has_explicit_mark_slot != 0).then_some(explicit_mark_slot);
        let explicit_ref = (has_explicit_ref_slot != 0).then_some(explicit_ref_slot);
        send_video_frame_packetized_impl(
            &srv,
            track_id,
            frame_id,
            frame_flags,
            mark_ltr,
            explicit_mark,
            explicit_ref,
            fec_pct,
            min_parity_shards,
            capture_dur_us,
            encode_queue_us,
            encode_dur_us,
            pacer_hold_us,
            slice,
        )
    })
}

/// Single-shard C-ABI video sender; rejects `data_shards != 1 || shard_idx != 0` with `-22 (-EINVAL)`
/// so multi-shard callers cannot emit un-enveloped payloads lacking the 4-byte `exact_len` prefix!
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_send_video_shard(
    server_handle: u64,
    frame_id: u32,
    shard_idx: u16,
    data_shards: u16,
    flags: u8,
    mark_as_ltr: u8,
    payload_ptr: *const u8,
    payload_len: usize,
) -> c_int {
    ffi_catch!(-1, || {
        if data_shards != 1 || shard_idx != 0 || payload_len > isize::MAX as usize {
            return VIBE_ERR_EINVAL;
        }
        if payload_ptr.is_null() && payload_len > 0 {
            return -1;
        }
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        let slice = if payload_len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(payload_ptr, payload_len) }
        };
        match srv.send_video_frame_packetized_with_fec(
            0,
            frame_id,
            flags,
            mark_as_ltr != 0,
            None,
            Some(0),
            0,
            None,
            &[],
            &[slice],
        ) {
            Ok((slot, _)) => slot as c_int,
            Err(_) => -1,
        }
    })
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn vibe_server_send_video_shard_timed(
    server_handle: u64,
    frame_id: u32,
    shard_idx: u16,
    data_shards: u16,
    flags: u8,
    mark_as_ltr: u8,
    capture_dur_us: u32,
    encode_queue_us: u32,
    encode_dur_us: u32,
    pacer_hold_us: u32,
    payload_ptr: *const u8,
    payload_len: usize,
) -> c_int {
    ffi_catch!(-1, || {
        if data_shards != 1 || shard_idx != 0 || payload_len > isize::MAX as usize {
            return VIBE_ERR_EINVAL;
        }
        if payload_ptr.is_null() && payload_len > 0 {
            return -1;
        }
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        let slice = if payload_len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(payload_ptr, payload_len) }
        };
        let timing = VideoE2eTimingExt {
            host_capture_dur_us: capture_dur_us,
            host_encode_queue_us: encode_queue_us,
            host_encode_dur_us: encode_dur_us,
            host_pacer_hold_us: pacer_hold_us,
        };
        match srv.send_video_frame_packetized_with_fec(
            0,
            frame_id,
            flags,
            mark_as_ltr != 0,
            None,
            Some(0),
            0,
            Some(timing),
            &[],
            &[slice],
        ) {
            Ok((slot, _)) => slot as c_int,
            Err(_) => -1,
        }
    })
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn vibe_server_send_audio_spatial(
    server_handle: u64,
    channels_mask: u16,
    rms_energy_q15: u16,
    frame_duration_us: u32,
    azimuth_cdeg: i16,
    elevation_cdeg: i16,
    has_spatial_obj: u8,
    opus_ptr: *const u8,
    opus_len: usize,
) -> i64 {
    ffi_catch!(-1, || {
        if opus_len > isize::MAX as usize {
            return VIBE_ERR_EINVAL as i64;
        }
        if opus_ptr.is_null() && opus_len > 0 {
            return -1;
        }
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        let opus = if opus_len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(opus_ptr, opus_len) }
        };
        let objs = if has_spatial_obj != 0 {
            vec![SpatialAudioObject {
                object_id: 1,
                spread_and_flags: 1,
                azimuth_cdeg,
                elevation_cdeg,
                distance_log8: 64,
                gain_half_db: 0,
            }]
        } else {
            Vec::new()
        };
        match srv.send_audio_frame_spatial(
            channels_mask,
            rms_energy_q15,
            frame_duration_us,
            1,
            &objs,
            opus,
        ) {
            Ok(seq) => seq as i64,
            Err(_) => -1,
        }
    })
}

/// The native callback has process lifetime and never starts recording or playback.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_set_mic_probe(
    handle: u64, callback: Option<extern "C" fn() -> u8>,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(server) = get_server(handle) else { return -1 };
        *server.state.mic_probe.callback.lock().unwrap() = callback;
        0
    })
}

/// Zero for a stale, closed, unnegotiated or revoked microphone session.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_mic_uplink_session(server_handle: u64) -> u64 {
    ffi_catch!(0, || get_server(server_handle).map_or(0, |srv| srv.state.live_mic_session()))
}

/// Invalidate the virtual input after a device error. A device failure from
/// an old stream cannot retract a newer session's route.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_mic_device_lost(server_handle: u64, session_id: u64) -> c_int {
    ffi_catch!(-1, || {
        let Some(srv) = get_server(server_handle) else { return -1 };
        if srv.state.mic_device_lost(session_id) { 0 } else { -1 }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_pop_uplink_mic(
    server_handle: u64,
    out_info: *mut VibeCUplinkMicInfo,
    out_opus_buf: *mut u8,
    opus_buf_cap: usize,
) -> c_int {
    ffi_catch!(-1, || {
        if out_info.is_null() {
            return -1;
        }
        if opus_buf_cap > isize::MAX as usize {
            return VIBE_ERR_EINVAL;
        }
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        let Some(mut q) = srv.state.mic_queue(None) else {
            return 0;
        };
        let Some(front) = q.front() else {
            return 0;
        };
        let payload_len = front.opus_payload.len();
        if payload_len > isize::MAX as usize {
            return VIBE_ERR_EINVAL;
        }
        if payload_len > opus_buf_cap {
            return VIBE_ERR_ENOSPC;
        }
        if payload_len > 0 && out_opus_buf.is_null() {
            return -1;
        }
        let pkt = q.pop_front().unwrap();
        drop(q);
        if payload_len > 0 {
            unsafe {
                let dst = std::slice::from_raw_parts_mut(out_opus_buf, payload_len);
                dst.copy_from_slice(&pkt.opus_payload);
            }
        }
        unsafe {
            *out_info = VibeCUplinkMicInfo {
                mic_seq: pkt.header.mic_seq,
                bypass_host_software_aec: u8::from(pkt.bypass_host_software_aec),
                has_matched_downlink_ref: u8::from(pkt.matched_downlink_ref_seq.is_some()),
                matched_downlink_ref_seq: pkt.matched_downlink_ref_seq.unwrap_or(0),
                matched_downlink_rms_q15: pkt.matched_downlink_rms_q15,
                flags: pkt.header.flags,
                reserved_pad: 0,
                effective_filter_tail_us: pkt.effective_filter_tail_us,
                opus_len: payload_len as u32,
            };
        }
        1
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_pop_input_event(
    server_handle: u64,
    out_ev: *mut VibeCServerInputEvent,
) -> c_int {
    ffi_catch!(-1, || {
        if out_ev.is_null() {
            return -1;
        }
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        match srv.pop_input_event() {
            Some(ev) => {
                unsafe {
                    *out_ev = ev;
                }
                1
            }
            None => 0,
        }
    })
}

/// 4-parameter SSOT `vibe_server_pop_key_sync` (`vibe_quic_ffi.h:322-327`):
/// returns `1` when popped, `0` when empty, `-28 (VIBE_ERR_ENOSPC)` without popping when
/// `pressed_vk_codes.len() > pressed_vks_cap` (writing `out_meta.pressed_vk_count` for retry).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_pop_key_sync(
    server_handle: u64,
    out_meta: *mut VibeCKeyStateSync,
    out_pressed_vks: *mut u32,
    pressed_vks_cap: usize,
) -> c_int {
    ffi_catch!(-1, || {
        if out_meta.is_null() {
            return -1;
        }
        if pressed_vks_cap > MAX_SAFE_U32_SLICE_LEN {
            return VIBE_ERR_EINVAL;
        }
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        let mut q = srv.state.recent_key_syncs.lock().unwrap();
        let Some(front) = q.front() else {
            return 0;
        };
        let vk_len = front.pressed_vk_codes.len();
        if vk_len > MAX_SAFE_U32_SLICE_LEN {
            return VIBE_ERR_EINVAL;
        }
        let meta = VibeCKeyStateSync {
            track_id: front.track_id,
            sync_seq: front.sync_seq,
            all_keys_up: u8::from(front.all_keys_up),
            reserved_pad: [0; 3],
            modifiers_mask: front.modifiers_mask,
            pressed_vk_count: vk_len as u32,
        };
        if vk_len > pressed_vks_cap {
            unsafe {
                *out_meta = meta;
            }
            return VIBE_ERR_ENOSPC;
        }
        if vk_len > 0 && out_pressed_vks.is_null() {
            return VIBE_ERR_EINVAL;
        }
        let sync_msg = q.pop_front().unwrap();
        drop(q);
        unsafe {
            *out_meta = meta;
            if vk_len > 0 {
                let dst = std::slice::from_raw_parts_mut(out_pressed_vks, vk_len);
                dst.copy_from_slice(&sync_msg.pressed_vk_codes);
            }
        }
        1
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_take_pointer_delta_track(
    server_handle: u64,
    track_id: u8,
    out_dx: *mut i32,
    out_dy: *mut i32,
) -> c_int {
    ffi_catch!(-1, || {
        if out_dx.is_null() || out_dy.is_null() {
            return -1;
        }
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        let (dx, dy) = srv.take_pointer_delta_track(track_id);
        unsafe {
            *out_dx = dx;
            *out_dy = dy;
        }
        0
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_pop_ime_event(
    server_handle: u64,
    out_meta: *mut VibeCImeEvent,
    out_utf8: *mut *mut c_char,
) -> c_int {
    ffi_catch!(-1, || {
        if out_meta.is_null() || out_utf8.is_null() {
            return -1;
        }
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        match srv.pop_latest_ime() {
            Some(msg) => {
                unsafe {
                    *out_meta = VibeCImeEvent {
                        action: msg.action,
                        track_id: msg.track_id,
                        cursor_char_offset: msg.cursor_char_offset,
                        delete_before_chars: msg.delete_before_chars,
                    };
                    *out_utf8 = string_to_c_ptr(&msg.text_utf8);
                }
                1
            }
            None => {
                unsafe {
                    *out_utf8 = std::ptr::null_mut();
                }
                0
            }
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_poll_abr_decision(
    server_handle: u64,
    out_decision: *mut VibeCAbrDecision,
) -> c_int {
    ffi_catch!(-1, || {
        if out_decision.is_null() {
            return -1;
        }
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        unsafe {
            *out_decision = srv.poll_abr_decision().into();
        }
        0
    })
}
