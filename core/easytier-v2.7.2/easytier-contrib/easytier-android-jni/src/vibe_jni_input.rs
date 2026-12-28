//! Desktop input and IME. Keep the full unsigned sequence and frame ID space.
use std::panic::{AssertUnwindSafe, catch_unwind};

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jfloat, jint, jlong, jshort};

use crate::vibe_jni::read_jstr;
use vibe_quic_core::ffi_gamepad;
use vibe_quic_core::{
    vibe_client_send_ime_commit, vibe_client_send_key_all_up_sync, vibe_client_send_pointer_key_and_wheel,
};

/// Bitwise conversion from JVM signed `jint` (`i32`) to unsigned `u32` sequence/frame ID,
/// preserving the upper `[2^31, 2^32 - 1]` half-space without `.max(0)` / `.max(1)` truncation!
#[inline]
pub(crate) const fn jint_to_u32_bits(val: jint) -> u32 {
    val as u32
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSendImeUtf8Commit(
    mut env: JNIEnv,
    _class: JClass,
    client_handle: jlong,
    utf8_text: JString,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        if client_handle <= 0 {
            return -1;
        }
        let Some(t) = read_jstr(&mut env, &utf8_text) else {
            return -1;
        };
        unsafe { vibe_client_send_ime_commit(client_handle as u64, t.as_ptr()) }
    }))
    .unwrap_or(-1)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSendControllerSnapshot(
    _env: JNIEnv,
    _class: JClass,
    client_handle: jlong, id: jint, seq: jint, buttons: jint, lt: jint, rt: jint,
    lx: jshort, ly: jshort, rx: jshort, ry: jshort,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        if client_handle <= 0 || !(0..=15).contains(&id) || !(0..=255).contains(&lt)
            || !(0..=255).contains(&rt) { return -1; }
        vibe_quic_core::ffi_desktop_ext::vibe_client_send_gamepad_state(
            client_handle as u64, id as u8, jint_to_u32_bits(seq), jint_to_u32_bits(buttons),
            lt as u8, rt as u8, lx, ly, rx, ry,
        )
    })).unwrap_or(-1)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSetGamepadCapabilities(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
    id: jint,
    flags: jint,
) -> jint {
    // 0..7 are capabilities. 8 is an explicit removal, never combined with flags.
    if handle <= 0 || !(0..16).contains(&id) || !(0..=8).contains(&flags) {
        return -1;
    }
    ffi_gamepad::vibe_client_set_gamepad_capabilities(handle as u64, id as u8, flags as u8)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeAllowedGamepadCapabilities(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
    id: jint,
) -> jint {
    if handle <= 0 || !(0..16).contains(&id) {
        return -1;
    }
    ffi_gamepad::vibe_client_gamepad_allowed_capabilities(handle as u64, id as u8)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSendGamepadMotion(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
    id: jint,
    kind: jint,
    timestamp_us: jlong,
    x: jfloat,
    y: jfloat,
    z: jfloat,
) -> jint {
    if handle <= 0 || !(0..16).contains(&id) || !matches!(kind, 1 | 2)
        || timestamp_us <= 0 || !x.is_finite() || !y.is_finite() || !z.is_finite()
    {
        return -1;
    }
    ffi_gamepad::vibe_client_send_gamepad_motion(
        handle as u64, id as u8, kind as u8, timestamp_us as u64, x, y, z,
    )
}

// The presence bit keeps a stop for pad 0 distinct from an empty queue.
fn pack_rumble(event: ffi_gamepad::VibeCGamepadRumble) -> jlong {
    (1 << 56)
        | (jlong::from(event.controller_id) << 48)
        | (jlong::from(event.duration_ms) << 32)
        | (jlong::from(event.high) << 16)
        | jlong::from(event.low)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativePopGamepadRumble(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jlong {
    if handle <= 0 {
        return -1;
    }
    let mut event = ffi_gamepad::VibeCGamepadRumble::default();
    // SAFETY: the out pointer is writable for the duration of this synchronous pop.
    match unsafe { ffi_gamepad::vibe_client_pop_gamepad_rumble(handle as u64, &mut event) } {
        1 if event.controller_id < 16 && event.duration_ms <= 500 => pack_rumble(event),
        0 => 0,
        _ => -1,
    }
}

#[cfg(test)]
#[test]
fn rumble_preserves_zero_stop_and_unsigned_motors() {
    assert_eq!(pack_rumble(Default::default()), 1 << 56);
    let event = ffi_gamepad::VibeCGamepadRumble {
        controller_id: 15,
        duration_ms: 500,
        high: 0x8001,
        low: 0xffff,
        ..Default::default()
    };
    assert_eq!(pack_rumble(event), 0x010f_01f4_8001_ffff);
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSendPointerKeyAndWheel(
    env: JNIEnv,
    _class: JClass,
    client_handle: jlong,
    track_id: jint,
    seq: jint,
    x_or_dx: jint,
    y_or_dy: jint,
    pointer_mode_flags: jint,
    wheel_v_120: jint,
    wheel_h_120: jint,
    button_flags: jint,
    has_edge: jboolean,
    edge_is_down: jboolean,
    edge_gen: jint,
    edge_vk_code: jint,
) -> jint {
    let _ = &env;
    catch_unwind(AssertUnwindSafe(|| {
        if client_handle <= 0 {
            return -1;
        }
        // INP-R3-02: Two's-complement `as i16` truncation (never `.clamp(i16::MIN, i16::MAX)`)
        // so cumulative scroll past 273 notches (`32760 + 120`) wraps cleanly with `wrapping_sub`!
        vibe_client_send_pointer_key_and_wheel(
            client_handle as u64,
            (track_id & 0xFF) as u8,
            jint_to_u32_bits(seq),
            x_or_dx,
            y_or_dy,
            (pointer_mode_flags & 0xFF) as u8,
            wheel_v_120 as i16,
            wheel_h_120 as i16,
            jint_to_u32_bits(button_flags),
            has_edge,
            edge_is_down,
            (edge_gen & 0x3F) as u8,
            (edge_vk_code & 0xFFFF) as u16,
        )
    }))
    .unwrap_or(-1)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSendKeyAllUpSync(
    _env: JNIEnv,
    _class: JClass,
    client_handle: jlong,
    track_id: jint,
    sync_seq: jint,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        if client_handle <= 0 {
            return -1;
        }
        vibe_client_send_key_all_up_sync(
            client_handle as u64,
            (track_id & 0xFF) as u32,
            jint_to_u32_bits(sync_seq),
        )
    }))
    .unwrap_or(-1)
}
