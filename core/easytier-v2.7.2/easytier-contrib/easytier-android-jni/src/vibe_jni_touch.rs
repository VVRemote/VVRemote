//! Decoupled Zero-Alloc `vsp.touch.v1` Multi-Touch & Active Stylus JNI Bridge (`< 220` lines):
//! - Supports `1..=32` simultaneous contacts in the v1.2 8-byte-aligned `16 B + 48 B * N` LE
//!   batch format (`VibeTouchPacketEncoder.java`, max `1,552 B` stack buffer via `get_byte_array_region`)
//!   preserving `contact_major_norm` and `contact_minor_norm` end-to-end;
//! - Retains seamless `40 B * N` LE contact array backward compatibility.

use std::panic::{AssertUnwindSafe, catch_unwind};

use jni::JNIEnv;
use jni::objects::{JByteArray, JClass};
use jni::sys::{jbyte, jint, jlong};

use crate::vibe_jni_input::jint_to_u32_bits;
use vibe_quic_core::channels::{
    MAX_TOUCH_CONTACTS_PER_FRAME, TouchPenContact, TouchPenContactFrame,
    VSP_TOUCH_PHASE_CANCEL_ALL, VSP_TOUCH_PHASE_DOWN, VSP_TOUCH_TOOL_FINGER,
    VSP_TOUCH_TOOL_PEN_ERASER,
};
use vibe_quic_core::{
    VIBE_ERR_EINVAL, VibeCTouchContact, VibeCTouchFrameInfo, ffi_block_on, get_client,
    vibe_client_send_touch_frame,
};

const MAX_JNI_TOUCH_CONTACTS: usize = MAX_TOUCH_CONTACTS_PER_FRAME;
const TOUCH_CONTACT_LEGACY_LE40_BYTES: usize = 40;
const TOUCH_BATCH_ALIGNED_HEADER_BYTES: usize = 16;
const TOUCH_CONTACT_ALIGNED_LE48_BYTES: usize = 48;
const MAX_JNI_TOUCH_BATCH_BYTES: usize =
    TOUCH_BATCH_ALIGNED_HEADER_BYTES + MAX_JNI_TOUCH_CONTACTS * TOUCH_CONTACT_ALIGNED_LE48_BYTES;

#[inline]
pub(crate) fn decode_le40_touch_contact(b: &[u8]) -> VibeCTouchContact {
    VibeCTouchContact {
        pointer_id: u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        tool_type: u32::from_le_bytes([b[4], b[5], b[6], b[7]]),
        phase: u32::from_le_bytes([b[8], b[9], b[10], b[11]]),
        norm_x: f32::from_le_bytes([b[12], b[13], b[14], b[15]]),
        norm_y: f32::from_le_bytes([b[16], b[17], b[18], b[19]]),
        pressure: f32::from_le_bytes([b[20], b[21], b[22], b[23]]),
        tilt_x_deg: i32::from_le_bytes([b[24], b[25], b[26], b[27]]),
        tilt_y_deg: i32::from_le_bytes([b[28], b[29], b[30], b[31]]),
        twist_deg: u32::from_le_bytes([b[32], b[33], b[34], b[35]]),
        barrel_buttons: u32::from_le_bytes([b[36], b[37], b[38], b[39]]),
    }
}

#[inline]
pub(crate) fn decode_le48_aligned_touch_contact(b: &[u8]) -> Option<TouchPenContact> {
    let base = decode_le40_touch_contact(&b[..40]);
    let major = f32::from_le_bytes([b[40], b[41], b[42], b[43]]);
    let minor = f32::from_le_bytes([b[44], b[45], b[46], b[47]]);
    if !(VSP_TOUCH_TOOL_FINGER..=VSP_TOUCH_TOOL_PEN_ERASER).contains(&base.tool_type)
        || !(VSP_TOUCH_PHASE_DOWN..=VSP_TOUCH_PHASE_CANCEL_ALL).contains(&base.phase)
        || !base.norm_x.is_finite()
        || !base.norm_y.is_finite()
        || !base.pressure.is_finite()
        || !major.is_finite()
        || !minor.is_finite()
    {
        return None;
    }
    Some(TouchPenContact {
        pointer_id: base.pointer_id,
        tool_type: base.tool_type,
        phase: base.phase,
        norm_x: base.norm_x,
        norm_y: base.norm_y,
        pressure: base.pressure,
        tilt_x_deg: base.tilt_x_deg,
        tilt_y_deg: base.tilt_y_deg,
        twist_deg: base.twist_deg,
        barrel_buttons: base.barrel_buttons,
        contact_major_norm: major.clamp(0.0, 1.0),
        contact_minor_norm: minor.clamp(0.0, 1.0),
        tilt_x_f32: base.tilt_x_deg as f32,
        tilt_y_f32: base.tilt_y_deg as f32,
    })
}

/// `[P2-1 & P2-2]` Zero-heap-allocation `vsp.touch.v1` multi-touch / active stylus JNI sender.
/// Java signature:
/// `native int nativeSendTouchFrame(long clientHandle, int trackId, int frameSeq, long clientTsUs, int contactCount, byte[] packedContacts)`
/// Descriptor: `"(JIIJI[B)I"`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSendTouchFrame(
    mut env: JNIEnv,
    _class: JClass,
    client_handle: jlong,
    track_id: jint,
    frame_seq: jint,
    client_ts_us: jlong,
    contact_count: jint,
    packed_contacts: JByteArray,
) -> jint {
    let _ = &mut env;
    catch_unwind(AssertUnwindSafe(|| {
        if client_handle <= 0 {
            return -1;
        }
        if !(1..=(MAX_JNI_TOUCH_CONTACTS as jint)).contains(&contact_count)
            || packed_contacts.is_null()
        {
            return VIBE_ERR_EINVAL;
        }
        let count = contact_count as usize;
        let aligned_len = TOUCH_BATCH_ALIGNED_HEADER_BYTES + count * TOUCH_CONTACT_ALIGNED_LE48_BYTES;
        let legacy_len = count * TOUCH_CONTACT_LEGACY_LE40_BYTES;
        let Ok(arr_len_raw) = env.get_array_length(&packed_contacts) else {
            let _ = env.exception_clear();
            return -1;
        };
        if arr_len_raw < 0 {
            return VIBE_ERR_EINVAL;
        }
        let arr_len = arr_len_raw as usize;
        let is_aligned_v12 = arr_len == aligned_len;
        if !is_aligned_v12 && arr_len < legacy_len {
            return VIBE_ERR_EINVAL;
        }
        let copy_len = if is_aligned_v12 {
            aligned_len
        } else {
            legacy_len
        };
        let mut stack_i8: [jbyte; MAX_JNI_TOUCH_BATCH_BYTES] = [0; MAX_JNI_TOUCH_BATCH_BYTES];
        if env
            .get_byte_array_region(&packed_contacts, 0, &mut stack_i8[..copy_len])
            .is_err()
        {
            let _ = env.exception_clear();
            return -1;
        }
        // SAFETY: `jbyte` (`i8`) and `u8` have identical 1-byte layout/alignment, and `copy_len <= 1552`.
        let raw_u8: &[u8] =
            unsafe { std::slice::from_raw_parts(stack_i8.as_ptr().cast::<u8>(), copy_len) };

        if is_aligned_v12 {
            let hdr_ts_us = u64::from_le_bytes([
                raw_u8[0], raw_u8[1], raw_u8[2], raw_u8[3], raw_u8[4], raw_u8[5], raw_u8[6],
                raw_u8[7],
            ]);
            let hdr_seq = u32::from_le_bytes([raw_u8[8], raw_u8[9], raw_u8[10], raw_u8[11]]);
            let hdr_track = u32::from(raw_u8[12]);
            let hdr_count = usize::from(raw_u8[13]);
            if hdr_count != count {
                return VIBE_ERR_EINVAL;
            }
            let mut contacts = Vec::with_capacity(count);
            for chunk in raw_u8[TOUCH_BATCH_ALIGNED_HEADER_BYTES..]
                .chunks_exact(TOUCH_CONTACT_ALIGNED_LE48_BYTES)
                .take(count)
            {
                let Some(c) = decode_le48_aligned_touch_contact(chunk) else {
                    return VIBE_ERR_EINVAL;
                };
                contacts.push(c);
            }
            let Some(client) = get_client(client_handle as u64) else {
                return -1;
            };
            let eff_ts = if client_ts_us > 0 {
                client_ts_us as u64
            } else if hdr_ts_us > 0 {
                hdr_ts_us
            } else {
                client.now_mono_us()
            };
            let eff_seq = if frame_seq != 0 {
                jint_to_u32_bits(frame_seq)
            } else {
                hdr_seq
            };
            let eff_track = if track_id != 0 {
                (track_id & 0xFF) as u32
            } else {
                hdr_track
            };
            let frame = TouchPenContactFrame {
                track_id: eff_track,
                frame_seq: eff_seq,
                client_ts_us: eff_ts,
                contacts,
            };
            return if ffi_block_on(client.send_touch_pen_frame(&frame)).is_ok() {
                0
            } else {
                -1
            };
        }

        let mut contacts = [VibeCTouchContact::default(); MAX_JNI_TOUCH_CONTACTS];
        for (idx, chunk) in raw_u8
            .chunks_exact(TOUCH_CONTACT_LEGACY_LE40_BYTES)
            .take(count)
            .enumerate()
        {
            contacts[idx] = decode_le40_touch_contact(chunk);
        }
        let info = VibeCTouchFrameInfo {
            track_id: (track_id & 0xFF) as u32,
            frame_seq: jint_to_u32_bits(frame_seq),
            client_ts_us: client_ts_us.max(0) as u64,
            contact_count: contact_count as u32,
            reserved_pad: 0,
        };
        unsafe {
            vibe_client_send_touch_frame(client_handle as u64, &info, contacts.as_ptr(), count)
        }
    }))
    .unwrap_or(-1)
}
