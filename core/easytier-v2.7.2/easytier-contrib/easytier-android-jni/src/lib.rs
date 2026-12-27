#![deny(warnings)]
//! `easytier-android-jni`: Panic-Isolated (`catch_unwind`) Android JNI Bridge for Route A+
//! EasyTier Zero-NIC Peer Pipes (`com.easytier.jni.EasyTierJNI`), VSP/1 v1.2 QUIC Session &
//! 4-Parameter Route-Override Path Handover (`com.limelight.vibe.VibeQuicNativeBridge`),
//! Zero-Alloc Stack Audio/Touch/Video Fast Paths, and `AMediaCodec` / `AAudio` Native Media Sinks.

pub mod platform_media_sink;
pub mod vibe_jni;
mod vibe_jni_file;
mod vibe_jni_input;
mod vibe_jni_media_obs;
mod vibe_jni_touch;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_round4_jni;

pub use easytier_ffi::{
    DIAG_LEVEL_INFO, KeyValuePair, clear_diagnostic_events, collect_diagnostic_events,
    collect_network_infos, easytier_pipe_bind_vsp_server, easytier_pipe_start_json,
    easytier_pipe_status_json, easytier_pipe_stop, easytier_pipe_validate_json, free_string,
    get_error_msg, get_last_error_json, init_native_diagnostics, parse_config,
    patch_port_forwards, refresh_network_routes, retain_network_instance, run_network_instance,
    set_error_msg, set_system_dns_servers, set_tun_fd,
};
pub use vibe_quic_core::ffi::*;
use jni::JNIEnv;
use jni::objects::{JClass, JObjectArray, JString};
use jni::sys::{JNI_VERSION_1_6, JavaVM, jint, jlong, jstring};
use std::ffi::{CStr, CString, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::sync::LazyLock;

/// Default Android Logcat forwarding threshold (`Warn` + `Error` enabled; never `LevelFilter::Off`).
pub const DEFAULT_ANDROID_LOG_FILTER: log::LevelFilter = log::LevelFilter::Warn;

pub(crate) static LOGGER_INIT: LazyLock<()> = LazyLock::new(|| {
    #[cfg(target_os = "android")]
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(DEFAULT_ANDROID_LOG_FILTER)
            .with_tag("EasyTier-JNI"),
    );
    if log::max_level() == log::LevelFilter::Off {
        log::set_max_level(DEFAULT_ANDROID_LOG_FILTER);
    }
    unsafe {
        let _ = init_native_diagnostics(DIAG_LEVEL_INFO);
    }
});

#[unsafe(no_mangle)]
pub extern "system" fn JNI_OnLoad(_vm: *mut JavaVM, _reserved: *mut c_void) -> jint {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        LazyLock::force(&LOGGER_INIT);
    }));
    JNI_VERSION_1_6
}

fn jstring_to_cstring(env: &mut JNIEnv, jstr: &JString) -> Result<CString, String> {
    if jstr.is_null() {
        return Err("Java String argument is null".to_string());
    }
    let java_str = env.get_string(jstr).map_err(|e| {
        let _ = env.exception_clear();
        format!("Failed to read Java String: {:?}", e)
    })?;
    let cow = java_str.to_string_lossy();
    match CString::new(cow.as_ref()) {
        Ok(c) => Ok(c),
        Err(_) => CString::new(cow.replace('\0', " "))
            .map_err(|_| "String contains invalid null byte".to_string()),
    }
}

fn c_ptr_to_jstring_and_free(env: &JNIEnv, raw_ptr: *const std::ffi::c_char) -> jstring {
    if raw_ptr.is_null() {
        return ptr::null_mut();
    }
    let rust_str = unsafe {
        let s = CStr::from_ptr(raw_ptr).to_string_lossy().into_owned();
        free_string(raw_ptr);
        s
    };
    match env.new_string(&rust_str) {
        Ok(jstr) => jstr.into_raw(),
        Err(_) => {
            let _ = env.exception_clear();
            ptr::null_mut()
        }
    }
}

fn record_jni_error(msg: &str) {
    set_error_msg(msg);
    if let Some(redacted) = fetch_last_error() {
        log::error!("{}", redacted);
    }
}

fn fetch_last_error() -> Option<String> {
    unsafe {
        let mut error_ptr: *const std::ffi::c_char = ptr::null();
        get_error_msg(&mut error_ptr);
        if error_ptr.is_null() {
            None
        } else {
            let error_str = CStr::from_ptr(error_ptr).to_string_lossy().into_owned();
            free_string(error_ptr);
            Some(error_str)
        }
    }
}

fn panic_to_string(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unexpected JNI panic".to_string()
    }
}

fn jstring_array_to_cstrings(
    env: &mut JNIEnv,
    arr: &JObjectArray,
) -> Result<Vec<CString>, String> {
    if arr.is_null() {
        return Ok(Vec::new());
    }
    let array_length = match env.get_array_length(arr) {
        Ok(len) if len >= 0 => len as usize,
        Ok(_) => 0,
        Err(e) => {
            let _ = env.exception_clear();
            return Err(format!("Failed to get array length: {:?}", e));
        }
    };
    let mut c_strings = Vec::with_capacity(array_length);
    for i in 0..array_length {
        let java_obj = match env.get_object_array_element(arr, i as i32) {
            Ok(obj) => obj,
            Err(e) => {
                let _ = env.exception_clear();
                return Err(format!("Failed to read array element {}: {:?}", i, e));
            }
        };
        if java_obj.is_null() {
            continue;
        }
        let jstr = JString::from(java_obj);
        let c_str = jstring_to_cstring(env, &jstr)?;
        c_strings.push(c_str);
    }
    Ok(c_strings)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easytier_jni_EasyTierJNI_initNativeDiagnostics(
    _env: JNIEnv,
    _class: JClass,
    min_level: jint,
) -> jint {
    LazyLock::force(&LOGGER_INIT);
    match catch_unwind(AssertUnwindSafe(|| unsafe {
        init_native_diagnostics(min_level)
    })) {
        Ok(code) => code,
        Err(p) => {
            record_jni_error(&format!(
                "initNativeDiagnostics panicked: {}",
                panic_to_string(p)
            ));
            -1
        }
    }
}

/// Route A+ Zero-NIC In-Process Capability Pipe Launcher (`0` on success, `-1` on failure).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easytier_jni_EasyTierJNI_startPeerPipeJson(
    mut env: JNIEnv,
    _class: JClass,
    pipe_config_json: JString,
) -> jint {
    LazyLock::force(&LOGGER_INIT);
    match catch_unwind(AssertUnwindSafe(|| {
        let cfg_cstr = match jstring_to_cstring(&mut env, &pipe_config_json) {
            Ok(cstr) => cstr,
            Err(e) => {
                record_jni_error(&format!("Invalid PeerPipeConfig JSON string: {}", e));
                return -1;
            }
        };
        let handle = unsafe { easytier_pipe_start_json(cfg_cstr.as_ptr()) };
        if handle > 0 { 0 } else { -1 }
    })) {
        Ok(code) => code,
        Err(p) => {
            record_jni_error(&format!(
                "startPeerPipeJson panicked: {}",
                panic_to_string(p)
            ));
            -1
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easytier_jni_EasyTierJNI_setTunFd(
    mut env: JNIEnv,
    _class: JClass,
    inst_name: JString,
    fd: jint,
) -> jint {
    LazyLock::force(&LOGGER_INIT);
    match catch_unwind(AssertUnwindSafe(|| {
        let inst_name_cstr = match jstring_to_cstring(&mut env, &inst_name) {
            Ok(cstr) => cstr,
            Err(e) => {
                record_jni_error(&format!("Invalid instance name: {}", e));
                return -1;
            }
        };
        unsafe { set_tun_fd(inst_name_cstr.as_ptr(), fd) }
    })) {
        Ok(code) => code,
        Err(p) => {
            record_jni_error(&format!("setTunFd panicked: {}", panic_to_string(p)));
            -1
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easytier_jni_EasyTierJNI_parseConfig(
    mut env: JNIEnv,
    _class: JClass,
    config: JString,
) -> jint {
    LazyLock::force(&LOGGER_INIT);
    match catch_unwind(AssertUnwindSafe(|| {
        let config_cstr = match jstring_to_cstring(&mut env, &config) {
            Ok(cstr) => cstr,
            Err(e) => {
                record_jni_error(&format!("Invalid config string: {}", e));
                return -1;
            }
        };
        unsafe { parse_config(config_cstr.as_ptr()) }
    })) {
        Ok(code) => code,
        Err(p) => {
            record_jni_error(&format!("parseConfig panicked: {}", panic_to_string(p)));
            -1
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easytier_jni_EasyTierJNI_runNetworkInstance(
    mut env: JNIEnv,
    _class: JClass,
    config: JString,
) -> jint {
    LazyLock::force(&LOGGER_INIT);
    match catch_unwind(AssertUnwindSafe(|| {
        let config_cstr = match jstring_to_cstring(&mut env, &config) {
            Ok(cstr) => cstr,
            Err(e) => {
                record_jni_error(&format!("Invalid config string: {}", e));
                return -1;
            }
        };
        unsafe { run_network_instance(config_cstr.as_ptr()) }
    })) {
        Ok(code) => code,
        Err(p) => {
            record_jni_error(&format!(
                "runNetworkInstance panicked: {}",
                panic_to_string(p)
            ));
            -1
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easytier_jni_EasyTierJNI_retainNetworkInstance(
    mut env: JNIEnv,
    _class: JClass,
    instance_names: JObjectArray,
) -> jint {
    LazyLock::force(&LOGGER_INIT);
    match catch_unwind(AssertUnwindSafe(|| {
        let c_strings = match jstring_array_to_cstrings(&mut env, &instance_names) {
            Ok(v) => v,
            Err(e) => {
                record_jni_error(&e);
                return -1;
            }
        };
        if c_strings.is_empty() {
            return unsafe { retain_network_instance(ptr::null(), 0) };
        }
        let ptrs: Vec<*const std::ffi::c_char> = c_strings.iter().map(|s| s.as_ptr()).collect();
        unsafe { retain_network_instance(ptrs.as_ptr(), ptrs.len()) }
    })) {
        Ok(code) => code,
        Err(p) => {
            record_jni_error(&format!(
                "retainNetworkInstance panicked: {}",
                panic_to_string(p)
            ));
            -1
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easytier_jni_EasyTierJNI_patchPortForwards(
    mut env: JNIEnv,
    _class: JClass,
    inst_name: JString,
    rules_json: JString,
) -> jint {
    LazyLock::force(&LOGGER_INIT);
    match catch_unwind(AssertUnwindSafe(|| {
        let inst_c = match jstring_to_cstring(&mut env, &inst_name) {
            Ok(c) => c,
            Err(e) => {
                record_jni_error(&format!("Invalid instance name: {}", e));
                return -1;
            }
        };
        let rules_c = match jstring_to_cstring(&mut env, &rules_json) {
            Ok(c) => c,
            Err(e) => {
                record_jni_error(&format!("Invalid rules JSON: {}", e));
                return -1;
            }
        };
        unsafe { patch_port_forwards(inst_c.as_ptr(), rules_c.as_ptr()) }
    })) {
        Ok(code) => code,
        Err(p) => {
            record_jni_error(&format!(
                "patchPortForwards panicked: {}",
                panic_to_string(p)
            ));
            -1
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easytier_jni_EasyTierJNI_setSystemDnsServers(
    mut env: JNIEnv,
    _class: JClass,
    dns_server_ips: JObjectArray,
) -> jint {
    LazyLock::force(&LOGGER_INIT);
    match catch_unwind(AssertUnwindSafe(|| {
        let c_strings = match jstring_array_to_cstrings(&mut env, &dns_server_ips) {
            Ok(v) => v,
            Err(e) => {
                record_jni_error(&e);
                return -1;
            }
        };
        if c_strings.is_empty() {
            return unsafe { set_system_dns_servers(ptr::null(), 0) };
        }
        let ptrs: Vec<*const std::ffi::c_char> = c_strings.iter().map(|s| s.as_ptr()).collect();
        unsafe { set_system_dns_servers(ptrs.as_ptr(), ptrs.len()) }
    })) {
        Ok(code) => code,
        Err(p) => {
            record_jni_error(&format!(
                "setSystemDnsServers panicked: {}",
                panic_to_string(p)
            ));
            -1
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easytier_jni_EasyTierJNI_refreshNetworkRoutes(
    _env: JNIEnv,
    _class: JClass,
) -> jint {
    LazyLock::force(&LOGGER_INIT);
    match catch_unwind(AssertUnwindSafe(|| refresh_network_routes())) {
        Ok(code) => code,
        Err(p) => {
            record_jni_error(&format!(
                "refreshNetworkRoutes panicked: {}",
                panic_to_string(p)
            ));
            -1
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easytier_jni_EasyTierJNI_collectNetworkInfos(
    env: JNIEnv,
    _class: JClass,
) -> jstring {
    LazyLock::force(&LOGGER_INIT);
    match catch_unwind(AssertUnwindSafe(|| {
        const MAX_INFOS: usize = 32;
        let mut infos: Vec<KeyValuePair> = (0..MAX_INFOS)
            .map(|_| KeyValuePair {
                key: ptr::null(),
                value: ptr::null(),
            })
            .collect();

        let json_str = unsafe {
            let count = collect_network_infos(infos.as_mut_ptr(), MAX_INFOS);
            if count < 0 {
                return ptr::null_mut();
            }
            let mut map_obj = serde_json::Map::new();
            for info in infos.iter().take(count as usize) {
                let key_ptr = info.key;
                let val_ptr = info.value;
                if !key_ptr.is_null() && !val_ptr.is_null() {
                    let key = CStr::from_ptr(key_ptr).to_string_lossy().into_owned();
                    let val = CStr::from_ptr(val_ptr).to_string_lossy();
                    if let Ok(parsed_val) = serde_json::from_str::<serde_json::Value>(val.trim()) {
                        map_obj.insert(key, parsed_val);
                    }
                }
                if !key_ptr.is_null() {
                    free_string(key_ptr);
                }
                if !val_ptr.is_null() {
                    free_string(val_ptr);
                }
            }
            serde_json::json!({ "map": map_obj }).to_string()
        };

        match env.new_string(&json_str) {
            Ok(jstr) => jstr.into_raw(),
            Err(_) => {
                let _ = env.exception_clear();
                ptr::null_mut()
            }
        }
    })) {
        Ok(res) => res,
        Err(p) => {
            record_jni_error(&format!(
                "collectNetworkInfos panicked: {}",
                panic_to_string(p)
            ));
            ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easytier_jni_EasyTierJNI_getLastError(
    env: JNIEnv,
    _class: JClass,
) -> jstring {
    LazyLock::force(&LOGGER_INIT);
    match catch_unwind(AssertUnwindSafe(|| unsafe {
        let mut error_ptr: *const std::ffi::c_char = ptr::null();
        get_error_msg(&mut error_ptr);
        c_ptr_to_jstring_and_free(&env, error_ptr)
    })) {
        Ok(res) => res,
        Err(_) => ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easytier_jni_EasyTierJNI_getLastErrorJson(
    env: JNIEnv,
    _class: JClass,
) -> jstring {
    LazyLock::force(&LOGGER_INIT);
    match catch_unwind(AssertUnwindSafe(|| unsafe {
        let mut json_ptr: *const std::ffi::c_char = ptr::null();
        get_last_error_json(&mut json_ptr);
        c_ptr_to_jstring_and_free(&env, json_ptr)
    })) {
        Ok(res) => res,
        Err(_) => ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easytier_jni_EasyTierJNI_collectDiagnosticEvents(
    env: JNIEnv,
    _class: JClass,
    since_seq: jlong,
    max_events: jint,
) -> jstring {
    LazyLock::force(&LOGGER_INIT);
    match catch_unwind(AssertUnwindSafe(|| unsafe {
        let seq = if since_seq < 0 { 0 } else { since_seq as u64 };
        let limit = if max_events <= 0 {
            64usize
        } else {
            max_events as usize
        };
        let mut json_ptr: *const std::ffi::c_char = ptr::null();
        let rc = collect_diagnostic_events(seq, limit, &mut json_ptr);
        if rc < 0 {
            if !json_ptr.is_null() {
                free_string(json_ptr);
            }
            return ptr::null_mut();
        }
        c_ptr_to_jstring_and_free(&env, json_ptr)
    })) {
        Ok(res) => res,
        Err(p) => {
            record_jni_error(&format!(
                "collectDiagnosticEvents panicked: {}",
                panic_to_string(p)
            ));
            ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easytier_jni_EasyTierJNI_clearDiagnosticEvents(
    _env: JNIEnv,
    _class: JClass,
) {
    LazyLock::force(&LOGGER_INIT);
    let _ = catch_unwind(AssertUnwindSafe(|| clear_diagnostic_events()));
}
