//! Unified VSP/1 v1.2 C-ABI Surface (`ffi.rs`, `< 200` lines):
//! - Host Privacy Curtain (`vibe_client_set_privacy_curtain`, `vibe_server_pop_privacy_curtain_event`),
//! - Active Client Ed25519 Identity & Graceful-Disconnect FFI (`vibe_server_active_client_ed25519_hex`),
//! - Clean-Room RFC 6886/6887/UPnP Gateway Port-Mapper (`vibe_server_start_gateway_port_mapper`,
//!   `vibe_server_query_mapped_wan_endpoint` rejecting `100.64.0.0/10` CGNAT),
//! - Direct Single-Port RFC 5389 STUN Prober (`vibe_probe_direct_stun_endpoint`, `[25..=5000] ms` SSOT clamp),
//! - Plus consolidated re-exports of all `vibe-quic-core` C-ABI modules.

use std::ffi::{c_char, c_int};
use std::time::Duration;

use crate::net_traversal_policy::VspTraversalPolicy;
use crate::portmap_gateway::{
    query_global_effective_wan_endpoint, set_global_manual_wan_override,
    start_global_gateway_port_mapper, stop_global_gateway_port_mapper,
};
use crate::stun_mux::probe_stun_binding_sync;
use crate::{cstr_to_string, ffi_block_on, ffi_catch, get_client, get_server};

pub use crate::ffi_abr::*;
pub use crate::ffi_clipboard::*;
pub use crate::ffi_cursor::*;
pub use crate::ffi_gamepad::*;
pub use crate::privacy_state::{
    vibe_server_report_display_mismatch, vibe_server_report_display_wait, vibe_server_report_privacy_curtain,
};
pub use crate::display_scale::{VibeDisplayScaleInfo, vibe_server_pump_display_scale};
pub use crate::host_actions::{vibe_server_enable_host_actions, vibe_server_pump_host_action};
pub use crate::ffi_analytics::*;
pub use crate::ffi_desktop_ext::*;
pub use crate::desktop_enrollment::vibe_server_pump_enrollment;
pub use crate::desktop_media::vibe_server_set_desktop_media_capabilities;
pub use crate::ffi_patch::*;
pub use crate::experiment_control::{
    vibe_client_apply_experiments, vibe_server_pump_experiments,
};
pub use crate::ffi_phase2_ext::*;
pub use crate::ffi_server_io::*;
pub use crate::ffi_touch_video::*;
pub use crate::ffi_types::*;
pub use crate::ffi_vsp_ext::*;
pub use crate::host_pin::{vibe_server_controller_pin_status, vibe_server_submit_controller_pin};
pub use crate::server_input::VibeCServerInputEvent;
pub use crate::{
    vibe_client_close, vibe_client_connect_and_launch, vibe_client_pair,
    vibe_client_send_uplink_mic, vibe_client_set_observability,
    vibe_server_authorize_ed25519, vibe_server_clear_authorized_ed25519,
    vibe_server_is_wire_observability_enabled, vibe_server_publish_presence,
    vibe_server_set_observability, vibe_server_set_pin, vibe_server_start, vibe_server_start_desktop,
    vibe_server_start_desktop_managed,
    vibe_server_stop,
};

/// Toggles Windows host `WDA_EXCLUDEFROMCAPTURE` privacy curtain live (`NOTICE_SET_PRIVACY_CURTAIN = 7`).
/// Returns `0` on success, `< 0` (`-1`) on invalid handle or transport error.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_set_privacy_curtain(client_handle: u64, enabled: bool) -> c_int {
    ffi_catch!(-1, || {
        let Some(client) = get_client(client_handle) else {
            return -1;
        };
        match ffi_block_on(client.set_host_privacy_curtain(enabled)) {
            Ok(()) => 0,
            Err(_) => -1,
        }
    })
}

/// Toggles persistent host Privacy Screen mode (forced Exclusive virtual display + locked curtain).
/// Returns `0` when acknowledged by the host, `-1` on invalid handle or transport error.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_set_privacy_screen(
    client_handle: u64,
    enabled: bool,
    restore_curtain: bool,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(client) = get_client(client_handle) else {
            return -1;
        };
        match ffi_block_on(client.set_privacy_screen_mode(enabled, restore_curtain)) {
            Ok(()) => 0,
            Err(_) => -1,
        }
    })
}

/// Switches live audio output routing (`0` = controller only, `1` = host only, `2` = both).
/// Returns `0` when acknowledged by the host, `-1` when rejected (e.g. locked by Privacy Screen) or offline.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_set_audio_output_mode(client_handle: u64, mode: u32) -> c_int {
    ffi_catch!(-1, || {
        let Some(client) = get_client(client_handle) else {
            return -1;
        };
        match ffi_block_on(client.set_audio_output_mode(mode)) {
            Ok(_) => 0,
            Err(_) => -1,
        }
    })
}

/// Drops a dead/reconnecting client transport handle without sending `NOTICE_CLIENT_TEARDOWN`.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_drop_abrupt(client_handle: u64) {
    ffi_catch!((), || {
        if let Some((_, c)) = crate::CLIENTS.remove(&client_handle) {
            c.close_abrupt();
        }
    });
}

/// Returns `1` if persistent Privacy Screen mode is currently locked active on `server_handle`, `0` if unlocked.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_is_privacy_screen_locked(server_handle: u64) -> c_int {
    ffi_catch!(0, || {
        get_server(server_handle).map_or(0, |srv| {
            c_int::from(srv.state.privacy_screen_locked.load(std::sync::atomic::Ordering::Acquire))
        })
    })
}

/// Restore the outgoing host's privacy lock before the new capture loop starts.
/// A controller that has already launched owns its own settings.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_restore_update_privacy(server_handle: u64) -> c_int {
    ffi_catch!(0, || {
        use std::sync::atomic::Ordering;
        let Some(srv) = get_server(server_handle) else { return 0 };
        let Ok(active) = srv.state.active_connection.write() else { return 0 };
        if active.as_ref().is_some_and(|c| c.media_session_id.load(Ordering::Acquire) != 0) {
            return i32::from(srv.state.privacy_screen_locked.load(Ordering::Acquire));
        }
        srv.state.privacy_screen_locked.store(true, Ordering::Release);
        srv.state.host_pump.notify();
        1
    })
}

/// Clears persistent Privacy Screen lock locally on the host (e.g., `Ctrl+Alt+Shift+P` or host UI override)
/// and restores any active session's `display_mode` back to its `base_display_mode`.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_clear_privacy_screen_lock(server_handle: u64) -> c_int {
    ffi_catch!(-1, || {
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        srv.state
            .privacy_screen_locked
            .store(false, std::sync::atomic::Ordering::Release);
        if let Ok(active) = srv.state.active_connection.read()
            && let Some(client) = active.as_ref()
        {
            let base = client
                .base_display_mode
                .load(std::sync::atomic::Ordering::Acquire);
            client
                .display_mode
                .store(base, std::sync::atomic::Ordering::Release);
            client
                .curtain_enabled
                .store(false, std::sync::atomic::Ordering::Release);
            let base_audio = client
                .base_audio_mode
                .load(std::sync::atomic::Ordering::Acquire)
                .min(crate::protocol::AUDIO_OUTPUT_BOTH);
            client
                .audio_mode
                .store(base_audio, std::sync::atomic::Ordering::Release);
            srv.state
                .last_effective_audio_mode
                .store(base_audio, std::sync::atomic::Ordering::Release);
        }
        0
    })
}

/// Queries the active media session's effective audio output mode (`0` = controller, `1` = host, `2` = both),
/// returning `-1` when `session_id` is inactive.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_audio_output_mode(server_handle: u64, session_id: u64) -> c_int {
    ffi_catch!(-1, || {
        get_server(server_handle)
            .and_then(|srv| srv.state.streaming_client())
            .filter(|c| session_id != 0 && c.media_session_id.load(std::sync::atomic::Ordering::Acquire) == session_id)
            .map_or(-1, |c| c.audio_mode.load(std::sync::atomic::Ordering::Acquire) as c_int)
    })
}

/// Queries the active media session's negotiated downlink audio channel layout bitmask
/// (`AUDIO_LAYOUT_STEREO_2_0 = 1`, `AUDIO_LAYOUT_SURROUND_5_1 = 2`, `AUDIO_LAYOUT_SURROUND_7_1 = 4`),
/// returning `-1` when `session_id` is inactive.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_audio_channel_layout(server_handle: u64, session_id: u64) -> c_int {
    ffi_catch!(-1, || {
        get_server(server_handle)
            .and_then(|srv| srv.state.streaming_client())
            .filter(|c| session_id != 0 && c.media_session_id.load(std::sync::atomic::Ordering::Acquire) == session_id)
            .map_or(-1, |c| c.downlink_audio_layout.load(std::sync::atomic::Ordering::Acquire) as c_int)
    })
}

/// Queries the retained host audio output mode across reconnect grace or persistent Privacy Screen lock
/// (`0` = keep host muted for controller-only/privacy-screen, `1` = host, `2` = both).
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_retained_audio_output_mode(server_handle: u64) -> c_int {
    ffi_catch!(crate::protocol::AUDIO_OUTPUT_HOST as c_int, || {
        let Some(srv) = get_server(server_handle) else {
            return crate::protocol::AUDIO_OUTPUT_HOST as c_int;
        };
        if srv.state.privacy_screen_locked.load(std::sync::atomic::Ordering::Acquire) {
            return crate::protocol::AUDIO_OUTPUT_CONTROLLER as c_int;
        }
        srv.state
            .last_effective_audio_mode
            .load(std::sync::atomic::Ordering::Acquire)
            .min(crate::protocol::AUDIO_OUTPUT_BOTH) as c_int
    })
}

/// Pops the next queued host privacy curtain state (`0` = dismiss, `1` = enable).
/// Returns `1` when an event was written into `*out_enabled`, `0` when empty, or `-1` on error.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_pop_privacy_curtain_event(
    server_handle: u64,
    out_enabled: *mut u8,
) -> c_int {
    ffi_catch!(-1, || {
        if out_enabled.is_null() {
            return -1;
        }
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        match srv.pop_privacy_curtain_event() {
            Some(v) => {
                unsafe {
                    *out_enabled = u8::from(v != 0);
                }
                1
            }
            None => 0,
        }
    })
}

/// Queries the active `vibe-stream/1` client's 64-char lowercase hex Ed25519 identity and whether
/// the most recent session disconnect was graceful (`NOTICE_CLIENT_TEARDOWN` = `1`, timeout/drop = `0`):
/// - Returns `1` if a client is **currently connected** (writing 64-char hex + `'\0'` to `out_hex65`);
/// - Returns `0` if **no client is currently connected** (writing the last disconnected client's 64-char
///   hex + `'\0'`, or empty `"\0"` if none has connected yet, plus `*out_last_disconnect_was_graceful`);
/// - Returns `-1` on invalid `server_handle` or null `out_hex65`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_active_client_ed25519_hex(
    server_handle: u64,
    out_hex65: *mut c_char,
    out_last_disconnect_was_graceful: *mut u8,
) -> c_int {
    ffi_catch!(-1, || {
        if out_hex65.is_null() {
            return -1;
        }
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        let (connected, hex_opt, graceful) = srv.active_client_ed25519_status();
        if !out_last_disconnect_was_graceful.is_null() {
            unsafe {
                *out_last_disconnect_was_graceful = u8::from(graceful);
            }
        }
        unsafe {
            if let Some(ref hex) = hex_opt
                && hex.len() == 64
            {
                std::ptr::copy_nonoverlapping(hex.as_ptr() as *const c_char, out_hex65, 64);
                *out_hex65.add(64) = 0;
            } else {
                *out_hex65 = 0;
            }
        }
        c_int::from(connected)
    })
}

/// Starts or refreshes the clean-room background RFC 6887 PCP v2 -> RFC 6886 NAT-PMP -> UPnP-IGD
/// WAN port-mapper for `udp_port` (`0` = started/refreshed, `-1` on invalid `udp_port == 0`).
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_start_gateway_port_mapper(udp_port: u16, lease_secs: u32) -> c_int {
    ffi_catch!(-1, || {
        if start_global_gateway_port_mapper(udp_port, lease_secs).is_ok() {
            0
        } else {
            -1
        }
    })
}

/// Stops automatic router UPnP/NAT-PMP/PCP gateway port-mapping and clears any cached automatic lease.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_stop_gateway_port_mapper() -> c_int {
    ffi_catch!(-1, || {
        stop_global_gateway_port_mapper();
        0
    })
}

/// Configures or clears a manual WAN IP or DDNS hostname override (`vsp_external_wan_host` +
/// `vsp_external_wan_port`). Passing null or empty `host_str` clears the manual override and
/// restores automatic gateway mapping (`0` = ok, `-1` = invalid port `1..1023` or malformed host).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_set_manual_wan_endpoint(
    host_str: *const c_char,
    external_port: u16,
    fallback_internal_port: u16,
) -> c_int {
    ffi_catch!(-1, || {
        let host = if host_str.is_null() {
            String::new()
        } else {
            match cstr_to_string(host_str) {
                Some(s) => s,
                None => return -1,
            }
        };
        if set_global_manual_wan_override(&host, external_port, fallback_internal_port).is_ok() {
            0
        } else {
            -1
        }
    })
}

/// Writes the active globally routable mapped WAN `"ip:port\0"` into `out_buf`:
/// - Returns `1` when a verified public WAN mapping exists and fits in `buf_cap`;
/// - Returns `0` when unmapped or rejected due to `100.64.0.0/10` CGNAT / RFC 1918 double-NAT;
/// - Returns `-1` on null `out_buf` or insufficient `buf_cap`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_query_mapped_wan_endpoint(
    out_buf: *mut c_char,
    buf_cap: usize,
) -> c_int {
    ffi_catch!(-1, || {
        if out_buf.is_null() || buf_cap < 8 {
            return -1;
        }
        let Some(addr) = query_global_effective_wan_endpoint(0) else {
            unsafe {
                *out_buf = 0;
            }
            return 0;
        };
        let formatted = addr.to_string();
        if formatted.len() + 1 > buf_cap {
            return -1;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(
                formatted.as_ptr() as *const c_char,
                out_buf,
                formatted.len(),
            );
            *out_buf.add(formatted.len()) = 0;
        }
        1
    })
}

/// Sends a single-port RFC 5389 `0x0001` STUN Binding Request bound to optional `physical_if_index`
/// (`<= 0` = default OS routing), returning measured RTT in microseconds (`>= 1`) on `0x0101`
/// Binding Success (and writing `"mapped_ip:port\0"` to `out_mapped_buf` if non-null) or `-1` on timeout.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_probe_direct_stun_endpoint(
    target_endpoint: *const c_char,
    physical_if_index: c_int,
    timeout_ms: u32,
    out_mapped_buf: *mut c_char,
    mapped_buf_cap: usize,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(target) = cstr_to_string(target_endpoint) else {
            return -1;
        };
        let if_idx = (physical_if_index > 0).then_some(physical_if_index as u32);
        let timeout = Duration::from_millis(u64::from(
            VspTraversalPolicy::clamp_stun_probe_timeout_ms(timeout_ms),
        ));
        let Ok(outcome) = probe_stun_binding_sync(&target, if_idx, timeout) else {
            return -1;
        };
        if !out_mapped_buf.is_null() && mapped_buf_cap >= 8 {
            let mapped_str = outcome.mapped_addr.to_string();
            if mapped_str.len() + 1 <= mapped_buf_cap {
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        mapped_str.as_ptr() as *const c_char,
                        out_mapped_buf,
                        mapped_str.len(),
                    );
                    *out_mapped_buf.add(mapped_str.len()) = 0;
                }
            }
        }
        outcome.rtt_us.clamp(1, i32::MAX as u64) as c_int
    })
}

/// Probes `target_endpoint` via single-port RFC 5389 STUN (or attached in-process EasyTier tunnel),
/// returning measured RTT in microseconds (`>= 1`) and writing the 64-char lowercase hex host
/// Ed25519 public key + `'\0'` into `out_ed25519_hex65` (or `"\0"` when absent), or `-1` on failure.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_probe_stun_endpoint_identity(
    target_endpoint: *const c_char,
    physical_if_index: c_int,
    timeout_ms: u32,
    out_ed25519_hex65: *mut c_char,
) -> c_int {
    ffi_catch!(-1, || {
        if !out_ed25519_hex65.is_null() {
            unsafe {
                *out_ed25519_hex65 = 0;
            }
        }
        let Some(target) = cstr_to_string(target_endpoint) else {
            return -1;
        };
        let if_idx = (physical_if_index > 0).then_some(physical_if_index as u32);
        let timeout = Duration::from_millis(u64::from(
            VspTraversalPolicy::clamp_stun_probe_timeout_ms(timeout_ms),
        ));
        let (host_key, rtt_us) = match crate::peer_rendezvous::probe_identity(&target, timeout) {
            Some(Ok((key, rtt))) => (Some(key), rtt),
            Some(Err(_)) => return -1,
            None => {
                // Ordinary physical and established EasyTier direct paths.
                let Ok(outcome) = probe_stun_binding_sync(&target, if_idx, timeout) else {
                    return -1;
                };
                (outcome.host_ed25519, outcome.rtt_us)
            }
        };
        if !out_ed25519_hex65.is_null()
            && let Some(pk) = host_key
        {
            let hex = crate::crypto_pair::hex_encode(&pk);
            if hex.len() == 64 {
                unsafe {
                    std::ptr::copy_nonoverlapping(hex.as_ptr() as *const c_char, out_ed25519_hex65, 64);
                    *out_ed25519_hex65.add(64) = 0;
                }
            }
        }
        rtt_us.clamp(1, i32::MAX as u64) as c_int
    })
}


/// Queue a bounded STUN warm-up. No identity or session is established.
/// # Safety
/// Both strings must remain valid NUL-terminated UTF-8 for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_client_prewarm_mesh(
    endpoint: *const c_char, pinned_key:*const c_char,
) -> c_int {
    ffi_catch!(0, || {
        let Some(target) = cstr_to_string(endpoint) else { return 0; };
        let Some(key) = cstr_to_string(pinned_key) else { return 0; };
        i32::from(crate::peer_rendezvous::prewarm_paired_mesh(&target,&key))
    })
}
