//! Cross-Language SSOT C-ABI Surface for `vsp.touch.v1` Multi-Touch/Stylus Contact Frames
//! (40B `VibeCTouchContact` + 24B `VibeCTouchFrameInfo`, matching `vibe_quic_ffi.h:135-156, 237-242`),
//! Client Reassembled Video Frame Popping, Hardware MediaCodec LTR Decode Confirmation,
//! and Route-Override Path Handover (`< 320` lines, 100% `ffi_catch!` & `isize::MAX` guarded).

use std::ffi::{c_char, c_int};
use std::net::SocketAddr;

use crate::channels::{
    MAX_TOUCH_CONTACTS_PER_FRAME, TouchPenContact, TouchPenContactFrame, VSP_TOUCH_PHASE_CANCEL_ALL,
    VSP_TOUCH_PHASE_DOWN, VSP_TOUCH_TOOL_FINGER, VSP_TOUCH_TOOL_PEN_ERASER,
};
use crate::ffi_server_io::{VIBE_ERR_EINVAL, VIBE_ERR_ENOSPC};
use crate::protocol::VIDEO_FLAG_LTR_MARK;
use crate::{cstr_to_string, ffi_catch, get_client, get_server};

/// Cross-language 40-byte C-ABI multi-touch / active stylus contact descriptor (`vibe_quic_ffi.h:135-147`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct VibeCTouchContact {
    pub pointer_id: u32,
    pub tool_type: u32,
    pub phase: u32,
    pub norm_x: f32,
    pub norm_y: f32,
    pub pressure: f32,
    pub tilt_x_deg: i32,
    pub tilt_y_deg: i32,
    pub twist_deg: u32,
    pub barrel_buttons: u32,
}
const _: () = assert!(std::mem::size_of::<VibeCTouchContact>() == 40);
const MAX_SAFE_TOUCH_CONTACT_SLICE: usize =
    (isize::MAX as usize) / std::mem::size_of::<VibeCTouchContact>();

/// Cross-language 24-byte C-ABI touch/pen frame header (`vibe_quic_ffi.h:149-156`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VibeCTouchFrameInfo {
    pub track_id: u32,
    pub frame_seq: u32,
    pub client_ts_us: u64,
    pub contact_count: u32,
    pub reserved_pad: u32,
}
const _: () = assert!(std::mem::size_of::<VibeCTouchFrameInfo>() == 24);

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_client_send_touch_frame(
    client_handle: u64,
    info_ptr: *const VibeCTouchFrameInfo,
    contacts_ptr: *const VibeCTouchContact,
    contacts_len: usize,
) -> c_int {
    ffi_catch!(-1, || {
        if info_ptr.is_null()
            || contacts_ptr.is_null()
            || contacts_len == 0
            || contacts_len > MAX_TOUCH_CONTACTS_PER_FRAME
            || contacts_len > MAX_SAFE_TOUCH_CONTACT_SLICE
        {
            return VIBE_ERR_EINVAL;
        }
        let info = unsafe { *info_ptr };
        if info.contact_count != 0 && (info.contact_count as usize) != contacts_len {
            return VIBE_ERR_EINVAL;
        }
        let raw_contacts = unsafe { std::slice::from_raw_parts(contacts_ptr, contacts_len) };
        let mut contacts = Vec::with_capacity(contacts_len);
        for rc in raw_contacts {
            if !(VSP_TOUCH_TOOL_FINGER..=VSP_TOUCH_TOOL_PEN_ERASER).contains(&rc.tool_type)
                || !(VSP_TOUCH_PHASE_DOWN..=VSP_TOUCH_PHASE_CANCEL_ALL).contains(&rc.phase)
                || !rc.norm_x.is_finite()
                || !rc.norm_y.is_finite()
                || !rc.pressure.is_finite()
            {
                return VIBE_ERR_EINVAL;
            }
            contacts.push(TouchPenContact {
                pointer_id: rc.pointer_id,
                tool_type: rc.tool_type,
                phase: rc.phase,
                norm_x: rc.norm_x,
                norm_y: rc.norm_y,
                pressure: rc.pressure,
                tilt_x_deg: rc.tilt_x_deg,
                tilt_y_deg: rc.tilt_y_deg,
                twist_deg: rc.twist_deg,
                barrel_buttons: rc.barrel_buttons,
                contact_major_norm: 0.0,
                contact_minor_norm: 0.0,
                tilt_x_f32: rc.tilt_x_deg as f32,
                tilt_y_f32: rc.tilt_y_deg as f32,
            });
        }
        let Some(c) = get_client(client_handle) else {
            return -1;
        };
        let ts_us = if info.client_ts_us != 0 {
            info.client_ts_us
        } else {
            c.now_mono_us()
        };
        let frame = TouchPenContactFrame {
            track_id: info.track_id,
            frame_seq: info.frame_seq,
            client_ts_us: ts_us,
            contacts,
        };
        if c.enqueue_touch(frame) {
            0
        } else {
            -1
        }
    })
}

/// 4-parameter SSOT `vibe_server_pop_touch_frame` (`vibe_quic_ffi.h:237-242`):
/// returns `1` when 1 frame is popped, `0` when empty, `-28 (VIBE_ERR_ENOSPC)` without popping
/// when `contacts_cap < frame.contacts.len()` (writing `out_info.contact_count`), or `< 0` on error.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_pop_touch_frame(
    server_handle: u64,
    out_info: *mut VibeCTouchFrameInfo,
    out_contacts: *mut VibeCTouchContact,
    contacts_cap: usize,
) -> c_int {
    ffi_catch!(-1, || {
        if out_info.is_null() {
            return -1;
        }
        if contacts_cap > MAX_SAFE_TOUCH_CONTACT_SLICE {
            return VIBE_ERR_EINVAL;
        }
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        let mut q = srv.state.recent_touch.lock().unwrap();
        let Some(front) = q.front() else {
            return 0;
        };
        let count = front.contacts.len();
        if count > MAX_SAFE_TOUCH_CONTACT_SLICE {
            return VIBE_ERR_EINVAL;
        }
        let info = VibeCTouchFrameInfo {
            track_id: front.track_id,
            frame_seq: front.frame_seq,
            client_ts_us: front.client_ts_us,
            contact_count: count as u32,
            reserved_pad: 0,
        };
        if count > contacts_cap {
            unsafe {
                *out_info = info;
            }
            return VIBE_ERR_ENOSPC;
        }
        if count > 0 && out_contacts.is_null() {
            return VIBE_ERR_EINVAL;
        }
        let frame = q.pop_front().unwrap();
        drop(q);
        unsafe {
            *out_info = info;
            if count > 0 {
                let dst = std::slice::from_raw_parts_mut(out_contacts, count);
                for (idx, c) in frame.contacts.iter().enumerate() {
                    dst[idx] = VibeCTouchContact {
                        pointer_id: c.pointer_id,
                        tool_type: c.tool_type,
                        phase: c.phase,
                        norm_x: c.norm_x,
                        norm_y: c.norm_y,
                        pressure: c.pressure,
                        tilt_x_deg: c.tilt_x_deg,
                        tilt_y_deg: c.tilt_y_deg,
                        twist_deg: c.twist_deg,
                        barrel_buttons: c.barrel_buttons,
                    };
                }
            }
        }
        1
    })
}

/// Ask for a fresh reference without renegotiating display parameters.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_request_video_repair(client_handle: u64) -> i32 {
    ffi_catch!(-1, || {
        match get_client(client_handle) {
            Some(client) if client.request_video_repair() => 0,
            _ => -1,
        }
    })
}

/// Bounded blocking wait for the synchronous media consumers after an empty
/// pop. Never call from an async reactor.
/// Returns `-414` display unavailable, `-411` updating, `-410` host disconnected,
/// `-1` closed/unresponsive, `0` healthy timeout, `1` signalled, `2` link stalled (>= 3s).
#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_wait_video(client_handle: u64, timeout_ms: u32) -> i32 {
    ffi_catch!(-1, || {
        let Some(c) = get_client(client_handle) else { return -1; };
        if let Some(code) = c.terminal_close_code() { return code; }
        let signalled =
            c.video_ready.wait(std::time::Duration::from_millis(timeout_ms.min(50) as u64));
        let liveness = c.check_peer_liveness();
        if signalled {
            if liveness < 0 { liveness } else { 1 }
        } else {
            liveness
        }
    })
}

/// Bounded blocking wait for synchronous downlink audio consumers after an empty pop.
/// Returns `-1` if closed, `1` if signalled, `0` on healthy timeout.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_wait_audio(client_handle: u64, timeout_ms: u32) -> i32 {
    ffi_catch!(-1, || {
        let Some(c) = get_client(client_handle) else { return -1; };
        if c.connection.close_reason().is_some() { return -1; }
        let signalled =
            c.audio_ready.wait(std::time::Duration::from_millis(timeout_ms.min(50) as u64));
        if c.connection.close_reason().is_some() {
            -1
        } else {
            i32::from(signalled)
        }
    })
}

/// Pops 1 non-empty reassembled video frame from `received_reassembled_frames` (`TOUCH-R5-01`):
/// skips any 0-byte anomalous frames so return value `> 0` is strictly a valid frame and `0` is
/// strictly an empty queue; returns `-28 (-ENOSPC)` without popping if `payload.len() > buf_cap`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_client_pop_video_frame(
    client_handle: u64,
    out_track_id: *mut u8,
    out_frame_id: *mut u32,
    out_flags: *mut u8,
    out_ltr_slot: *mut i8,
    out_buf: *mut u8,
    buf_cap: usize,
) -> isize {
    ffi_catch!(-1, || {
        if buf_cap > isize::MAX as usize {
            return VIBE_ERR_EINVAL as isize;
        }
        let Some(c) = get_client(client_handle) else {
            return -1;
        };
        let room = if out_buf.is_null() { 0 } else { buf_cap };
        let frame = match c.next_video(room) {
            Ok(Some(frame)) => frame,
            Ok(None) => {
                if let Some(code @ (crate::protocol::VSP_ERR_HOST_DISCONNECTED
                    | crate::protocol::VSP_ERR_HOST_UPDATING
                    | crate::protocol::VSP_ERR_DISPLAY_UNAVAILABLE)) = c.terminal_close_code() {
                    return code as isize;
                }
                return 0;
            }
            Err(need) if need.bytes > buf_cap => return VIBE_ERR_ENOSPC as isize,
            Err(_) => return -1,
        };
        let payload_len = frame.payload.len();
        unsafe {
            if !out_track_id.is_null() {
                *out_track_id = frame.track_id;
            }
            if !out_frame_id.is_null() {
                *out_frame_id = frame.frame_id;
            }
            if !out_flags.is_null() {
                *out_flags = frame.flags;
            }
            if !out_ltr_slot.is_null() {
                *out_ltr_slot = if (frame.flags & VIDEO_FLAG_LTR_MARK) != 0 {
                    (frame.mark_slot & 0x03) as i8
                } else {
                    -1
                };
            }
            let dst = std::slice::from_raw_parts_mut(out_buf, payload_len);
            dst.copy_from_slice(&frame.payload);
        }
        payload_len as isize
    })
}

/// Explicitly notifies the client reassembler & server GCC tracker that hardware MediaCodec
/// finished decoding an LTR-marked frame (`0` on confirmed, `-1` if rejected/dropped/invalid).
#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_confirm_ltr_decoded(
    client_handle: u64,
    track_id: u8,
    ltr_slot: u8,
    frame_id: u32,
) -> c_int {
    ffi_catch!(-1, || {
        if ltr_slot >= 4 {
            return VIBE_ERR_EINVAL;
        }
        let Some(c) = get_client(client_handle) else {
            return -1;
        };
        match c.confirm_ltr_decoded(track_id, ltr_slot, frame_id) {
            Ok(true) => 0,
            Ok(false) | Err(_) => -1,
        }
    })
}

/// Desktop only. Zero means the current session needs no tunnel repair.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_pending_network_handover(client_handle: u64) -> u32 {
    ffi_catch!(0, || {
        get_client(client_handle).map_or(0, |c| c.dual_path_race.pending_overlay_repair(None))
    })
}

/// Extended non-blocking path handover accepting `(network_generation_hint, handover_epoch, new_server_addr_str)`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_client_notify_path_handover_ex(
    client_handle: u64,
    network_generation_hint: u64,
    handover_epoch: u32,
    new_server_addr_str: *const c_char,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(c) = get_client(client_handle) else {
            return -1;
        };
        let parsed_addr: Option<SocketAddr> =
            cstr_to_string(new_server_addr_str).and_then(|raw| {
                let trimmed = raw.trim();
                (!trimmed.is_empty())
                    .then(|| crate::phys_net::resolve_first_endpoint_addr(trimmed).ok())
                    .flatten()
            });
        let desktop_repair = network_generation_hint == 0 && handover_epoch != 0
            && new_server_addr_str.is_null()
            && c.dual_path_race.desktop_ticket_issued.load(std::sync::atomic::Ordering::Acquire);
        if c.apply_handover(network_generation_hint, handover_epoch, parsed_addr, desktop_repair).is_ok()
        {
            0
        } else {
            -1
        }
    })
}
