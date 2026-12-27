//! Phase-2 Cross-Repo C-ABI Surface (`vibe_quic_ffi.h:298-321` & `[P1-2]` Explicit Mic Flags):
//! - `vibe_server_pop_gamepad_event`
//! - `vibe_server_pop_reconfigure_event`
//! - `vibe_server_active_client_permissions`
//! - `vibe_server_push_cursor_shape`
//! - `vibe_client_send_uplink_mic_with_flags`
//! Strictly `<= 200` lines, 100% `ffi_catch!` & `isize::MAX` / `MAX_CURSOR_LRU_BYTES` guarded.

use std::ffi::c_int;

use crate::audio_duplex::{
    AudioUplinkMicHeader, MIC_FLAG_CODEC_G711_VM, is_vm_mulaw_uplink_packet,
};
use crate::channels::{CursorShapeMessage, MAX_CURSOR_LRU_BYTES};
use crate::ffi_server_io::VIBE_ERR_EINVAL;
use crate::ffi_types::{VibeCReconfigureEvent, VibeCServerGamepadEvent};
use crate::{ffi_catch, get_client, get_server};

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_pop_gamepad_event(
    server_handle: u64,
    out_ev: *mut VibeCServerGamepadEvent,
) -> c_int {
    ffi_catch!(-1, || {
        if out_ev.is_null() {
            return -1;
        }
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        match srv.pop_gamepad_event() {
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

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_pop_reconfigure_event(
    server_handle: u64,
    out_ev: *mut VibeCReconfigureEvent,
) -> c_int {
    ffi_catch!(-1, || {
        if out_ev.is_null() {
            return -1;
        }
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        match srv.pop_reconfigure_event() {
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

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_active_client_permissions(
    server_handle: u64,
    out_perms_mask: *mut u32,
) -> c_int {
    ffi_catch!(-1, || {
        if out_perms_mask.is_null() {
            return -1;
        }
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        match srv.active_client_permissions() {
            Some(mask) => {
                unsafe {
                    *out_perms_mask = mask;
                }
                1
            }
            None => {
                unsafe {
                    *out_perms_mask = 0;
                }
                0
            }
        }
    })
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn vibe_server_push_cursor_shape(
    server_handle: u64,
    shape_hash: u64,
    standard_kind: u32,
    visible: bool,
    width: u32,
    height: u32,
    hotspot_x: i32,
    hotspot_y: i32,
    rgba_ptr: *const u8,
    rgba_len: usize,
) -> c_int {
    ffi_catch!(-1, || {
        if rgba_len > MAX_CURSOR_LRU_BYTES
            || rgba_len > isize::MAX as usize
            || (rgba_len > 0 && rgba_ptr.is_null())
            || width > 1024
            || height > 1024
        {
            return VIBE_ERR_EINVAL;
        }
        if rgba_len > 0 {
            let expected = (width as usize)
                .saturating_mul(height as usize)
                .saturating_mul(4);
            if expected != rgba_len {
                return VIBE_ERR_EINVAL;
            }
        }
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        let pixels_rgba = if rgba_len == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(rgba_ptr, rgba_len) }.to_vec()
        };
        let msg = CursorShapeMessage {
            shape_hash,
            standard_kind,
            visible,
            width,
            height,
            hotspot_x,
            hotspot_y,
            pixels_rgba,
            track_id: 0,
            position: None,
        };
        let Some(owner) = srv.state.streaming_client() else { return -1; };
        let session = owner.media_session_id.load(std::sync::atomic::Ordering::Acquire);
        owner.enqueue_cursor(session, false, msg)
    })
}

/// `[P1-2]` Explicit-flags uplink microphone C-ABI sender (`mic_flags` passes `MIC_FLAG_*` verbatim,
/// auto-asserting `MIC_FLAG_CODEC_G711_VM = 0x10` if a `164 B` `"VM"` G.711 mu-law envelope is passed).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_client_send_uplink_mic_with_flags(
    client_handle: u64,
    mic_seq: u16,
    mic_flags: u8,
    render_ref_audio_seq: u32,
    acoustic_echo_delay_us: u32,
    payload_ptr: *const u8,
    payload_len: usize,
) -> c_int {
    ffi_catch!(-1, || {
        if payload_len > isize::MAX as usize {
            return VIBE_ERR_EINVAL;
        }
        if payload_ptr.is_null() && payload_len > 0 {
            return -1;
        }
        let Some(c) = get_client(client_handle) else {
            return -1;
        };
        let payload = if payload_len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(payload_ptr, payload_len) }
        };
        let mut flags = mic_flags;
        if is_vm_mulaw_uplink_packet(payload) {
            flags |= MIC_FLAG_CODEC_G711_VM;
        }
        let hdr = AudioUplinkMicHeader {
            flags,
            mic_seq,
            tw_seq: c.next_uplink_tw_seq(),
            client_capture_ts_us: c.now_mono_us(),
            render_ref_audio_seq,
            acoustic_echo_delay_us,
        };
        if c.send_uplink_mic_frame(&hdr, payload).is_ok() {
            0
        } else {
            -1
        }
    })
}
