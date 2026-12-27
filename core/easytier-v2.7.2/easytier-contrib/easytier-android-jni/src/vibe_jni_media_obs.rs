//! Bounded audio, video and timing operations for the Android receiver.
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;

use jni::JNIEnv;
use jni::objects::{JByteArray, JClass, JIntArray};
use jni::sys::{jboolean, jbyte, jint, jlong, jstring};
use serde::Serialize;

use crate::vibe_jni_input::jint_to_u32_bits;
use vibe_quic_core::protocol::VIDEO_FLAG_LTR_MARK;
use vibe_quic_core::{
    VIBE_ERR_EINVAL, VIBE_ERR_ENOSPC, get_client,
    vibe_client_confirm_ltr_decoded,
    vibe_client_send_uplink_mic_with_flags, vibe_client_set_observability,
};

const MIC_OPUS_STACK_FAST_BYTES: usize = 256;
const MIC_OPUS_HARD_MAX_BYTES: usize = 4096;

#[derive(Serialize)]
struct JniE2eDiagnosticSnapshot {
    wire_observability_active: bool,
    #[serde(flatten)]
    delivery: vibe_quic_core::frame_diagnostics::DeliveryMetrics,
    frame_id: u32,
    capture_us: u32,
    encode_queue_us: u32,
    encode_dur_us: u32,
    pacer_hold_us: u32,
    corrected_one_way_net_us: u32,
    net_jitter_above_min_us: u32,
    client_reassembly_us: u32,
    client_decode_queue_us: u32,
    client_decode_dur_us: u32,
    total_e2e_us: u32,
    bottleneck_origin: u8,
    dominant_bottleneck: &'static str,
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeWaitVideo(
    _env: JNIEnv, _class: JClass, client_handle: jlong, timeout_ms: jint,
) -> jint {
    vibe_quic_core::ffi::vibe_client_wait_video(client_handle as u64, timeout_ms.clamp(0, 50) as u32)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeWaitAudio(
    _env: JNIEnv, _class: JClass, client_handle: jlong, timeout_ms: jint,
) -> jint {
    vibe_quic_core::ffi::vibe_client_wait_audio(client_handle as u64, timeout_ms.clamp(0, 50) as u32)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativePopAudioFrame(
    env: JNIEnv,
    _class: JClass,
    client_handle: jlong,
    out_payload_buf: JByteArray,
    out_meta2: JIntArray,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        if client_handle <= 0 {
            return -1;
        }
        if out_payload_buf.is_null() || out_meta2.is_null() {
            return VIBE_ERR_EINVAL;
        }
        let Ok(raw_buf_len) = env.get_array_length(&out_payload_buf) else {
            let _ = env.exception_clear();
            return -1;
        };
        let Ok(raw_meta_len) = env.get_array_length(&out_meta2) else {
            let _ = env.exception_clear();
            return -1;
        };
        if raw_buf_len <= 0 || raw_meta_len < 2 {
            return VIBE_ERR_EINVAL;
        }
        let Some(client) = get_client(client_handle as u64) else {
            return -1;
        };
        let Some((hdr, opus)) = client.received_audio_frames.lock().unwrap().pop_front() else {
            return 0;
        };
        if opus.len() > raw_buf_len as usize {
            return VIBE_ERR_ENOSPC;
        }
        let data = unsafe { std::slice::from_raw_parts(opus.as_ptr().cast::<jbyte>(), opus.len()) };
        let meta = [i32::from(hdr.channels_mask), hdr.tw_seq as i32];
        if env.set_byte_array_region(&out_payload_buf, 0, data).is_err()
            || env.set_int_array_region(&out_meta2, 0, &meta).is_err()
        {
            let _ = env.exception_clear();
            return -1;
        }
        opus.len() as jint
    }))
    .unwrap_or(-1)
}

/// `ABI-R4-01` & `TOUCH-R5-01`: Zero-secondary-copy reassembled video frame JNI popper directly
/// draining `VibeQuicClient::received_reassembled_frames` into `out_payload_buf` & `out_meta4`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativePopVideoFrame(
    mut env: JNIEnv,
    _class: JClass,
    client_handle: jlong,
    out_payload_buf: JByteArray,
    out_meta4: JIntArray,
) -> jint {
    let _ = &mut env;
    catch_unwind(AssertUnwindSafe(|| {
        if client_handle <= 0 {
            return -1;
        }
        if out_payload_buf.is_null() || out_meta4.is_null() {
            return VIBE_ERR_EINVAL;
        }
        let Ok(raw_buf_len) = env.get_array_length(&out_payload_buf) else {
            let _ = env.exception_clear();
            return -1;
        };
        let Ok(raw_meta_len) = env.get_array_length(&out_meta4) else {
            let _ = env.exception_clear();
            return -1;
        };
        if raw_buf_len < 0 || raw_meta_len < 4 {
            return VIBE_ERR_EINVAL;
        }
        let buf_len = raw_buf_len as usize;
        let Some(client) = get_client(client_handle as u64) else {
            return -1;
        };
        let next = match client.next_video(buf_len) {
            Ok(frame) => frame,
            Err(need) => {
                if need.bytes > i32::MAX as usize { return VIBE_ERR_EINVAL; }
                let slot = if need.flags & VIDEO_FLAG_LTR_MARK != 0 { i32::from(need.slot & 3) } else { -1 };
                let required = [need.bytes as i32, need.id as i32, i32::from(need.flags), slot];
                if env.set_int_array_region(&out_meta4, 0, &required).is_err() {
                    let _ = env.exception_clear();
                    return -1;
                }
                return VIBE_ERR_ENOSPC;
            }
        };
        let Some(frame) = next else {
            if let Some(code @ (vibe_quic_core::protocol::VSP_ERR_HOST_DISCONNECTED |
                               vibe_quic_core::protocol::VSP_ERR_HOST_UPDATING)) = client.terminal_close_code() {
                return code;
            }
            // Negative tracks are reserved to the JNI boundary. VDP1 data
            // must never reach the Annex-B splitter or hardware codec.
            let Some((base, serial, patch)) = client.desktop_patches.take_current() else { return 0; };
            if patch.len() > buf_len { return 0; }
            // SAFETY: the owned patch is live until the JNI copy returns.
            let data = unsafe { std::slice::from_raw_parts(patch.as_ptr().cast::<jbyte>(), patch.len()) };
            if env.set_byte_array_region(&out_payload_buf, 0, data).is_err() ||
                env.set_int_array_region(&out_meta4, 0, &[-1, base as i32, serial as i32, -1]).is_err() {
                let _ = env.exception_clear();
                return -1;
            }
            return patch.len() as jint;
        };
        let ltr_slot: i32 = if (frame.flags & VIDEO_FLAG_LTR_MARK) != 0 {
            (frame.mark_slot & 0x03) as i32
        } else {
            -1
        };
        let payload_len = frame.payload.len();
        // SAFETY: `jbyte` (`i8`) and `u8` have identical 1-byte layout/alignment.
        let payload_i8: &[jbyte] = unsafe {
            std::slice::from_raw_parts(frame.payload.as_ptr().cast::<jbyte>(), payload_len)
        };
        if env
            .set_byte_array_region(&out_payload_buf, 0, payload_i8)
            .is_err()
        {
            let _ = env.exception_clear();
            return -1;
        }
        let ok_meta = [
            frame.track_id as i32,
            frame.frame_id as i32,
            frame.flags as i32,
            ltr_slot,
        ];
        if env.set_int_array_region(&out_meta4, 0, &ok_meta).is_err() {
            let _ = env.exception_clear();
            return -1;
        }
        if frame.track_id == 0 { client.desktop_patches.note_video_base(frame.frame_id); }
        payload_len as jint
    }))
    .unwrap_or(-1)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeConfirmHardwareLtrDecoded(
    _env: JNIEnv,
    _class: JClass,
    client_handle: jlong,
    track_id: jint,
    ltr_slot: jint,
    frame_id: jint,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        if client_handle <= 0 {
            return -1;
        }
        if !(0..4).contains(&ltr_slot) {
            return VIBE_ERR_EINVAL;
        }
        vibe_client_confirm_ltr_decoded(
            client_handle as u64,
            (track_id & 0xFF) as u8,
            ltr_slot as u8,
            jint_to_u32_bits(frame_id),
        )
    }))
    .unwrap_or(-1)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSetWireObservability(
    _env: JNIEnv,
    _class: JClass,
    client_handle: jlong,
    enable_wire_timestamps: jboolean,
    sample_interval_frames: jint,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        if client_handle <= 0 {
            return -1;
        }
        vibe_client_set_observability(
            client_handle as u64,
            enable_wire_timestamps,
            sample_interval_frames.max(1) as u32,
        )
    }))
    .unwrap_or(-1)
}

#[inline]
fn send_uplink_mic_jni_inner(
    env: &JNIEnv,
    client_handle: jlong,
    mic_seq: jint,
    flags: u8,
    render_ref_audio_seq: jint,
    acoustic_echo_delay_us: jint,
    payload_bytes: &JByteArray,
) -> jint {
    if client_handle <= 0 || payload_bytes.is_null() {
        return -1;
    }
    let Ok(raw_len) = env.get_array_length(payload_bytes) else {
        let _ = env.exception_clear();
        return -1;
    };
    if raw_len < 0 {
        return -1;
    }
    let len = raw_len as usize;
    if len > MIC_OPUS_HARD_MAX_BYTES {
        return VIBE_ERR_EINVAL;
    }
    let seq_u16 = (mic_seq & 0xFFFF) as u16;
    let ref_u32 = jint_to_u32_bits(render_ref_audio_seq);
    let delay_u32 = acoustic_echo_delay_us.max(0) as u32;

    if len <= MIC_OPUS_STACK_FAST_BYTES {
        let mut stack_buf: [jbyte; MIC_OPUS_STACK_FAST_BYTES] = [0; MIC_OPUS_STACK_FAST_BYTES];
        if len > 0
            && env
                .get_byte_array_region(payload_bytes, 0, &mut stack_buf[..len])
                .is_err()
        {
            let _ = env.exception_clear();
            return -1;
        }
        return unsafe {
            vibe_client_send_uplink_mic_with_flags(
                client_handle as u64,
                seq_u16,
                flags,
                ref_u32,
                delay_u32,
                stack_buf.as_ptr().cast::<u8>(),
                len,
            )
        };
    }
    let Ok(vec) = env.convert_byte_array(payload_bytes) else {
        let _ = env.exception_clear();
        return -1;
    };
    unsafe {
        vibe_client_send_uplink_mic_with_flags(
            client_handle as u64,
            seq_u16,
            flags,
            ref_u32,
            delay_u32,
            vec.as_ptr(),
            vec.len(),
        )
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeIsMicUplinkActive(
    _env: JNIEnv,
    _class: JClass,
    client_handle: jlong,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        if client_handle <= 0 {
            return 0;
        }
        vibe_quic_core::ffi::vibe_client_mic_uplink_active(client_handle as u64)
    }))
    .unwrap_or(0)
}

/// `[P1-2]` Explicit-flags uplink microphone JNI sender (`"(JIIII[B)I"`), passing `MIC_FLAG_*`
/// (`0x01 = CLIENT_HW_AEC_ACTIVE`, `0x02 = VAD_SPEECH`, `0x10 = CODEC_G711_VM`) over the zero-alloc
/// `[jbyte; 256]` stack buffer (`164 B <= 256 B`).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSendUplinkMicWithFlags(
    env: JNIEnv,
    _class: JClass,
    client_handle: jlong,
    mic_seq: jint,
    mic_flags: jint,
    render_ref_audio_seq: jint,
    acoustic_echo_delay_us: jint,
    payload_bytes: JByteArray,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        send_uplink_mic_jni_inner(
            &env,
            client_handle,
            mic_seq,
            (mic_flags & 0xFF) as u8,
            render_ref_audio_seq,
            acoustic_echo_delay_us,
            &payload_bytes,
        )
    }))
    .unwrap_or(-1)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativePollE2eDiagnosticJson(
    env: JNIEnv,
    _class: JClass,
    client_handle: jlong,
    _client_decode_queue_us: jint,
    _client_decode_dur_us: jint,
    _target_frame_budget_us: jint,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        if client_handle <= 0 {
            return ptr::null_mut();
        }
        let Some((diag, delivery)) = get_client(client_handle as u64)
            .and_then(|client| client.live_delivery_diagnostic()) else { return ptr::null_mut() };
        let dominant_bottleneck = match diag.bottleneck_origin {
            1 => "HostGpuCapture",
            2 => "HostEncoderSaturated",
            3 => "NetworkFlightJitter",
            4 => "ClientDecoderBacklog",
            _ => "Balanced",
        };
        let snap = JniE2eDiagnosticSnapshot {
            wire_observability_active: true,
            delivery,
            frame_id: diag.frame_id,
            capture_us: diag.host_capture_dur_us,
            encode_queue_us: diag.host_encode_queue_us,
            encode_dur_us: diag.host_encode_dur_us,
            pacer_hold_us: diag.host_pacer_hold_us,
            corrected_one_way_net_us: diag.calibrated_net_flight_us,
            net_jitter_above_min_us: diag.net_jitter_above_min_us,
            client_reassembly_us: diag.client_reassembly_us,
            client_decode_queue_us: diag.client_decode_queue_us,
            client_decode_dur_us: diag.client_decode_dur_us,
            total_e2e_us: diag.total_glass_to_glass_us,
            bottleneck_origin: diag.bottleneck_origin,
            dominant_bottleneck,
        };
        let Ok(json) = serde_json::to_string(&snap) else {
            return ptr::null_mut();
        };
        env.new_string(&json)
            .map(|j| j.into_raw())
            .unwrap_or(ptr::null_mut())
    }))
    .unwrap_or(ptr::null_mut())
}
