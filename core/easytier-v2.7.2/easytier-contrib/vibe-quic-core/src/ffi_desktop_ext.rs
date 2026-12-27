//! Desktop & Native Stage C-ABI Extensions (`ffi_desktop_ext.rs`):
//! - Zero-Conf LAN Beacon lifecycle (`vibe_lan_beacon_start`, `vibe_lan_beacon_update`, `vibe_lan_beacon_stop`),
//! - Server authorized-client enumeration, revocation, active-session kick, and live app catalog sync,
//! - Bidirectional UTF-8 Clipboard (`vsp.clipboard.v1`) & Chunked File Transfer (`vsp.file.v1`) FFI,
//! - Client downlink Opus audio frame pop & full 16-slot Gamepad state transmission.

use std::ffi::{c_char, c_int};
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use dashmap::DashMap;
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};

use crate::crypto_pair::{hex_encode, parse_authorized_ed25519_pubkey};
use crate::dgram_input::InputSnapshotPacket;
use crate::lan_discovery::{LanBeaconResponder, LanHostAnnouncement, VSP_ANNOUNCE_MAGIC};
use crate::protocol::AppSummary;
use crate::{
    NEXT_HANDLE_ID, cstr_to_string, cstr_to_string_strict_utf8, ffi_block_on, ffi_catch,
    get_client, get_server, string_to_c_ptr,
};

static LAN_BEACONS: Lazy<DashMap<u64, Mutex<LanBeaconResponder>>> = Lazy::new(DashMap::new);

#[derive(Serialize)]
struct AuthorizedClientJsonEntry {
    ed25519_pubkey_hex: String,
    permissions_mask: u32,
    pairing_id: u64,
    last_access_unix_sec: u64,
}

#[derive(Deserialize)]
struct BootstrapAppJsonInput {
    #[serde(default)]
    app_id: u32,
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    force_hdr10: bool,
}

/// Short-lived read-only status RPC. Never replace the active media client to browse apps.
pub fn query_paired_apps_json(endpoint: &str, identity: u64, pinned_key: &str) -> Option<String> {
    let viewer = crate::IDENTITIES.get(&identity)?.clone();
    let key = crate::crypto_pair::hex_decode_32(pinned_key).ok()?;
    let addresses = crate::phys_dns::resolve_host_bypassing_fake_ip(endpoint, None).ok()?;
    ffi_block_on(async {
        for address in addresses.into_iter().take(2) {
            let query = crate::client::VibeQuicClient::query_status(
                address, &viewer, key, crate::controller_route::ControllerRoute::System,
            );
            if let Ok(Ok(reply)) = tokio::time::timeout(std::time::Duration::from_millis(1800), query).await {
                let apps: Vec<_> = reply.apps.into_iter().map(|app| serde_json::json!({
                    "id": app.app_id, "uuid": app.app_uuid, "title": app.title, "hdr": app.hdr_supported
                })).collect();
                return Some(serde_json::json!({"apps":apps, "running":reply.running_app_id}).to_string());
            }
        }
        None
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_lan_beacon_start(
    host_name: *const c_char,
    ed25519_hex: *const c_char,
    quic_port: u16,
    os_family: *const c_char,
    gpu_encoder: *const c_char,
    max_res: *const c_char,
    max_fps: u32,
    hdr10: u8,
) -> u64 {
    ffi_catch!(0, || {
        let fp = cstr_to_string(ed25519_hex).unwrap_or_default();
        if fp.len() != 64 {
            return 0;
        }
        let ann = LanHostAnnouncement {
            magic: VSP_ANNOUNCE_MAGIC.to_string(),
            host_name: cstr_to_string(host_name).unwrap_or_else(|| "VVRemote-Host".into()),
            ed25519_pubkey_hex: fp,
            quic_port,
            os_family: cstr_to_string(os_family).unwrap_or_else(|| std::env::consts::OS.into()),
            gpu_encoder: cstr_to_string(gpu_encoder).unwrap_or_else(|| "FFmpeg Hardware".into()),
            max_resolution: cstr_to_string(max_res).unwrap_or_else(|| "3840x2160".into()),
            max_fps: max_fps.max(30),
            hdr10_capable: hdr10 != 0,
            virtual_display_capable: cfg!(windows),
            virtual_display_driver_ready: cfg!(windows),
        };
        let Ok(responder) = LanBeaconResponder::start(ann) else {
            return 0;
        };
        let handle = NEXT_HANDLE_ID.fetch_add(1, Ordering::Relaxed);
        LAN_BEACONS.insert(handle, Mutex::new(responder));
        handle
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_lan_beacon_update(
    beacon_handle: u64,
    host_name: *const c_char,
    quic_port: u16,
    gpu_encoder: *const c_char,
    max_res: *const c_char,
    max_fps: u32,
    hdr10: u8,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(entry) = LAN_BEACONS.get(&beacon_handle) else {
            return -1;
        };
        let guard = entry.value().lock().unwrap();
        let mut snap = guard.snapshot();
        if let Some(name) = cstr_to_string(host_name)
            && !name.trim().is_empty()
        {
            snap.host_name = name;
        }
        if quic_port >= 1024 {
            snap.quic_port = quic_port;
        }
        if let Some(enc) = cstr_to_string(gpu_encoder)
            && !enc.trim().is_empty()
        {
            snap.gpu_encoder = enc;
        }
        if let Some(res) = cstr_to_string(max_res)
            && !res.trim().is_empty()
        {
            snap.max_resolution = res;
        }
        if max_fps > 0 {
            snap.max_fps = max_fps;
        }
        snap.hdr10_capable = hdr10 != 0;
        guard.update(snap);
        0
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_lan_beacon_stop(beacon_handle: u64) {
    ffi_catch!((), || {
        if let Some((_, mtx)) = LAN_BEACONS.remove(&beacon_handle)
            && let Ok(mut r) = mtx.lock()
        {
            r.stop();
        }
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_discover_lan_hosts_json(timeout_ms: u32) -> *mut c_char {
    ffi_catch!(std::ptr::null_mut(), || {
        let wait = std::time::Duration::from_millis(u64::from(timeout_ms.clamp(80, 3000)));
        let found = crate::lan_discovery::discover_lan_hosts(wait);
        let Ok(json) = serde_json::to_string(&found) else {
            return std::ptr::null_mut();
        };
        string_to_c_ptr(&json)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_revoke_ed25519(
    server_handle: u64,
    ed25519_line_or_hex: *const c_char,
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
        srv.revoke_ed25519_pubkey(&pubkey);
        0
    })
}

/// Register display support from a local host backend before any media session.
/// A simulated display provider can exercise the same control path on non-Windows CI.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_set_virtual_display_capable(server_handle: u64, capable: u8) -> c_int {
    ffi_catch!(-1, || {
        let Some(srv) = get_server(server_handle) else { return -1 };
        let active = srv.state.active_connection.read().unwrap();
        if active.is_some() || capable > 1 { return -1; }
        srv.state.bootstrap.write().unwrap().capabilities.virtual_display_capable = capable != 0;
        0
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_set_desktop_mode(server_handle: u64, w: u32, h: u32, fps_x100: u32) -> c_int {
    ffi_catch!(-1, || {
        let Some(srv) = get_server(server_handle) else { return -1 };
        *srv.state.desktop_mode.write().unwrap() = [w, h, fps_x100];
        0
    })
}

fn apply_host_media_capabilities(
    srv: &crate::server::VibeQuicServer,
    supported_codecs_mask: u32,
    hw_codecs_mask: u32,
    hdr10_capable: u8,
    dynamic_hdr_capable: u8,
    max_bit_depth: u8,
) -> c_int {
    use crate::media_caps::{CODEC_AV1, CODEC_H264, CODEC_HEVC, MediaCapabilityCatalog};
    const KNOWN_CODECS_MASK: u32 =
        (1 << (CODEC_H264 - 1)) | (1 << (CODEC_HEVC - 1)) | (1 << (CODEC_AV1 - 1));
    if hdr10_capable > 1 || dynamic_hdr_capable > 1 || (max_bit_depth != 8 && max_bit_depth != 10) {
        return -1;
    }
    let eff_codecs = supported_codecs_mask & KNOWN_CODECS_MASK;
    if eff_codecs == 0 {
        return -1;
    }
    let active = srv.state.active_connection.read().unwrap();
    if active.is_some() {
        return -1;
    }
    let eff_hw = hw_codecs_mask & eff_codecs;
    let has_hdr_codec = (eff_codecs & ((1 << (CODEC_HEVC - 1)) | (1 << (CODEC_AV1 - 1)))) != 0;
    let eff_hdr10 = hdr10_capable != 0 && max_bit_depth >= 10 && has_hdr_codec;
    let eff_dynamic_hdr = eff_hdr10 && dynamic_hdr_capable != 0;
    let eff_depth = if eff_hdr10 { 10 } else { 8 };

    let mut bootstrap = srv.state.bootstrap.write().unwrap();
    let ltr_capable = bootstrap.capabilities.ltr_frame_repair_capable;
    let catalog = MediaCapabilityCatalog::from_host_capabilities(
        eff_codecs,
        eff_hw,
        eff_hdr10,
        eff_dynamic_hdr,
        eff_depth,
        ltr_capable,
        bootstrap.capabilities.media_catalog.as_ref(),
    );
    bootstrap.capabilities.video_codecs_mask = eff_codecs;
    bootstrap.capabilities.hdr10_capable = eff_hdr10;
    bootstrap.capabilities.media_catalog = Some(catalog);
    for app in &mut bootstrap.apps {
        app.hdr_supported &= eff_hdr10;
    }
    0
}

/// Atomically updates the host's advertised media capabilities before any client connects.
/// Rejects mutations while an active client connection exists or on invalid parameters.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_set_host_media_capabilities(
    server_handle: u64,
    supported_codecs_mask: u32,
    hw_codecs_mask: u32,
    hdr10_capable: u8,
    dynamic_hdr_capable: u8,
    max_bit_depth: u8,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        apply_host_media_capabilities(
            &srv,
            supported_codecs_mask,
            hw_codecs_mask,
            hdr10_capable,
            dynamic_hdr_capable,
            max_bit_depth,
        )
    })
}

/// The standalone host's AVC encoder accepts only 8-bit 4:2:0 SDR. Do not
/// advertise the generic desktop catalog (including AV1 and HDR) on this path.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_set_avc_sdr_only(server_handle: u64) -> c_int {
    ffi_catch!(-1, || {
        use crate::media_caps::CODEC_H264;
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        let perf = srv.state.performance_options.load(Ordering::Acquire);
        let hw_avc = if perf != 0 && ((perf >> 16) & (1 << (CODEC_H264 - 1))) != 0 {
            1 << (CODEC_H264 - 1)
        } else {
            0
        };
        apply_host_media_capabilities(&srv, 1 << (CODEC_H264 - 1), hw_avc, 0, 0, 8)
    })
}

/// Zero until an authorized StartSession succeeds. A fresh ID also distinguishes
/// two launches from the same device between adjacent desktop capture ticks.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_active_media_session_id(server_handle: u64) -> u64 {
    ffi_catch!(0, || {
        get_server(server_handle)
            .and_then(|srv| srv.state.streaming_client())
            .map_or(0, |client| client.media_session_id.load(Ordering::Acquire))
    })
}

/// One synchronous host pump per server. A signal survives the gap between
/// checking for a launch and waiting. The caller must recheck authorization.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_wait_host_pump(server_handle: u64, timeout_ms: u32) -> c_int {
    ffi_catch!(-1, || {
        let Some(srv) = get_server(server_handle) else { return -1 };
        let timeout = std::time::Duration::from_millis(timeout_ms.min(250).into());
        c_int::from(srv.state.host_pump.wait(timeout))
    })
}

/// Interrupt the idle wait before joining the pump and releasing the runtime.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_wake_host_pump(server_handle: u64) {
    ffi_catch!((), || {
        if let Some(srv) = get_server(server_handle) {
            srv.state.host_pump.notify();
        }
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_network_timing(handle: u64) -> i64 {
    ffi_catch!(-1, || crate::get_client(handle).map_or(-1, |c| c.network_timing_us()))
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_host_display_mode(handle: u64) -> u64 {
    ffi_catch!(0, || {
        let Some(c) = crate::get_client(handle) else { return 0 };
        let [w,h,f] = c.host_display_mode;
        let pscreen = u64::from(c.host_privacy_screen_active.load(Ordering::Acquire)) << 48;
        let limited = u64::from(!c.host_virtual_display_capable.load(Ordering::Acquire)) << 49;
        limited | pscreen | (u64::from(w.min(65535)) << 32) | (u64::from(h.min(65535)) << 16) | u64::from(f.min(65535))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_display_scale(handle: u64, percent: i32, output: u32) -> u64 {
    ffi_catch!(0, || {
        let Some(c) = crate::get_client(handle) else { return 0 };
        crate::ffi_block_on(c.display_scale(percent, output)).map_or(0, |r| r.pack())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_display_mode(server_handle: u64, session_id: u64) -> c_int {
    ffi_catch!(0, || {
        get_server(server_handle)
            .and_then(|srv| srv.state.streaming_client())
            .filter(|c| session_id != 0 && c.media_session_id.load(Ordering::Acquire) == session_id)
            .map_or(0, |c| c.display_mode.load(Ordering::Acquire) as c_int)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_notify_host_updating(server_handle: u64) -> c_int {
    ffi_catch!(-1, || {
        get_server(server_handle).map_or(-1, |srv| i32::from(srv.notify_host_updating()))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_kick_active_client(server_handle: u64) -> c_int {
    ffi_catch!(-1, || {
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        i32::from(srv.kick_active_client())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_export_authorized_clients_json(
    server_handle: u64,
    out_json: *mut *mut c_char,
) -> c_int {
    ffi_catch!(-1, || {
        if out_json.is_null() {
            return -1;
        }
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        let mut list = Vec::new();
        for item in srv.state.authorized_ed25519.iter() {
            let activity = srv.state.device_activity.get(item.key()).map(|v| *v).unwrap_or_default();
            list.push(AuthorizedClientJsonEntry {
                ed25519_pubkey_hex: hex_encode(item.key()),
                permissions_mask: item.value().permissions_mask,
                pairing_id: activity.pairing_id,
                last_access_unix_sec: activity.last_access_unix_sec,
            });
        }
        let Ok(serialized) = serde_json::to_string(&list) else {
            return -1;
        };
        unsafe {
            *out_json = string_to_c_ptr(&serialized);
        }
        list.len() as c_int
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_set_bootstrap_apps_json(
    server_handle: u64,
    host_name: *const c_char,
    apps_json: *const c_char,
    running_app_id: u32,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        let name = cstr_to_string(host_name).unwrap_or_default();
        let Some(raw_apps) = cstr_to_string(apps_json) else { return -1; };
        let Ok(parsed) = serde_json::from_str::<Vec<BootstrapAppJsonInput>>(&raw_apps) else { return -1; };
        let summaries: Vec<AppSummary> = parsed
            .into_iter()
            .enumerate()
            .map(|(idx, item)| AppSummary {
                app_id: if item.app_id > 0 {
                    item.app_id
                } else {
                    (idx as u32) + 1
                },
                app_uuid: if item.id.is_empty() {
                    format!("app-{}", idx + 1)
                } else {
                    item.id
                },
                title: if item.name.is_empty() {
                    format!("App #{}", idx + 1)
                } else {
                    item.name
                },
                hdr_supported: item.force_hdr10,
            })
            .collect();
        srv.sync_bootstrap_apps_and_meta(&name, summaries, running_app_id);
        0
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_pop_clipboard_utf8(
    server_handle: u64,
    out_utf8: *mut *mut c_char,
) -> c_int {
    ffi_catch!(-1, || {
        if out_utf8.is_null() {
            return -1;
        }
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        let Some(msg) = srv.pop_latest_clipboard() else {
            return 0;
        };
        let Ok(text) = String::from_utf8(msg.data) else {
            return 0;
        };
        unsafe {
            *out_utf8 = string_to_c_ptr(&text);
        }
        1
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_push_clipboard_utf8(
    server_handle: u64,
    utf8_text: *const c_char,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        let Some(text) = cstr_to_string_strict_utf8(utf8_text) else {
            return -1;
        };
        match ffi_block_on(srv.push_clipboard_utf8(&text)) {
            Ok(()) => 0,
            Err(_) => -1,
        }
    })
}

/// Pops one `FileTransferMessage` from `VibeQuicServer::recent_files`:
/// - Returns `-2` when the queue is currently empty;
/// - Returns `-1` on invalid arguments / buffer capacity too small;
/// - Returns `>= 0` (`chunk_bytes.len()`) when a chunk was popped and copied into `out_buf`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_pop_file_chunk(
    server_handle: u64,
    out_transfer_id: *mut u64,
    out_action: *mut u32,
    out_file_name: *mut *mut c_char,
    out_total_bytes: *mut u64,
    out_chunk_offset: *mut u64,
    out_buf: *mut u8,
    buf_cap: usize,
) -> isize {
    ffi_catch!(-1, || {
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        let mut q = srv.state.recent_files.lock().unwrap();
        let Some(front) = q.front() else {
            return -2;
        };
        if front.chunk_bytes.len() > buf_cap || (out_buf.is_null() && !front.chunk_bytes.is_empty())
        {
            return -1;
        }
        let msg = q.pop_front().unwrap();
        drop(q);

        unsafe {
            if !out_transfer_id.is_null() {
                *out_transfer_id = msg.transfer_id;
            }
            if !out_action.is_null() {
                *out_action = msg.action;
            }
            if !out_file_name.is_null() {
                *out_file_name = string_to_c_ptr(&msg.file_name);
            }
            if !out_total_bytes.is_null() {
                *out_total_bytes = msg.total_bytes;
            }
            if !out_chunk_offset.is_null() {
                *out_chunk_offset = msg.chunk_offset;
            }
            if !msg.chunk_bytes.is_empty() && !out_buf.is_null() {
                std::ptr::copy_nonoverlapping(
                    msg.chunk_bytes.as_ptr(),
                    out_buf,
                    msg.chunk_bytes.len(),
                );
            }
        }
        msg.chunk_bytes.len() as isize
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_client_pop_audio_frame(
    client_handle: u64,
    out_channels_mask: *mut u16,
    out_tw_seq: *mut u32,
    out_buf: *mut u8,
    buf_cap: usize,
) -> isize {
    ffi_catch!(-1, || {
        if out_buf.is_null() || buf_cap == 0 {
            return -1;
        }
        let Some(client) = get_client(client_handle) else {
            return -1;
        };
        let mut q = client.received_audio_frames.lock().unwrap();
        let Some((hdr, opus)) = q.pop_front() else {
            return 0;
        };
        drop(q);
        if opus.len() > buf_cap {
            return -1;
        }
        unsafe {
            if !out_channels_mask.is_null() {
                *out_channels_mask = hdr.channels_mask;
            }
            if !out_tw_seq.is_null() {
                *out_tw_seq = hdr.tw_seq;
            }
            std::ptr::copy_nonoverlapping(opus.as_ptr(), out_buf, opus.len());
        }
        opus.len() as isize
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_client_pop_clipboard_utf8(
    client_handle: u64,
    out_utf8: *mut *mut c_char,
) -> c_int {
    ffi_catch!(-1, || {
        if out_utf8.is_null() {
            return -1;
        }
        let Some(client) = get_client(client_handle) else {
            return -1;
        };
        let msg_opt = client.received_clipboards.lock().unwrap().pop_front();
        let Some(msg) = msg_opt else {
            return 0;
        };
        let Ok(text) = String::from_utf8(msg.data) else {
            return 0;
        };
        unsafe {
            *out_utf8 = string_to_c_ptr(&text);
        }
        1
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_client_send_clipboard_utf8(
    client_handle: u64,
    utf8_text: *const c_char,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(client) = get_client(client_handle) else {
            return -1;
        };
        let Some(text) = cstr_to_string_strict_utf8(utf8_text) else {
            return -1;
        };
        match ffi_block_on(client.write_clipboard_text(&text)) {
            Ok(()) => 0,
            Err(_) => -1,
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_send_gamepad_state(
    client_handle: u64,
    controller_id: u8,
    seq: u32,
    button_flags: u32,
    lt: u8,
    rt: u8,
    lx: i16,
    ly: i16,
    rx: i16,
    ry: i16,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(client) = get_client(client_handle) else {
            return -1;
        };
        let pkt = InputSnapshotPacket {
            track_id: 0,
            controller_id: controller_id.min(15),
            edge_count: 0,
            input_seq: seq,
            client_ts_us: client.now_mono_us(),
            button_flags,
            lt,
            rt,
            lx,
            ly,
            rx,
            ry,
            accum_mouse_x: 0,
            accum_mouse_y: 0,
            edges: Default::default(),
            pointer_mode_and_mods: 0,
        };
        match client.send_pointer_snapshot(&pkt) {
            Ok(()) => 0,
            Err(_) => -1,
        }
    })
}
