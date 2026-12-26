#![deny(warnings)]
pub mod pipe_bridge;
mod pipe_peer_rpc;
mod pipe_servers;
#[cfg(test)]
mod pipe_peer_rpc_tests;
pub use pipe_bridge::{EasyTierRawPipeBridge, easytier_pipe_bind_vsp_server};
pub use vibe_quic_core::ffi::*;
pub use vibe_quic_core::*;
mod android_diagnostics;
mod android_events;
mod android_lifecycle;
mod android_sanitize;
mod bootstrap_retry;
pub mod pipe_config;
pub mod pipe_endpoint;
pub mod pipe_scheduler;
pub mod pipe_topology;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_round1_security;
#[cfg(test)]
mod tests_round3_peer_perf;

use std::ffi::{CStr, CString, c_char, c_int};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::sync::atomic::Ordering;

pub use android_diagnostics::{
    DIAG_LEVEL_ERROR, DIAG_LEVEL_INFO, DIAG_LEVEL_WARN, DiagnosticEvent,
    init_native_diagnostics_internal, set_error_msg,
};
pub use android_lifecycle::{
    refresh_network_routes_internal, refresh_network_routes_with_hook, route_refresh_exec_count,
};
pub use android_sanitize::{
    LocalVipContext, canonicalize_embedded_ip, is_valid_forward_dst_ip,
    is_valid_forward_dst_socket_addr, sanitize_config_loopback_forwards,
};
pub use pipe_endpoint::{
    EasyTierRawPipe, PeerPipeConfig, RawPeerLinkKind, RawPeerPathSnapshot, RawPipeStatusReport,
    VSP_RAW_PIPE_MAGIC, active_default_raw_pipe, get_raw_pipe, start_raw_pipe, stop_raw_pipe,
};

use android_diagnostics::{
    DIAGNOSTIC_RING, ERROR_MSG, LAST_ERROR_EVENT, MIN_DIAG_LEVEL, SecretRedactor, guard_ffi_int,
    make_safe_cstring, record_ffi_error,
};
use android_lifecycle::{
    collect_network_infos_internal, parse_config_internal, patch_port_forwards_internal,
    retain_network_instance_internal, run_network_instance_internal, set_tun_fd_internal,
};
use android_sanitize::apply_system_dns_servers;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct KeyValuePair {
    pub key: *const c_char,
    pub value: *const c_char,
}

/// # Safety
/// Initialize native diagnostics and runtime guards (SIGPIPE, rustls crypto provider, tracing ring).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn init_native_diagnostics(min_level: c_int) -> c_int {
    guard_ffi_int("init_native_diagnostics", || {
        init_native_diagnostics_internal(min_level)
    })
}

/// # Safety
/// Set the tun fd on a running instance (retained for C-ABI symbol compatibility).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn set_tun_fd(inst_name: *const c_char, fd: c_int) -> c_int {
    guard_ffi_int("set_tun_fd", || unsafe { set_tun_fd_internal(inst_name, fd) })
}

/// # Safety
/// Get the last error message (sanitized plaintext).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn get_error_msg(out: *mut *const c_char) {
    if out.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let msg = match ERROR_MSG.lock() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        };
        if msg.is_empty() {
            unsafe {
                *out = ptr::null();
            }
        } else {
            let cstr = make_safe_cstring(&msg);
            unsafe {
                *out = cstr.into_raw();
            }
        }
    }));
}

/// # Safety
/// Get the last error event as structured JSON.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn get_last_error_json(out: *mut *const c_char) {
    if out.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let ev_opt = match LAST_ERROR_EVENT.lock() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        };
        match ev_opt.and_then(|ev| serde_json::to_string(&ev).ok()) {
            Some(json) if !json.is_empty() => {
                let cstr = make_safe_cstring(&json);
                unsafe {
                    *out = cstr.into_raw();
                }
            }
            _ => unsafe {
                *out = ptr::null();
            },
        }
    }));
}

/// # Safety
/// Collect structured diagnostic events strictly newer than `since_seq`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn collect_diagnostic_events(
    since_seq: u64,
    max_events: usize,
    out: *mut *const c_char,
) -> c_int {
    if out.is_null() {
        return -1;
    }
    guard_ffi_int("collect_diagnostic_events", || {
        let batch = DIAGNOSTIC_RING.collect(since_seq, max_events);
        match serde_json::to_string(&batch) {
            Ok(json) => {
                let cstr = make_safe_cstring(&json);
                unsafe {
                    *out = cstr.into_raw();
                }
                batch.events.len() as c_int
            }
            Err(e) => {
                unsafe {
                    *out = ptr::null();
                }
                record_ffi_error(
                    1008,
                    "ET_DIAG_SERIALIZE_FAILED",
                    "collect_diagnostic_events",
                    "",
                    &format!("failed to serialize diagnostic events: {}", e),
                );
                -1
            }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn clear_diagnostic_events() {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        DIAGNOSTIC_RING.clear();
    }));
}

#[unsafe(no_mangle)]
pub extern "C" fn free_string(s: *const c_char) {
    if s.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        let _ = CString::from_raw(s as *mut c_char);
    }));
}

/// # Safety
/// Parse and validate JSON `PeerPipeConfig` or TOML config with pre-parse secret redaction.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn parse_config(cfg_str: *const c_char) -> c_int {
    guard_ffi_int("parse_config", || unsafe { parse_config_internal(cfg_str) })
}

/// # Safety
/// Start or replace a headless network instance (or `EasyTierRawPipe` when passed JSON `PeerPipeConfig`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn run_network_instance(cfg_str: *const c_char) -> c_int {
    guard_ffi_int("run_network_instance", || unsafe {
        run_network_instance_internal(cfg_str)
    })
}

/// # Safety
/// Retain only the specified network instances / raw pipes (or stop all when `length == 0`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn retain_network_instance(
    inst_names: *const *const c_char,
    length: usize,
) -> c_int {
    guard_ffi_int("retain_network_instance", || unsafe {
        retain_network_instance_internal(inst_names, length)
    })
}

/// # Safety
/// Collect running instance / raw pipe snapshots.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn collect_network_infos(
    infos: *mut KeyValuePair,
    max_length: usize,
) -> c_int {
    guard_ffi_int("collect_network_infos", || unsafe {
        collect_network_infos_internal(infos, max_length)
    })
}

/// # Safety
/// Permanently disabled in VSP/1 v1.2 headless raw-pipe mode: logs `WARN` diagnostic and returns `-2`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn patch_port_forwards(
    inst_name: *const c_char,
    rules_json: *const c_char,
) -> c_int {
    guard_ffi_int("patch_port_forwards", || unsafe {
        patch_port_forwards_internal(inst_name, rules_json)
    })
}

/// # Safety
/// Push Android active-network LinkProperties DNS servers into EasyTier resolver.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn set_system_dns_servers(
    dns_ips: *const *const c_char,
    length: usize,
) -> c_int {
    guard_ffi_int("set_system_dns_servers", || unsafe {
        apply_system_dns_servers(dns_ips, length)
    })
}

/// Trigger single-flight coalesced route/interface refresh on Android network transitions.
#[unsafe(no_mangle)]
pub extern "C" fn refresh_network_routes() -> c_int {
    guard_ffi_int("refresh_network_routes", refresh_network_routes_internal)
}

/// # Safety
/// Validate a JSON-encoded `PeerPipeConfig` (`0` on valid config after self-loop stripping, `-1` on error).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn easytier_pipe_validate_json(cfg_json: *const c_char) -> c_int {
    guard_ffi_int("easytier_pipe_validate_json", || {
        let _ = init_native_diagnostics_internal(MIN_DIAG_LEVEL.load(Ordering::Relaxed));
        if cfg_json.is_null() {
            record_ffi_error(
                1001,
                "ET_NULL_ARG",
                "easytier_pipe_validate_json",
                "",
                "cfg_json pointer is null",
            );
            return -1;
        }
        let raw = unsafe { CStr::from_ptr(cfg_json).to_string_lossy().into_owned() };
        SecretRedactor::register_from_toml(&raw);
        let mut cfg = match serde_json::from_str::<PeerPipeConfig>(raw.trim()) {
            Ok(c) => c,
            Err(e) => {
                record_ffi_error(
                    1021,
                    "ET_PIPE_JSON_INVALID",
                    "easytier_pipe_validate_json",
                    "",
                    &format!("invalid PeerPipeConfig JSON: {}", e),
                );
                return -1;
            }
        };
        match cfg.validate_and_sanitize() {
            Ok(_) => 0,
            Err(msg) => {
                record_ffi_error(
                    1022,
                    "ET_PIPE_CONFIG_INVALID",
                    "easytier_pipe_validate_json",
                    &cfg.instance_name,
                    &msg,
                );
                -1
            }
        }
    })
}

/// # Safety
/// Start an in-process `EasyTierRawPipe` from JSON `PeerPipeConfig`. Returns positive handle (`> 0`) or `-1` on error.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn easytier_pipe_start_json(cfg_json: *const c_char) -> i64 {
    match catch_unwind(AssertUnwindSafe(|| {
        let _ = init_native_diagnostics_internal(MIN_DIAG_LEVEL.load(Ordering::Relaxed));
        if cfg_json.is_null() {
            record_ffi_error(
                1001,
                "ET_NULL_ARG",
                "easytier_pipe_start_json",
                "",
                "cfg_json pointer is null",
            );
            return -1i64;
        }
        let raw = unsafe { CStr::from_ptr(cfg_json).to_string_lossy().into_owned() };
        SecretRedactor::register_from_toml(&raw);
        let cfg = match serde_json::from_str::<PeerPipeConfig>(raw.trim()) {
            Ok(c) => c,
            Err(e) => {
                record_ffi_error(
                    1021,
                    "ET_PIPE_JSON_INVALID",
                    "easytier_pipe_start_json",
                    "",
                    &format!("invalid PeerPipeConfig JSON: {}", e),
                );
                return -1i64;
            }
        };
        let inst_name = cfg.instance_name.clone();
        match start_raw_pipe(cfg) {
            Ok((handle, _)) => handle as i64,
            Err(msg) => {
                record_ffi_error(
                    1023,
                    "ET_PIPE_START_FAILED",
                    "easytier_pipe_start_json",
                    &inst_name,
                    &msg,
                );
                -1i64
            }
        }
    })) {
        Ok(handle) => handle,
        Err(_) => {
            record_ffi_error(
                1999,
                "ET_FFI_PANIC",
                "easytier_pipe_start_json",
                "",
                "easytier_pipe_start_json panicked",
            );
            -1
        }
    }
}

/// Stop an active `EasyTierRawPipe` by handle (`0` on success, `-1` if handle not found).
#[unsafe(no_mangle)]
pub extern "C" fn easytier_pipe_stop(pipe_handle: u64) -> c_int {
    guard_ffi_int("easytier_pipe_stop", || {
        if stop_raw_pipe(pipe_handle) {
            0
        } else {
            record_ffi_error(
                1024,
                "ET_PIPE_NOT_FOUND",
                "easytier_pipe_stop",
                "",
                &format!("raw pipe handle {} not found", pipe_handle),
            );
            -1
        }
    })
}

/// # Safety
/// Query status and reachable peer topology snapshot of an active `EasyTierRawPipe` as JSON (`0` on success, `-1` on error).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn easytier_pipe_status_json(
    pipe_handle: u64,
    out_json: *mut *const c_char,
) -> c_int {
    if out_json.is_null() {
        return -1;
    }
    guard_ffi_int("easytier_pipe_status_json", || {
        let pipe_opt = if pipe_handle == 0 {
            active_default_raw_pipe()
        } else {
            get_raw_pipe(pipe_handle)
        };
        let Some(pipe) = pipe_opt else {
            unsafe {
                *out_json = ptr::null();
            }
            record_ffi_error(
                1024,
                "ET_PIPE_NOT_FOUND",
                "easytier_pipe_status_json",
                "",
                &format!("raw pipe handle {} not found", pipe_handle),
            );
            return -1;
        };

        let report = pipe.status_report();
        match serde_json::to_string(&report) {
            Ok(json) => {
                let redacted = SecretRedactor::redact(&json);
                let cstr = make_safe_cstring(&redacted);
                unsafe {
                    *out_json = cstr.into_raw();
                }
                0
            }
            Err(e) => {
                unsafe {
                    *out_json = ptr::null();
                }
                record_ffi_error(
                    1025,
                    "ET_PIPE_STATUS_SERIALIZE_FAILED",
                    "easytier_pipe_status_json",
                    pipe.instance_name(),
                    &format!("failed to serialize raw pipe status: {}", e),
                );
                -1
            }
        }
    })
}
