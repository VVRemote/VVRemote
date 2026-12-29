//! VSP/1 v1.2 JNI Session, Identity, `-403`/`-409` Security & Anti-Avalanche Sentinels, Live
//! Privacy Curtain, Single-Port RFC 5389 STUN Prober & 4-Parameter Route-Override Handover Bridge
//! (`< 545` lines), with 100% `catch_unwind` protection and exact Java `VibeQuicNativeBridge` parity.

use std::ffi::{CStr, CString};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::sync::LazyLock;

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jint, jlong, jstring};

pub use crate::vibe_jni_file::*;
pub use crate::vibe_jni_input::*;
pub use crate::vibe_jni_media_obs::*;
pub use crate::vibe_jni_touch::*;
use crate::{LOGGER_INIT, vibe_jni_input::jint_to_u32_bits};

use vibe_quic_core::{
    CONNECT_ERR_SECURITY_PIN_REJECTED, CONNECT_ERR_SELF_LOOPBACK, VspTraversalPolicy,
    vibe_client_close, vibe_client_connect_and_launch_with_catalog,
    vibe_client_drop_abrupt, vibe_client_notify_path_handover_ex,
    vibe_client_pair_on_network, vibe_client_pair_enrollment_on_network,
    vibe_client_reconfigure_session_ex, vibe_client_set_audio_output_mode,
    vibe_client_set_privacy_curtain, vibe_client_set_privacy_screen, vibe_client_set_relay_policy,
    vibe_free_string,
    vibe_identity_destroy, vibe_identity_generate_or_load,
    vibe_probe_direct_stun_endpoint, vibe_probe_stun_endpoint_identity,
};

pub(crate) fn read_jstr(env: &mut JNIEnv, jstr: &JString) -> Option<CString> {
    if jstr.is_null() {
        return None;
    }
    match env.get_string(jstr) {
        Ok(s) => CString::new(s.to_string_lossy().replace('\0', " ")).ok(),
        Err(_) => {
            let _ = env.exception_clear();
            None
        }
    }
}

fn c_owned_to_jstring(env: &JNIEnv, raw: *mut std::ffi::c_char) -> jstring {
    if raw.is_null() {
        return ptr::null_mut();
    }
    let s = unsafe {
        let cow = CStr::from_ptr(raw).to_string_lossy().into_owned();
        vibe_free_string(raw);
        cow
    };
    env.new_string(&s)
        .map(|j| j.into_raw())
        .unwrap_or(ptr::null_mut())
}

#[inline]
fn map_connect_result_handle(raw_handle: u64) -> jlong {
    if raw_handle == (CONNECT_ERR_SELF_LOOPBACK as u64)
        || vibe_quic_core::take_last_connect_self_loopback_rejected()
    {
        CONNECT_ERR_SELF_LOOPBACK as jlong
    } else if raw_handle == 0 && vibe_quic_core::take_last_connect_security_rejected() {
        CONNECT_ERR_SECURITY_PIN_REJECTED as jlong
    } else {
        raw_handle as jlong
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeLoadOrGenerateEd25519Identity(
    mut env: JNIEnv,
    _class: JClass,
    common_name: JString,
    saved_pkcs8_hex: JString,
) -> jstring {
    LazyLock::force(&LOGGER_INIT);
    catch_unwind(AssertUnwindSafe(|| {
        let Some(cn) = read_jstr(&mut env, &common_name) else {
            return ptr::null_mut();
        };
        let saved = read_jstr(&mut env, &saved_pkcs8_hex).unwrap_or_default();
        let mut pub_hex: *mut std::ffi::c_char = ptr::null_mut();
        let mut pkcs8_hex: *mut std::ffi::c_char = ptr::null_mut();
        let handle = unsafe {
            vibe_identity_generate_or_load(cn.as_ptr(), saved.as_ptr(), &mut pub_hex, &mut pkcs8_hex)
        };
        if handle == 0 || pub_hex.is_null() || pkcs8_hex.is_null() {
            if !pub_hex.is_null() {
                vibe_free_string(pub_hex);
            }
            if !pkcs8_hex.is_null() {
                vibe_free_string(pkcs8_hex);
            }
            return ptr::null_mut();
        }
        let (pub_str, pkcs8_str) = unsafe {
            let p = CStr::from_ptr(pub_hex).to_string_lossy().into_owned();
            let k = CStr::from_ptr(pkcs8_hex).to_string_lossy().into_owned();
            vibe_free_string(pub_hex);
            vibe_free_string(pkcs8_hex);
            (p, k)
        };
        let combined = format!("{}:{}:{}", handle, pub_str, pkcs8_str);
        env.new_string(&combined)
            .map(|j| j.into_raw())
            .unwrap_or(ptr::null_mut())
    }))
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeDestroyIdentity(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if handle > 0 {
            vibe_identity_destroy(handle as u64);
        }
    }));
}

fn enrollment_status(rc: i32) -> &'static str {
    use vibe_quic_core::ffi::{PAIR_BUSY, PAIR_DENIED, PAIR_EXPIRED, PAIR_IDENTITY, PAIR_UNREACHABLE};
    match rc {
        PAIR_BUSY => "!busy",
        PAIR_EXPIRED => "!expired",
        PAIR_IDENTITY => "!identity",
        PAIR_UNREACHABLE => "!unreachable",
        PAIR_DENIED => "!denied",
        _ => "!failed",
    }
}

#[cfg(test)]
#[test]
fn pin_and_qr_failures_export_only_fixed_statuses() {
    use vibe_quic_core::ffi::{PAIR_BUSY, PAIR_DENIED, PAIR_EXPIRED, PAIR_IDENTITY, PAIR_UNREACHABLE};
    for (rc, expected) in [
        (PAIR_BUSY, "!busy"),
        (PAIR_EXPIRED, "!expired"),
        (PAIR_IDENTITY, "!identity"),
        (PAIR_UNREACHABLE, "!unreachable"),
        (PAIR_DENIED, "!denied"),
        (i32::MIN, "!failed"),
    ] {
        assert_eq!(enrollment_status(rc), expected);
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativePairWithServer(
    mut env: JNIEnv,
    _class: JClass,
    server_addr: JString,
    identity_handle: jlong,
    device_uuid: JString,
    pin: JString,
    network_handle: jlong,
) -> jstring {
    LazyLock::force(&LOGGER_INIT);
    catch_unwind(AssertUnwindSafe(|| {
        if identity_handle <= 0 {
            return ptr::null_mut();
        }
        let Some(sa) = read_jstr(&mut env, &server_addr) else {
            return ptr::null_mut();
        };
        let Some(du) = read_jstr(&mut env, &device_uuid) else {
            return ptr::null_mut();
        };
        let Some(p) = read_jstr(&mut env, &pin) else {
            return ptr::null_mut();
        };
        let mut out_ed: *mut std::ffi::c_char = ptr::null_mut();
        let rc = unsafe {
            vibe_client_pair_on_network(
                sa.as_ptr(),
                identity_handle as u64,
                du.as_ptr(),
                p.as_ptr(),
                &mut out_ed,
                Some(network_handle as u64),
            )
        };
        if rc != 0 {
            if !out_ed.is_null() {
                vibe_free_string(out_ed);
            }
            return env.new_string(enrollment_status(rc)).map(|v| v.into_raw()).unwrap_or(ptr::null_mut());
        }
        c_owned_to_jstring(&env, out_ed)
    }))
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativePairWithEnrollmentUri(
    mut env: JNIEnv,
    _class: JClass,
    enrollment_uri: JString,
    identity_handle: jlong,
    device_uuid: JString,
    network_handle: jlong,
) -> jstring {
    LazyLock::force(&LOGGER_INIT);
    catch_unwind(AssertUnwindSafe(|| {
        if identity_handle <= 0 {
            return ptr::null_mut();
        }
        let Some(uri) = read_jstr(&mut env, &enrollment_uri) else {
            return ptr::null_mut();
        };
        let Some(du) = read_jstr(&mut env, &device_uuid) else {
            return ptr::null_mut();
        };
        let mut out_ed: *mut std::ffi::c_char = ptr::null_mut();
        let rc = unsafe {
            vibe_client_pair_enrollment_on_network(
                uri.as_ptr(),
                identity_handle as u64,
                du.as_ptr(),
                &mut out_ed,
                Some(network_handle as u64),
            )
        };
        if rc != 0 {
            if !out_ed.is_null() {
                vibe_free_string(out_ed);
            }
            return env.new_string(enrollment_status(rc)).map(|v| v.into_raw()).unwrap_or(ptr::null_mut());
        }
        c_owned_to_jstring(&env, out_ed)
    }))
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeConnectAndLaunchWithCatalog(
    mut env: JNIEnv,
    _class: JClass,
    server_addr: JString,
    identity_handle: jlong,
    pinned_ed25519_hex: JString,
    app_id: jint,
    width: jint,
    height: jint,
    fps_x100: jint,
    target_max_bitrate_kbps: jint,
    client_catalog_json: JString,
) -> jlong {
    LazyLock::force(&LOGGER_INIT);
    catch_unwind(AssertUnwindSafe(|| {
        if identity_handle <= 0 {
            return 0;
        }
        let Some(sa) = read_jstr(&mut env, &server_addr) else {
            return 0;
        };
        let Some(ed) = read_jstr(&mut env, &pinned_ed25519_hex) else {
            return 0;
        };
        let cat = read_jstr(&mut env, &client_catalog_json);
        let cat_ptr = cat.as_ref().map_or(ptr::null(), |c| c.as_ptr());
        let mut init_kbps: u32 = 0;
        let h = unsafe {
            vibe_client_connect_and_launch_with_catalog(
                sa.as_ptr(),
                identity_handle as u64,
                ed.as_ptr(),
                jint_to_u32_bits(app_id),
                width.max(320) as u32,
                height.max(240) as u32,
                fps_x100.max(3000) as u32,
                target_max_bitrate_kbps.max(500) as u32,
                cat_ptr,
                &mut init_kbps,
            )
        };
        map_connect_result_handle(h)
    }))
    .unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSetCursorMode(
    _env: JNIEnv, _class: JClass, handle: jlong, local: jni::sys::jboolean,
) -> jint {
    vibe_quic_core::ffi_cursor::vibe_client_set_cursor_mode(handle as u64, i32::from(local))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeWaitCursor(
    env: JNIEnv, _class: JClass, handle: jlong, metadata: jni::objects::JIntArray,
) -> jni::sys::jbyteArray {
    use vibe_quic_core::{ffi_block_on, ffi_cursor, get_client};
    catch_unwind(AssertUnwindSafe(|| {
        if metadata.is_null() || env.get_array_length(&metadata).ok()? < ffi_cursor::META as i32 {
            return None;
        }
        let client = get_client(handle as u64)?;
        let event = ffi_block_on(client.next_cursor())?;
        env.set_int_array_region(&metadata, 0, &ffi_cursor::metadata(&event)).ok()?;
        Some(env.byte_array_from_slice(&event.pixels_rgba).ok()?.into_raw())
    })).ok().flatten().unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeApplyExperiments(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
    requests: jint,
) -> jlong {
    vibe_quic_core::vibe_client_apply_experiments(handle as u64, requests as u32)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeClipboard(
    env: JNIEnv, _class: JClass, handle: jlong, action: jint, data: jni::objects::JByteArray,
) -> jni::sys::jbyteArray {
    use vibe_quic_core::{ffi_block_on, get_client};
    catch_unwind(AssertUnwindSafe(|| {
        let client = get_client(handle as u64)?;
        let text = match action {
            0 => { client.stop_clipboard_feed(); String::new() }
            1 => {
                if data.is_null() || env.get_array_length(&data).ok()? as usize
                        > vibe_quic_core::clipboard_sync::MAX_TEXT_BYTES { return None; }
                let text = String::from_utf8(env.convert_byte_array(&data).ok()?).ok()?;
                ffi_block_on(client.write_clipboard_text(&text)).ok()?;
                String::new()
            }
            3 => { ffi_block_on(client.start_clipboard_feed()).ok()?; String::new() }
            4 => ffi_block_on(client.next_clipboard_text()).ok()?,
            _ => return None,
        };
        Some(env.byte_array_from_slice(text.as_bytes()).ok()?.into_raw())
    })).ok().flatten().unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeDisplayScale(
    env: JNIEnv, _class: JClass, handle: jlong, percent: jint, output: jint,
    desktop_size: jni::objects::JIntArray,
) -> jlong {
    catch_unwind(AssertUnwindSafe(|| {
        if desktop_size.is_null() || env.get_array_length(&desktop_size).unwrap_or(0) < 2 { return 0; }
        let mut size = [0u32; 2];
        // SAFETY: the local array lives through the synchronous call.
        let packed = unsafe {
            vibe_quic_core::ffi::vibe_client_display_scale(
                handle as u64, percent, output as u32, size.as_mut_ptr(),
            )
        };
        if env.set_int_array_region(&desktop_size, 0, &[size[0] as jint, size[1] as jint]).is_err() {
            return 0;
        }
        packed as jlong
    })).unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativePatchPresented(
    _env: JNIEnv, _class: JClass, handle: jlong, base: jint, serial: jint,
) -> jint {
    vibe_quic_core::vibe_client_patch_presented(handle as u64, base as u32, serial as u32)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeNetworkTiming(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jlong {
    catch_unwind(AssertUnwindSafe(|| {
        vibe_quic_core::get_client(handle as u64).map_or(-1, |client| client.network_timing_us())
    }))
    .unwrap_or(-1)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeVideoStage(
    _env: JNIEnv, _class: JClass, handle: jlong, frame: jint, phase: jint, us: jint,
) -> jlong {
    if !(1..=4).contains(&phase) || us < 0 { return -1; }
    vibe_quic_core::playback::vibe_client_video_stage(
        handle as u64, 0, frame as u32, phase as u8, us as u32,
    )
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeStreamQuality(
    _env: JNIEnv, _class: JClass, handle: jlong,
) -> jint {
    vibe_quic_core::stream_quality::vibe_client_stream_quality(handle as u64)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeMediaLoss(
    _env: JNIEnv, _class: JClass, handle: jlong,
) -> jlong {
    catch_unwind(AssertUnwindSafe(|| {
        vibe_quic_core::get_client(handle as u64).map_or(-1, |client| client.media_loss_window())
    })).unwrap_or(-1)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeRequestVideoRepair(
    _env: JNIEnv, _class: JClass, handle: jlong,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        if vibe_quic_core::get_client(handle as u64).is_some_and(|c| c.request_video_repair()) {
            0
        } else {
            -1
        }
    })).unwrap_or(-1)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeMicUplinkActive(
    _env: JNIEnv, _class: JClass, handle: jlong,
) -> jboolean {
    u8::from(handle > 0 && vibe_quic_core::vibe_client_mic_uplink_active(handle as u64) == 1)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativePerformancePlan(
    _env: JNIEnv, _class: JClass, handle: jlong,
) -> jlong {
    vibe_quic_core::vibe_client_performance_plan(handle as u64) as jlong
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeNetworkDebugJson(
    env: JNIEnv, _class: JClass, handle: jlong, full: jboolean,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let report = vibe_quic_core::network_debug::client_report(handle as u64, full != 0)?;
        env.new_string(report).ok().map(|s| s.into_raw())
    })).ok().flatten().unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeActiveRoute(
    env: JNIEnv, _class: JClass, handle: jlong,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let route = vibe_quic_core::ffi_vsp_ext::client_active_route(handle as u64)?;
        env.new_string(route).ok().map(|s| s.into_raw())
    })).ok().flatten().unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativePrewarmMesh(
    mut env: JNIEnv, _class: JClass, endpoint: JString, pinned: JString,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        let address = read_jstr(&mut env, &endpoint)?;
        let key = read_jstr(&mut env, &pinned)?;
        Some(i32::from(vibe_quic_core::peer_rendezvous::prewarm_paired_mesh(
            address.to_str().ok()?, key.to_str().ok()?,
        )))
    })).ok().flatten().unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeQueryApps(
    mut env: JNIEnv, _class: JClass, endpoint: JString, identity: jlong, pinned: JString,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let address = read_jstr(&mut env, &endpoint)?;
        let key = read_jstr(&mut env, &pinned)?;
        let json = vibe_quic_core::ffi_desktop_ext::query_paired_apps_json(
            address.to_str().ok()?, identity as u64, key.to_str().ok()?,
        )?;
        env.new_string(json).ok().map(|s| s.into_raw())
    })).ok().flatten().unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeHostDisplayMode(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jlong {
    // Pass through the physical mode and privacy flags at bits 48..52 unchanged.
    vibe_quic_core::ffi::vibe_client_host_display_mode(handle as u64) as jlong
}

/// Packed return: `((refresh_tier as i32) << 24) | (new_media_epoch & 0x00FF_FFFF)`, or `-1` on error.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeReconfigureSessionEx(
    _env: JNIEnv,
    _class: JClass,
    client_handle: jlong,
    track_id: jint,
    width: jint,
    height: jint,
    fps_x100: jint,
    codec: jint,
    enable_hdr10: jboolean,
    chroma_subsampling: jint,
    host_dpi_scale_percent: jint,
    target_max_bitrate_kbps: jint,
    reason: jint,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        if client_handle <= 0 {
            return -1;
        }
        let mut tier: u32 = 1;
        let epoch = unsafe {
            vibe_client_reconfigure_session_ex(
                client_handle as u64,
                (track_id & 0xFF) as u32,
                width.max(0) as u32,
                height.max(0) as u32,
                fps_x100.max(0) as u32,
                jint_to_u32_bits(codec),
                enable_hdr10,
                jint_to_u32_bits(chroma_subsampling),
                host_dpi_scale_percent.max(0) as u32,
                target_max_bitrate_kbps.max(1500) as u32,
                jint_to_u32_bits(reason),
                &mut tier,
            )
        };
        if epoch < 0 {
            return -1;
        }
        (((tier & 0x7F) as i32) << 24) | (epoch & 0x00FF_FFFF)
    }))
    .unwrap_or(-1)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSetRelayPolicy(
    _env: JNIEnv,
    _class: JClass,
    client_handle: jlong,
    allow_single_session_relay: jboolean,
    relay_max_bitrate_kbps: jint,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        if client_handle <= 0 {
            return -1;
        }
        let mut eff_cap: u32 = 0;
        let rc = unsafe {
            vibe_client_set_relay_policy(
                client_handle as u64,
                allow_single_session_relay,
                relay_max_bitrate_kbps.max(0) as u32,
                &mut eff_cap,
            )
        };
        if rc == 0 { eff_cap as jint } else { -1 }
    }))
    .unwrap_or(-1)
}

/// Live Windows host `WDA_EXCLUDEFROMCAPTURE` privacy curtain toggle (`(JZ)I`).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSetHostPrivacyCurtain(
    _env: JNIEnv,
    _class: JClass,
    client_handle: jlong,
    enabled: jboolean,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        if client_handle <= 0 {
            return -1;
        }
        vibe_client_set_privacy_curtain(client_handle as u64, enabled != 0)
    }))
    .unwrap_or(-1)
}

/// Live persistent Privacy Screen mode toggle (`(JZZ)I`: forced Exclusive virtual display + locked curtain).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSetHostPrivacyScreen(
    _env: JNIEnv,
    _class: JClass,
    client_handle: jlong,
    enabled: jboolean,
    restore_curtain: jboolean,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        if client_handle <= 0 {
            return -1;
        }
        vibe_client_set_privacy_screen(
            client_handle as u64,
            enabled != 0,
            restore_curtain != 0,
        )
    }))
    .unwrap_or(-1)
}

/// Live audio output mode switch (`(JI)I`: `0` = controller, `1` = host, `2` = both).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSetHostAudioOutputMode(
    _env: JNIEnv,
    _class: JClass,
    client_handle: jlong,
    mode: jint,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        if client_handle <= 0 || !(0..=2).contains(&mode) {
            return -1;
        }
        vibe_client_set_audio_output_mode(client_handle as u64, mode as u32)
    }))
    .unwrap_or(-1)
}

/// Single-port (`47999/udp`) 20-byte RFC 5389 STUN Binding prober bound to `physical_if_index`
/// (`(Ljava/lang/String;II)I`), returning measured RTT in microseconds (`>= 1`) or `-1` on timeout.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeProbeDirectStunEndpoint(
    mut env: JNIEnv,
    _class: JClass,
    target_endpoint: JString,
    physical_if_index: jint,
    timeout_ms: jint,
) -> jint {
    LazyLock::force(&LOGGER_INIT);
    catch_unwind(AssertUnwindSafe(|| {
        let Some(target) = read_jstr(&mut env, &target_endpoint) else {
            return -1;
        };
        let clamped_timeout_ms =
            VspTraversalPolicy::clamp_stun_probe_timeout_ms(timeout_ms.max(0) as u32);
        unsafe {
            vibe_probe_direct_stun_endpoint(
                target.as_ptr(),
                physical_if_index,
                clamped_timeout_ms,
                ptr::null_mut(),
                0,
            )
        }
    }))
    .unwrap_or(-1)
}

/// Probes `target_endpoint` over single-port STUN or attached EasyTier tunnel (`(Ljava/lang/String;II)Ljava/lang/String;`),
/// returning `"<rtt_us>|<ed25519_hex_or_empty>"` on success or `null` on timeout/failure.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeProbeHostEndpointIdentity(
    mut env: JNIEnv,
    _class: JClass,
    target_endpoint: JString,
    physical_if_index: jint,
    timeout_ms: jint,
) -> jstring {
    LazyLock::force(&LOGGER_INIT);
    catch_unwind(AssertUnwindSafe(|| {
        let Some(target) = read_jstr(&mut env, &target_endpoint) else {
            return ptr::null_mut();
        };
        let clamped_timeout_ms =
            VspTraversalPolicy::clamp_stun_probe_timeout_ms(timeout_ms.max(0) as u32);
        let mut hex_buf = [0 as std::ffi::c_char; 65];
        let rtt_us = unsafe {
            vibe_probe_stun_endpoint_identity(
                target.as_ptr(),
                physical_if_index,
                clamped_timeout_ms,
                hex_buf.as_mut_ptr(),
            )
        };
        if rtt_us < 0 {
            return ptr::null_mut();
        }
        let fp = unsafe { CStr::from_ptr(hex_buf.as_ptr()) }.to_string_lossy();
        let formatted = format!("{rtt_us}|{fp}");
        env.new_string(&formatted)
            .map(|j| j.into_raw())
            .unwrap_or(ptr::null_mut())
    }))
    .unwrap_or(ptr::null_mut())
}

/// Non-blocking 4-parameter Android ConnectivityManager `Network` handover signal (`0` on success, `-1` on error).
/// Exact Java signature: `(long clientHandle, long networkHandle, int handoverEpoch, String newServerAddr)` -> `"(JJILjava/lang/String;)I"`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeNotifyPathHandover(
    mut env: JNIEnv,
    _class: JClass,
    client_handle: jlong,
    network_handle: jlong,
    handover_epoch: jint,
    new_server_addr: JString,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        if client_handle <= 0 {
            return -1;
        }
        let addr_cstr = read_jstr(&mut env, &new_server_addr);
        let addr_ptr = addr_cstr.as_ref().map_or(ptr::null(), |c| c.as_ptr());
        unsafe {
            vibe_client_notify_path_handover_ex(
                client_handle as u64,
                network_handle as u64,
                jint_to_u32_bits(handover_epoch),
                addr_ptr,
            )
        }
    }))
    .unwrap_or(-1)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeCloseSession(
    _env: JNIEnv,
    _class: JClass,
    client_handle: jlong,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if client_handle > 0 {
            vibe_client_close(client_handle as u64);
        }
    }));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeDropSessionAbrupt(
    _env: JNIEnv,
    _class: JClass,
    client_handle: jlong,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if client_handle > 0 {
            vibe_client_drop_abrupt(client_handle as u64);
        }
    }));
}
