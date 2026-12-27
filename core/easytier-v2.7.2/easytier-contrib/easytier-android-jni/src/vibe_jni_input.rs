//! Desktop input and IME. Keep the full unsigned sequence and frame ID space.
use std::panic::{AssertUnwindSafe, catch_unwind};

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jint, jlong, jshort};

use crate::vibe_jni::read_jstr;
use vibe_quic_core::{
    vibe_client_send_ime_commit, vibe_client_send_key_all_up_sync,
    vibe_client_send_pointer_key_and_wheel,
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
    client_handle: jlong,
    id: jint,
    seq: jint,
    buttons: jint,
    lt: jint,
    rt: jint,
    lx: jshort,
    ly: jshort,
    rx: jshort,
    ry: jshort,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        if client_handle <= 0
            || !(0..=15).contains(&id)
            || !(0..=255).contains(&lt)
            || !(0..=255).contains(&rt)
        {
            return -1;
        }
        vibe_quic_core::ffi_desktop_ext::vibe_client_send_gamepad_state(
            client_handle as u64,
            id as u8,
            jint_to_u32_bits(seq),
            jint_to_u32_bits(buttons),
            lt as u8,
            rt as u8,
            lx,
            ly,
            rx,
            ry,
        )
    }))
    .unwrap_or(-1)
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
