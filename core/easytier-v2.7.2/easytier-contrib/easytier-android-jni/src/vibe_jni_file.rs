//! Panic-isolated Android JNI bindings for VSP/1 v1.2 Bidirectional Resumable File & Folder
//! Browser, Transfer Streams, and Host-to-Controller Push Offers.

use std::ffi::CStr;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::sync::LazyLock;

use jni::JNIEnv;
use jni::objects::{JByteArray, JClass, JString};
use jni::sys::{jboolean, jint, jlong, jstring};

use vibe_quic_core::{
    vibe_client_pop_host_file_offer_json, vibe_file_list_dir_json, vibe_file_mkdir,
    vibe_file_session_close, vibe_file_session_connect, vibe_file_transfer_end,
    vibe_file_transfer_io, vibe_file_transfer_open, vibe_file_walk_dir_json, vibe_free_string,
};

use crate::LOGGER_INIT;
use crate::vibe_jni::read_jstr;

fn owned_c_to_jstring(env: &JNIEnv, raw: *mut std::ffi::c_char) -> jstring {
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

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeFileSessionConnect(
    mut env: JNIEnv,
    _class: JClass,
    server_addr: JString,
    client_identity_handle: jlong,
    pinned_ed25519_hex: JString,
) -> jlong {
    LazyLock::force(&LOGGER_INIT);
    catch_unwind(AssertUnwindSafe(|| {
        if client_identity_handle <= 0 {
            return 0;
        }
        let Some(addr) = read_jstr(&mut env, &server_addr) else {
            return 0;
        };
        let Some(pin) = read_jstr(&mut env, &pinned_ed25519_hex) else {
            return 0;
        };
        unsafe {
            vibe_file_session_connect(addr.as_ptr(), client_identity_handle as u64, pin.as_ptr())
                as jlong
        }
    }))
    .unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeFileSessionClose(
    _env: JNIEnv,
    _class: JClass,
    file_session_handle: jlong,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if file_session_handle > 0 {
            vibe_file_session_close(file_session_handle as u64);
        }
    }));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeFileListDirJson(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    is_stream_client: jboolean,
    path: JString,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        if handle <= 0 {
            return ptr::null_mut();
        }
        let path_c = read_jstr(&mut env, &path);
        let ptr_path = path_c.as_ref().map_or(ptr::null(), |c| c.as_ptr());
        let raw = unsafe {
            vibe_file_list_dir_json(handle as u64, jint::from(is_stream_client != 0), ptr_path)
        };
        owned_c_to_jstring(&env, raw)
    }))
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeFileWalkDirJson(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    is_stream_client: jboolean,
    spec: JString,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        if handle <= 0 {
            return ptr::null_mut();
        }
        let Some(spec_c) = read_jstr(&mut env, &spec) else {
            return ptr::null_mut();
        };
        let raw = unsafe {
            vibe_file_walk_dir_json(
                handle as u64,
                jint::from(is_stream_client != 0),
                spec_c.as_ptr(),
            )
        };
        owned_c_to_jstring(&env, raw)
    }))
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeFileMkdir(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    is_stream_client: jboolean,
    base_dir: JString,
    rel_dir: JString,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        if handle <= 0 {
            return -1;
        }
        let base_c = read_jstr(&mut env, &base_dir);
        let Some(rel_c) = read_jstr(&mut env, &rel_dir) else {
            return -1;
        };
        let base_ptr = base_c.as_ref().map_or(ptr::null(), |c| c.as_ptr());
        unsafe {
            vibe_file_mkdir(
                handle as u64,
                jint::from(is_stream_client != 0),
                base_ptr,
                rel_c.as_ptr(),
            )
        }
    }))
    .unwrap_or(-1)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeFileTransferOpen(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    is_stream_client: jboolean,
    is_upload: jboolean,
    spec_json: JString,
    expected_bytes: jlong,
    expected_fp_hex: JString,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        if handle <= 0 {
            return ptr::null_mut();
        }
        let Some(spec_c) = read_jstr(&mut env, &spec_json) else {
            return ptr::null_mut();
        };
        let fp_c = read_jstr(&mut env, &expected_fp_hex);
        let fp_ptr = fp_c.as_ref().map_or(ptr::null(), |c| c.as_ptr());
        let mut meta_raw: *mut std::ffi::c_char = ptr::null_mut();
        let sid = unsafe {
            vibe_file_transfer_open(
                handle as u64,
                jint::from(is_stream_client != 0),
                jint::from(is_upload != 0),
                spec_c.as_ptr(),
                expected_bytes,
                fp_ptr,
                &mut meta_raw,
            )
        };
        let meta_str = if meta_raw.is_null() {
            String::from("{}")
        } else {
            unsafe {
                let s = CStr::from_ptr(meta_raw).to_string_lossy().into_owned();
                vibe_free_string(meta_raw);
                s
            }
        };
        let combined = format!("{sid}|{meta_str}");
        env.new_string(&combined)
            .map(|j| j.into_raw())
            .unwrap_or(ptr::null_mut())
    }))
    .unwrap_or(ptr::null_mut())
}

/// Executes one chunk read or write on `stream_handle`:
/// - `is_upload`: pass `length >= 0` (`bytes_written` returned) — internally determined by stream state!
///   Wait: for upload we read `buffer[0..length]` before calling `vibe_file_transfer_io`, and for
///   download we write `buffer[0..n]` after calling `vibe_file_transfer_io`. We pass `is_upload`
///   via `length` sign or explicit `jboolean`? Passing explicit `is_upload: jboolean` avoids copying
///   64 KiB unnecessarily on download!
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeFileTransferIo(
    env: JNIEnv,
    _class: JClass,
    stream_handle: jlong,
    is_upload: jboolean,
    buffer: JByteArray,
    length: jint,
) -> jlong {
    catch_unwind(AssertUnwindSafe(|| {
        if stream_handle <= 0 || buffer.is_null() || length < 0 {
            return -1;
        }
        let len = length as usize;
        let arr_len = match env.get_array_length(&buffer) {
            Ok(n) if n >= 0 => n as usize,
            _ => {
                let _ = env.exception_clear();
                return -1;
            }
        };
        if len > arr_len || len > 1024 * 1024 {
            return -1;
        }
        if is_upload != 0 {
            if len == 0 {
                return 0;
            }
            let mut tmp = vec![0i8; len];
            if env.get_byte_array_region(&buffer, 0, &mut tmp).is_err() {
                let _ = env.exception_clear();
                return -1;
            }
            unsafe { vibe_file_transfer_io(stream_handle as u64, tmp.as_mut_ptr() as *mut u8, len) }
        } else {
            if len == 0 {
                return -1;
            }
            let mut tmp = vec![0u8; len];
            let n = unsafe { vibe_file_transfer_io(stream_handle as u64, tmp.as_mut_ptr(), len) };
            if n > 0 {
                let i8_slice =
                    unsafe { std::slice::from_raw_parts(tmp.as_ptr() as *const i8, n as usize) };
                if env.set_byte_array_region(&buffer, 0, i8_slice).is_err() {
                    let _ = env.exception_clear();
                    return -1;
                }
            }
            n
        }
    }))
    .unwrap_or(-1)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativeFileTransferEnd(
    env: JNIEnv,
    _class: JClass,
    stream_handle: jlong,
    commit: jboolean,
    delete_remote_part: jboolean,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        if stream_handle <= 0 {
            return ptr::null_mut();
        }
        let raw = vibe_file_transfer_end(
            stream_handle as u64,
            jint::from(commit != 0),
            jint::from(delete_remote_part != 0),
        );
        owned_c_to_jstring(&env, raw)
    }))
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_vibe_VibeQuicNativeBridge_nativePopHostFileOfferJson(
    env: JNIEnv,
    _class: JClass,
    client_handle: jlong,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        if client_handle <= 0 {
            return ptr::null_mut();
        }
        let raw = vibe_client_pop_host_file_offer_json(client_handle as u64);
        owned_c_to_jstring(&env, raw)
    }))
    .unwrap_or(ptr::null_mut())
}
