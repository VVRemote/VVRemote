#![deny(warnings)]
//! `vibe-quic-core`: VSP/1 v1.2 Multiplexed QUIC Streaming Core, Dual-Track Video (`VVF1` + Track-B
//! SIMD RS-FEC), Closed-Loop `VibeGCC` + `SCReAMv2` Congestion & Dual-Slot LTR Controller,
//! Clean-Room Single-Port RFC 5389 STUN / RFC 6886-6887 Port-Mapper / Direct-First Zero-Relay Racer,
//! Full-Duplex Spatial Audio & AEC Aligner, `net_policy` SSOT, and C-ABI Surface.

pub mod audio_duplex;
pub mod channels;
pub mod client;
pub mod controller_route;
pub mod p2p_prewarm;
mod socks5_udp;
mod client_handover;
mod dual_path_race;
mod lan_handover;
mod client_pair;
mod client_rpc;
mod client_rx;
mod hop_sampler;
mod debug_burst;
pub mod network_debug;
mod client_rx_vvf1;
pub mod congestion;
pub mod crypto_pair;
pub mod desktop_abr;
mod desktop_media;
pub mod desktop_patch;
pub mod performance_options;
pub mod display_scale;
mod host_actions;
mod privacy_state;
pub mod clipboard_sync;
pub mod ffi_clipboard;
pub mod file_transfer;
mod file_transfer_batch;
mod file_transfer_client;
mod file_transfer_fs;
pub mod ffi_file_transfer;
pub mod ffi_cursor;
pub mod ffi_gamepad;
mod gamepad;
mod gamepad_host;
#[cfg(test)]
mod tests_gamepad;
pub mod dgram_audio;
pub mod dgram_feedback;
pub mod dgram_input;
pub mod dgram_video;
pub mod endpoint;
pub mod ffi;
pub mod ffi_abr;
pub mod ffi_analytics;
pub mod ffi_desktop_ext;
pub mod ffi_patch;
mod experiment_control;
mod experiment_client;
pub mod ffi_phase2_ext;
pub mod ffi_server_io;
pub mod ffi_touch_video;
pub mod ffi_types;
pub mod ffi_vsp_ext;
pub mod gcc;
pub mod gcc_trendline;
pub mod lan_discovery;
pub mod ltr_tracker;
pub mod media_caps;
mod media_timing;
pub mod stream_quality;
mod media_loss;
mod media_recovery;
mod media_caps_json;
pub mod media_sideband;
pub mod messages;
pub mod nat_candidates;
pub mod nat_classify;
pub mod nat_punch;
pub mod nat_rendezvous;
pub mod peer_rendezvous;
pub mod net_policy;
pub mod net_traversal_policy;
pub mod observability;
pub mod packetizer;
pub mod pake_pair;
pub mod phys_dns;
pub mod phys_net;
pub mod portmap_gateway;
pub mod protocol;
pub mod protocol_dgram;
mod reasm_feedback;
mod reasm_frame_bucket;
mod reasm_order_gate;
pub mod reassembler;
pub mod relay_gate;
pub mod rs_fec;
pub mod seq_arith;
pub mod server;
mod desktop_enrollment;
mod server_conn;
mod server_ctrl_streams;
pub mod server_input;
mod server_media;
mod server_mic;
mod server_pair;
mod server_patch;
mod server_queues;
mod server_session;
mod server_uni_video;
mod server_video_tail;
pub mod stun_mux;
pub mod terminal;
pub mod terminal_client;
pub mod transport;
mod transport_os_bundle;
mod media_receive_window;
mod transport_overlay;
mod transport_poller;
pub mod transport_ula;
pub mod tw_arrival_tracker;
mod video_signal;
mod pin_wait;
mod host_pin;
mod host_invitation;
mod video_queue;
pub mod playback;
pub mod frame_diagnostics;
pub mod input_timing;
mod keyboard_stream;
mod input_dispatch;
mod pointer_dispatch;
mod interactive_writes;
mod receiver_pressure;
#[cfg(test)]
mod tests_round18_external_audit;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_dual_track_vvf1;
#[cfg(test)]
mod tests_burst_recovery;
#[cfg(test)]
mod tests_playback;
#[cfg(test)]
mod tests_desktop_patch;
#[cfg(test)]
mod tests_experiment_control;
#[cfg(test)]
mod tests_media_session;
#[cfg(test)]
mod tests_controller_route;
#[cfg(test)]
mod tests_display_scale;
#[cfg(test)]
mod tests_host_actions;
#[cfg(test)]
mod tests_clipboard_sync;
#[cfg(test)]
mod tests_overlay_gcc;
#[cfg(test)]
mod tests_round10_decoupled_audit;
#[cfg(test)]
mod tests_round11_net_policy;
#[cfg(test)]
mod tests_round12_adversarial_r5;
#[cfg(test)]
mod tests_round1_input_ffi;
#[cfg(test)]
mod tests_round1_proto_perf;
#[cfg(test)]
mod tests_round2_audit;
#[cfg(test)]
mod tests_round2_ffi;
#[cfg(test)]
mod tests_round3_audit;
#[cfg(test)]
mod tests_round3_net_ltr;
#[cfg(test)]
mod tests_rx_gro;
#[cfg(test)]
mod tests_tx_tunnel;
#[cfg(test)]
mod tests_round4_audit;
#[cfg(test)]
mod tests_round4_fec_inp;
#[cfg(test)]
mod tests_round5_audit;
#[cfg(test)]
mod tests_round5_fec_net;
#[cfg(test)]
mod tests_round6_risk_hardening;
#[cfg(test)]
mod tests_round9_audit;
#[cfg(test)]
mod tests_sans_io_sim;
#[cfg(test)]
mod tests_v12;
#[cfg(test)]
mod tests_v12_audit;
#[cfg(test)]
mod tests_p2p_breakout;
#[cfg(test)]
mod tests_desktop_ltr;
#[cfg(test)]
mod tests_terminal;
#[cfg(test)]
mod tests_desktop_media;
#[cfg(test)]
mod tests_mic_grant;

#[macro_export]
macro_rules! ffi_catch {
    ($fallback:expr, $body:expr) => {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe($body)).unwrap_or($fallback)
    };
}

pub use channels::{
    VSP_IME_ACTION_CLEAR_COMPOSITION, VSP_IME_ACTION_COMMIT_UTF8,
    VSP_IME_ACTION_DELETE_SURROUNDING, VSP_IME_ACTION_PREEDIT_COMPOSITION,
    VSP_TOUCH_PHASE_BUTTON_ONLY, VSP_TOUCH_PHASE_CANCEL, VSP_TOUCH_PHASE_CANCEL_ALL,
    VSP_TOUCH_PHASE_DOWN, VSP_TOUCH_PHASE_HOVER, VSP_TOUCH_PHASE_HOVER_LEAVE, VSP_TOUCH_PHASE_MOVE,
    VSP_TOUCH_PHASE_UP, VSP_TOUCH_TOOL_FINGER, VSP_TOUCH_TOOL_PEN_ERASER,
    VSP_TOUCH_TOOL_PEN_STYLUS,
};
pub use ffi::*;
pub use ffi_file_transfer::*;
pub(crate) use ffi_types::{cstr_to_string, cstr_to_string_strict_utf8, string_to_c_ptr};
pub use messages::{
    CONNECT_ERR_SECURITY_PIN_REJECTED, CONNECT_ERR_SELF_LOOPBACK, CTRL_TAG_NOTICE,
    NOTICE_SET_PRIVACY_CURTAIN, QUIC_CLOSE_SELF_LOOPBACK, VibeError,
};
pub use net_policy::{
    ProbePlan, VspEpochRingPolicy, VspMigrationPolicy, VspMtuPolicy, VspScreamPacingPolicy,
    VspSyntheticFirewallPolicy, VspTraversalPolicy,
};
pub use server_input::VibeCServerInputEvent;

use std::ffi::{c_char, c_int};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use dashmap::DashMap;

use crate::audio_duplex::{
    MIC_FLAG_CLIENT_HW_AEC_ACTIVE, MIC_FLAG_CODEC_G711_VM, MIC_FLAG_OPUS_INBAND_FEC,
    MIC_FLAG_VAD_SPEECH, is_vm_mulaw_uplink_packet,
};
use crate::channels::default_supported_channels;
use crate::crypto_pair::{VibeIdentity, hex_encode, parse_authorized_ed25519_pubkey};
use crate::endpoint::{HostBootstrapSnapshot, VibeQuicClient, VibeQuicServer};
use crate::gcc::VibeGccController;
use crate::media_caps::MediaCapabilityCatalog;
use crate::protocol::{AppSummary, HostCapabilities};

pub(crate) static VIBE_RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("vibe-quic-rt")
        .enable_all()
        .build()
        .expect("failed to build vibe-quic-core runtime")
});

pub(crate) static NEXT_HANDLE_ID: AtomicU64 = AtomicU64::new(1);
pub(crate) static IDENTITIES: LazyLock<DashMap<u64, VibeIdentity>> = LazyLock::new(DashMap::new);
pub(crate) static SERVERS: LazyLock<DashMap<u64, Arc<VibeQuicServer>>> =
    LazyLock::new(DashMap::new);
pub(crate) static CLIENTS: LazyLock<DashMap<u64, Arc<VibeQuicClient>>> =
    LazyLock::new(DashMap::new);
pub(crate) static GCC_ENGINES: LazyLock<DashMap<u64, Arc<Mutex<VibeGccController>>>> =
    LazyLock::new(DashMap::new);

#[inline]
pub(crate) fn get_server(handle: u64) -> Option<Arc<VibeQuicServer>> {
    SERVERS.get(&handle).map(|r| Arc::clone(r.value()))
}

#[inline]
pub fn get_client(handle: u64) -> Option<Arc<VibeQuicClient>> {
    CLIENTS.get(&handle).map(|r| Arc::clone(r.value()))
}

pub fn vibe_runtime() -> &'static tokio::runtime::Runtime {
    &VIBE_RUNTIME
}

/// Re-entrancy-safe synchronous FFI bridge onto `VIBE_RUNTIME`: heap-pins `fut` (avoiding large
/// async-state-machine stack frames on 1 MiB Android JNI pthreads), executes directly via
/// `VIBE_RUNTIME.block_on` on normal C++/JNI threads, and uses `std::thread::scope` only when
/// called re-entrantly from an active Tokio worker thread.
pub fn ffi_block_on<F, T>(fut: F) -> T
where
    F: std::future::Future<Output = T> + Send,
    T: Send,
{
    let pinned = Box::pin(fut);
    match tokio::runtime::Handle::try_current() {
        Ok(h) if h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(|| VIBE_RUNTIME.block_on(pinned))
        }
        Ok(_) => std::thread::scope(|s| s.spawn(|| VIBE_RUNTIME.block_on(pinned)).join().unwrap()),
        Err(_) => VIBE_RUNTIME.block_on(pinned),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_start(
    bind_addr_str: *const c_char,
    identity_handle: u64,
    host_name_str: *const c_char,
    out_bound_port: *mut u16,
) -> u64 {
    unsafe { start_server(bind_addr_str, identity_handle, host_name_str, out_bound_port, true, false) }
}

/// Desktop FFmpeg and VideoToolbox encoders can force a keyframe, but do not
/// report a slot assignment or accept a directed LTR reference. Publish this
/// from the very first bootstrap, before authorizing any controller.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_start_desktop(
    bind_addr_str: *const c_char,
    identity_handle: u64,
    host_name_str: *const c_char,
    out_bound_port: *mut u16,
) -> u64 {
    unsafe { start_server(bind_addr_str, identity_handle, host_name_str, out_bound_port, false, false) }
}

/// Reserve the desktop port without admitting peers. Only the production
/// desktop daemon uses this entry point and the durable pairing pump.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_start_desktop_managed(
    bind_addr_str: *const c_char,
    identity_handle: u64,
    host_name_str: *const c_char,
    out_bound_port: *mut u16,
) -> u64 {
    unsafe { start_server(bind_addr_str, identity_handle, host_name_str, out_bound_port, false, true) }
}

unsafe fn start_server(
    bind_addr_str: *const c_char,
    identity_handle: u64,
    host_name_str: *const c_char,
    out_bound_port: *mut u16,
    encoder_manages_ltr: bool,
    managed: bool,
) -> u64 {
    ffi_catch!(0, || {
        let bind_sa: SocketAddr = cstr_to_string(bind_addr_str)
            .and_then(|s| s.parse().ok())
            .unwrap_or_else(|| "127.0.0.1:0".parse().unwrap());
        let Some(identity) = IDENTITIES.get(&identity_handle).map(|v| v.clone()) else {
            return 0;
        };
        let host_name =
            cstr_to_string(host_name_str).unwrap_or_else(|| "VVRemote-Host".to_string());
        let (catalog, video_codecs_mask, hdr10_capable) = if encoder_manages_ltr {
            (MediaCapabilityCatalog::default_desktop_host_catalog(), 0x0f, true)
        } else {
            // No device-specific features until the native probe has finished.
            (desktop_media::catalog(0, 1, 0, false), 1, false)
        };
        let bootstrap = HostBootstrapSnapshot {
            server_uuid: hex_encode(&identity.ed25519_pubkey[..16]),
            host_name,
            running_app_id: 0,
            running_app_title: String::new(),
            active_width: 1920,
            active_height: 1080,
            active_fps_x100: 12_000,
            applist_etag: "etag-v1-desktop".to_string(),
            capabilities: HostCapabilities {
                video_codecs_mask,
                hdr10_capable,
                virtual_display_capable: cfg!(windows),
                ltr_frame_repair_capable: encoder_manages_ltr,
                dynamic_session_reconfigure: true,
                max_quic_datagram_payload: VspMtuPolicy::QUIC_MAX_DPLPMTUD_UPPER_BOUND as u32,
                supported_extension_channels: default_supported_channels(),
                media_catalog: Some(catalog),
                toggleable_e2e_observability: true,
            },
            apps: vec![AppSummary {
                app_id: 1,
                app_uuid: "desktop-0001".to_string(),
                title: "Desktop".to_string(),
                hdr_supported: hdr10_capable,
            }],
        };
        let Ok(srv) =
            ffi_block_on(async { VibeQuicServer::bind_for_host(bind_sa, identity, bootstrap, None, managed) })
        else {
            return 0;
        };
        if !encoder_manages_ltr {
            srv.state.performance_options.store(desktop_media::DESKTOP, Ordering::Release);
        }
        if !out_bound_port.is_null() {
            unsafe {
                *out_bound_port = srv.local_addr().port();
            }
        }
        let h = NEXT_HANDLE_ID.fetch_add(1, Ordering::Relaxed);
        SERVERS.insert(h, Arc::new(srv));
        h
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_authorize_ed25519(
    server_handle: u64,
    ed25519_line_or_hex: *const c_char,
    permissions_mask: u32,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        let Some(raw) = cstr_to_string(ed25519_line_or_hex) else {
            return -1;
        };
        let Ok(pubkey) = parse_authorized_ed25519_pubkey(&raw) else {
            return -1;
        };
        srv.authorize_ed25519_pubkey(pubkey, permissions_mask);
        0
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_clear_authorized_ed25519(server_handle: u64) -> c_int {
    ffi_catch!(-1, || {
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        srv.clear_authorized_ed25519_pubkeys();
        0
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_set_pin(server_handle: u64, pin_str: *const c_char) -> c_int {
    ffi_catch!(-1, || {
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        srv.set_pairing_pin(cstr_to_string(pin_str));
        0
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_publish_presence(server_handle: u64, event_kind: u32) -> c_int {
    ffi_catch!(-1, || {
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        srv.publish_presence_event(event_kind);
        0
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_is_wire_observability_enabled(server_handle: u64) -> c_int {
    ffi_catch!(0, || {
        get_server(server_handle).map_or(0, |srv| srv.wire_observability_stride() as c_int)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_set_observability(
    server_handle: u64,
    enable_wire_timestamps: u8,
    sample_interval_frames: u32,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        srv.set_observability_config(enable_wire_timestamps != 0, sample_interval_frames);
        0
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_stop(server_handle: u64) {
    ffi_catch!((), || {
        if let Some((_, srv)) = SERVERS.remove(&server_handle) {
            srv.shutdown();
        }
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_client_pair(
    server_addr_str: *const c_char,
    client_identity_handle: u64,
    device_uuid_str: *const c_char,
    pin_str: *const c_char,
    out_server_ed25519_hex: *mut *mut c_char,
) -> c_int {
    unsafe { vibe_client_pair_on_network(server_addr_str, client_identity_handle, device_uuid_str,
                                         pin_str, out_server_ed25519_hex, None) }
}

/// The network selection is scoped to this call. No session is rebound.
/// # Safety
/// Same pointer and output ownership rules as `vibe_client_pair`.
pub unsafe fn vibe_client_pair_on_network(
    server_addr_str: *const c_char,
    client_identity_handle: u64,
    device_uuid_str: *const c_char,
    pin_str: *const c_char,
    out_server_ed25519_hex: *mut *mut c_char,
    network: Option<u64>,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(sa) = cstr_to_string(server_addr_str)
            .and_then(|s| crate::phys_net::resolve_first_endpoint_addr(&s).ok())
        else {
            return -1;
        };
        let Some(pin) = cstr_to_string(pin_str) else {
            return -1;
        };
        // Register first. If the UI closed between these operations the
        // identity lookup fails or its cancellation has already been sent.
        let wait = if pin.starts_with("wait:") {
            let Some(request) = crate::pin_wait::Request::start(client_identity_handle) else {
                return -1;
            };
            Some(request)
        } else {
            None
        };
        let Some(cid) = IDENTITIES.get(&client_identity_handle).map(|v| v.clone()) else {
            return -1;
        };
        let dev_uuid = cstr_to_string(device_uuid_str).unwrap_or_else(|| "vvremote-client".into());
        let result = ffi_block_on(async {
            let handshake = VibeQuicClient::pair_on_network(sa, &cid, &dev_uuid, "VV Remote", &pin, None, network);
            match wait {
                Some(mut request) => tokio::select! {
                    biased;
                    _ = request.cancelled() => Err("PIN cancelled".to_owned()),
                    result = handshake => result,
                },
                None => handshake.await,
            }
        });
        match result {
            Ok(ed_pub) => {
                if !out_server_ed25519_hex.is_null() {
                    unsafe {
                        *out_server_ed25519_hex = string_to_c_ptr(&hex_encode(&ed_pub));
                    }
                }
                0
            }
            Err(error) => crate::ffi_vsp_ext::enrollment_failure(&error),
        }
    })
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn vibe_client_connect_and_launch(
    server_addr_str: *const c_char,
    client_identity_handle: u64,
    pinned_server_ed25519_hex: *const c_char,
    app_id: u32,
    width: u32,
    height: u32,
    fps_x100: u32,
    target_max_bitrate_kbps: u32,
    out_initial_bitrate_kbps: *mut u32,
) -> u64 {
    ffi_catch!(0, || unsafe {
        vibe_client_connect_and_launch_with_catalog(
            server_addr_str,
            client_identity_handle,
            pinned_server_ed25519_hex,
            app_id,
            width,
            height,
            fps_x100,
            target_max_bitrate_kbps,
            std::ptr::null(),
            out_initial_bitrate_kbps,
        )
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_set_observability(
    client_handle: u64,
    enable_wire_timestamps: u8,
    sample_interval_frames: u32,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(c) = get_client(client_handle) else {
            return -1;
        };
        match ffi_block_on(c.set_observability_config(
            enable_wire_timestamps != 0,
            sample_interval_frames,
            enable_wire_timestamps != 0,
        )) {
            Ok(resp) if resp.wire_timestamps_active == (enable_wire_timestamps != 0) => 0,
            _ => -1,
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_client_send_uplink_mic(
    client_handle: u64,
    mic_seq: u16,
    client_hw_aec_active: u8,
    render_ref_audio_seq: u32,
    acoustic_echo_delay_us: u32,
    opus_ptr: *const u8,
    opus_len: usize,
) -> c_int {
    ffi_catch!(-1, || {
        if opus_len > isize::MAX as usize {
            return VIBE_ERR_EINVAL;
        }
        if opus_ptr.is_null() && opus_len > 0 {
            return -1;
        }
        let opus = if opus_len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(opus_ptr, opus_len) }
        };
        let mut flags = MIC_FLAG_VAD_SPEECH;
        if is_vm_mulaw_uplink_packet(opus) {
            flags |= MIC_FLAG_CODEC_G711_VM;
        } else {
            flags |= MIC_FLAG_OPUS_INBAND_FEC;
        }
        if client_hw_aec_active != 0 {
            flags |= MIC_FLAG_CLIENT_HW_AEC_ACTIVE;
        }
        unsafe {
            vibe_client_send_uplink_mic_with_flags(
                client_handle,
                mic_seq,
                flags,
                render_ref_audio_seq,
                acoustic_echo_delay_us,
                opus_ptr,
                opus_len,
            )
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_close(client_handle: u64) {
    ffi_catch!((), || {
        if let Some((_, c)) = CLIENTS.remove(&client_handle) {
            c.stop_clipboard_feed();
            let _ = ffi_block_on(c.send_graceful_teardown());
            // A second local close would overwrite Quinn's peer close reason.
            // Only force-close when the peer did not complete the exchange.
            if c.connection.close_reason().is_none() {
                c.close();
            }
        }
    });
}
