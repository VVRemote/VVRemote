//! Extended C FFI Surface for VSP/1 v1.2 Modernized Capabilities with 100% `ffi_catch!`
//! unwind protection, non-blocking `vibe_client_notify_path_handover`, strict `CStr::to_str()`
//! IME UTF-8 validation, unconditional `POINTER_HAS_WHEEL_RX_RY` on cumulative wheel snapshots
//! (`INP-R3-02`), and `CONTROLLER_ID_KEYBOARD_MOUSE (0xFF)` isolated input delivery.

use std::ffi::{c_char, c_int};

use crate::channels::{ImeTextMessage, VSP_IME_ACTION_COMMIT_UTF8};
use crate::crypto_pair::hex_encode;
use crate::endpoint::VibeQuicClient;
use crate::protocol::{
    CONTROLLER_ID_KEYBOARD_MOUSE, InputEdgeEvent, InputSnapshotPacket, KeyStateSyncMessage,
    POINTER_HAS_WHEEL_RX_RY, ReconfigureSessionRequest,
};
use crate::{
    IDENTITIES, ffi_block_on, VibeCE2eDiagnostic, cstr_to_string,
    ffi_catch, get_client, get_server, string_to_c_ptr,
};

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_arm_enrollment_uri(
    server_handle: u64,
    host_override_str: *const c_char,
    out_uri_str: *mut *mut c_char,
) -> c_int {
    ffi_catch!(-1, || {
        if out_uri_str.is_null() {
            return -1;
        }
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        let host_opt = cstr_to_string(host_override_str);
        match srv.arm_one_time_enrollment_uri(host_opt.as_deref()) {
            Ok((_parsed, uri)) => {
                unsafe {
                    *out_uri_str = string_to_c_ptr(&uri);
                }
                0
            }
            Err(_) => -1,
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_update_route_cost(server_handle: u64, route_cost: u8) -> c_int {
    ffi_catch!(-1, || {
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        srv.update_peer_route_cost(route_cost);
        0
    })
}

// Only the active QUIC peer determines the media policy. Other mesh devices
// may have unrelated costs, including while this connection uses a LAN IP.
pub(crate) fn route_cost(socket: &crate::transport::VibeHybridUdpSocket, addr: std::net::SocketAddr) -> i32 {
    let tunnel = socket.tunnel_endpoint();
    let ip = addr.ip().to_canonical();
    let peer = crate::transport::decode_stateless_tunnel_ula(addr).map(|(peer, _)| peer)
        .or_else(|| tunnel.as_ref().and_then(|t| t.resolve_virtual_ip(ip)));
    let Some(peer) = peer else { return 0; };
    tunnel.and_then(|t| t.classify_peer_link(peer))
        .map_or(-2, |(class, _)| crate::relay_gate::legacy_hops_indicator(class) as i32)
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_waiting_for_relay_consent(server_handle: u64) -> c_int {
    ffi_catch!(-1, || {
        let Some(server) = get_server(server_handle) else { return -1; };
        i32::from(server.state.relay_breaker.waiting_for_consent())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_active_route_cost(server_handle: u64) -> c_int {
    ffi_catch!(-1, || {
        let Some(server) = get_server(server_handle) else { return -1; };
        let Some(peer) = server.state.streaming_client() else { return -1; };
        let remote = peer.conn.remote_address();
        let raw_cost = route_cost(server.hybrid_socket(), remote);
        classify_live_route_tier(raw_cost, remote)
    })
}

pub(crate) fn live_path(client: &crate::client::VibeQuicClient) -> Option<(i32, std::net::SocketAddr)> {
    if client.connection.close_reason().is_some() { return None; }
    let remote = client.effective_server_addr();
    let mut cost = route_cost(client.hybrid_socket(), remote);
    // The active session owns consent. A trip notice from an old path must
    // not keep reporting "blocked" after the host has acknowledged this grant.
    if cost == 2 && client.relay_consent_pending.load(std::sync::atomic::Ordering::Acquire) {
        cost = 3;
    }
    let endpoint = std::net::SocketAddr::new(remote.ip().to_canonical(), remote.port());
    Some((cost, endpoint))
}

pub(crate) fn is_physical_lan_peer(addr: std::net::SocketAddr) -> bool {
    if crate::transport_ula::is_easytier_virtual_ipv4(addr.ip()) {
        return false;
    }
    if crate::pake_pair::is_strict_physical_lan_source(addr) {
        return true;
    }
    if let std::net::IpAddr::V6(v6) = addr.ip().to_canonical() {
        let seg = v6.segments();
        // Allow local ULA (`fc00::/7`) except synthetic tunnel namespace (`fd56:5350::/32`).
        if (seg[0] & 0xfe00) == 0xfc00 && !(seg[0] == 0xfd56 && seg[1] == 0x5350) {
            return true;
        }
    }
    false
}

/// Maps live `(route_cost, remote_socket_addr)` to `0 = LAN`, `1 = P2P`, `2 = Relay`, `3 = RelayBlocked`.
pub(crate) fn classify_live_route_tier(cost: i32, endpoint: std::net::SocketAddr) -> i32 {
    if cost >= 2 {
        cost
    } else if cost == 1 {
        1
    } else if cost == 0 {
        if is_physical_lan_peer(endpoint) { 0 } else { 1 }
    } else {
        cost
    }
}

/// Desktop only needs the live path class. Avoid formatting or allocating a string.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_active_route_cost(handle: u64) -> c_int {
    ffi_catch!(-1, || {
        get_client(handle)
            .and_then(|client| live_path(&client))
            .map_or(-1, |(cost, ep)| classify_live_route_tier(cost, ep))
    })
}

/// Only enable the desktop microphone control for an authorized negotiated uplink.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_mic_uplink_active(handle: u64) -> c_int {
    ffi_catch!(0, || {
        i32::from(get_client(handle).is_some_and(|client| {
            client.mic_uplink_active.load(std::sync::atomic::Ordering::Acquire) && client.connection.close_reason().is_none()
        }))
    })
}

/// Returns the path selected by the live socket, including automatic tunnel fallback.
pub fn client_active_route(handle: u64) -> Option<String> {
    let client = get_client(handle)?;
    let (cost, endpoint) = live_path(&client)?;
    // Take a passive snapshot. The Android handover debounce compares two
    // observations from the same connection, without sending more probes.
    Some(format!("{cost}|{endpoint}|{}", client.connection.stats().udp_rx.datagrams))
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_set_desktop_idle(server_handle: u64, is_idle: u8) -> c_int {
    ffi_catch!(-1, || {
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        srv.set_desktop_idle(is_idle != 0);
        0
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_get_relay_dropped_shards(server_handle: u64) -> u32 {
    ffi_catch!(0, || {
        get_server(server_handle)
            .map(|s| s.state.relay_breaker.dropped_video_shards())
            .unwrap_or(0)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_latest_pointer_delta(
    server_handle: u64,
    out_dx: *mut i32,
    out_dy: *mut i32,
) -> c_int {
    ffi_catch!(-1, || {
        if out_dx.is_null() || out_dy.is_null() {
            return -1;
        }
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        let (dx, dy) = srv.latest_pointer_delta();
        unsafe {
            *out_dx = dx;
            *out_dy = dy;
        }
        0
    })
}

// No URI, credential, host-provided message or network address may appear
// in a controller-facing enrollment error.
pub const PAIR_BUSY: c_int = -2;
pub const PAIR_EXPIRED: c_int = -3;
pub const PAIR_IDENTITY: c_int = -4;
pub const PAIR_UNREACHABLE: c_int = -5;
pub const PAIR_DENIED: c_int = -6;

pub(crate) fn enrollment_failure(error: &str) -> c_int {
    let e = error.to_ascii_lowercase();
    if e.contains("pairing-busy") || e.contains("cooldown") || e.contains("another pairing") {
        PAIR_BUSY
    } else if e.contains("enrollment-not-active")
        || e.contains("pin-not-active")
        || e.contains("token expired")
        || e.contains("pin expired")
    {
        PAIR_EXPIRED
    } else if e.contains("certificate") || e.contains("ed25519") || e.contains("self-loopback") {
        PAIR_IDENTITY
    } else if e.contains("pairing rejected")
        || e.contains("verification failed")
        || e.contains("invalid pin")
        || e.contains("wrong pin")
    {
        PAIR_DENIED
    } else if e.contains("connect") || e.contains("timed out") || e.contains("unreachable") || e.contains("endpoint") {
        PAIR_UNREACHABLE
    } else {
        -1
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_client_pair_enrollment_uri(
    enrollment_uri_str: *const c_char,
    client_identity_handle: u64,
    device_uuid_str: *const c_char,
    out_server_ed25519_hex: *mut *mut c_char,
) -> c_int {
    unsafe { vibe_client_pair_enrollment_on_network(enrollment_uri_str, client_identity_handle,
        device_uuid_str, out_server_ed25519_hex, None) }
}

/// # Safety
/// Same pointer and output ownership rules as `vibe_client_pair_enrollment_uri`.
pub unsafe fn vibe_client_pair_enrollment_on_network(
    enrollment_uri_str: *const c_char,
    client_identity_handle: u64,
    device_uuid_str: *const c_char,
    out_server_ed25519_hex: *mut *mut c_char,
    network: Option<u64>,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(uri) = cstr_to_string(enrollment_uri_str) else {
            return -1;
        };
        let Some(cid) = IDENTITIES.get(&client_identity_handle).map(|v| v.clone()) else {
            return -1;
        };
        let dev_uuid = cstr_to_string(device_uuid_str).unwrap_or_else(|| "vvremote-client".into());
        match ffi_block_on(VibeQuicClient::pair_uri_on_network(
            &uri,
            &cid,
            &dev_uuid,
            "VV Remote",
            network,
        )) {
            Ok((ed_pub, _)) => {
                if !out_server_ed25519_hex.is_null() {
                    unsafe {
                        *out_server_ed25519_hex = string_to_c_ptr(&hex_encode(&ed_pub));
                    }
                }
                0
            }
            Err(error) => enrollment_failure(&error),
        }
    })
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn vibe_client_reconfigure_session_ex(
    client_handle: u64,
    track_id: u32,
    width: u32,
    height: u32,
    fps_x100: u32,
    codec: u32,
    enable_hdr10: u8,
    chroma_subsampling: u32,
    host_dpi_scale_percent: u32,
    target_max_bitrate_kbps: u32,
    reason: u32,
    out_refresh_tier: *mut u32,
) -> i32 {
    ffi_catch!(-1, || {
        let Some(c) = get_client(client_handle) else {
            return -1;
        };
        let req = ReconfigureSessionRequest {
            width,
            height,
            fps_x100,
            enable_hdr10: enable_hdr10 != 0,
            target_max_bitrate_kbps,
            min_floor_bitrate_kbps: (target_max_bitrate_kbps / 12).max(1_500),
            reason,
            track_id,
            codec,
            bit_depth: if enable_hdr10 != 0 { 10 } else { 8 },
            chroma_subsampling,
            host_dpi_scale_percent,
        };
        match ffi_block_on(c.reconfigure_session(&req)) {
            Ok(resp) if resp.applied => {
                if !out_refresh_tier.is_null() {
                    unsafe {
                        *out_refresh_tier = resp.refresh_tier;
                    }
                }
                resp.new_media_epoch as i32
            }
            _ => -1,
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_client_set_relay_policy(
    client_handle: u64,
    allow_single_session_relay: u8,
    relay_max_bitrate_kbps: u32,
    out_effective_cap_kbps: *mut u32,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(c) = get_client(client_handle) else {
            return -1;
        };
        match ffi_block_on(
            c.set_relay_policy(allow_single_session_relay != 0, relay_max_bitrate_kbps),
        ) {
            Ok(resp) => {
                if resp.relay_allowed != (allow_single_session_relay != 0) { return -1; }
                if !out_effective_cap_kbps.is_null() {
                    unsafe {
                        *out_effective_cap_kbps = resp.effective_cap_kbps;
                    }
                }
                0
            }
            Err(_) => -1,
        }
    })
}

/// Non-blocking path handover notification (`0` on success, `-1` on invalid handle/error).
#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_notify_path_handover(
    client_handle: u64,
    network_generation_hint: u64,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(c) = get_client(client_handle) else {
            return -1;
        };
        if c.notify_path_handover(network_generation_hint).is_ok() {
            0
        } else {
            -1
        }
    })
}

#[allow(clippy::too_many_arguments)]
fn send_kbm_snapshot_inner(
    client_handle: u64,
    track_id: u8,
    seq: u32,
    x_or_dx: i32,
    y_or_dy: i32,
    mode_and_mods: u8,
    rx: i16,
    ry: i16,
    button_flags: u32,
    has_edge: u8,
    edge_is_down: u8,
    _edge_gen: u8,
    edge_vk_code: u16,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(c) = get_client(client_handle) else {
            return -1;
        };
        // Keyboard edges have their own ordered lane. A pointer sample never
        // republishes an earlier keystroke, even after a long sequence gap.
        let norm_vk = InputEdgeEvent::normalize_vk_code(edge_vk_code);
        let key = (has_edge != 0 && norm_vk & 0xFF != 0).then_some((edge_is_down != 0, norm_vk));
        let pkt = InputSnapshotPacket {
            track_id,
            controller_id: CONTROLLER_ID_KEYBOARD_MOUSE,
            edge_count: 0,
            input_seq: seq,
            client_ts_us: c.now_mono_us(),
            button_flags,
            lt: 0,
            rt: 0,
            lx: 0,
            ly: 0,
            rx,
            ry,
            accum_mouse_x: x_or_dx,
            accum_mouse_y: y_or_dy,
            edges: [InputEdgeEvent::empty(); 3],
            pointer_mode_and_mods: mode_and_mods,
        };
        if c.send_pointer_with_key(&pkt, key).is_ok() {
            0
        } else {
            -1
        }
    })
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn vibe_client_send_pointer_and_key(
    client_handle: u64,
    track_id: u8,
    seq: u32,
    accum_mouse_x: i32,
    accum_mouse_y: i32,
    button_flags: u32,
    edge_is_down: u8,
    edge_gen: u8,
    edge_vk_code: u16,
) -> c_int {
    send_kbm_snapshot_inner(
        client_handle,
        track_id,
        seq,
        accum_mouse_x,
        accum_mouse_y,
        0,
        0,
        0,
        button_flags,
        u8::from(edge_vk_code != 0),
        edge_is_down,
        edge_gen,
        edge_vk_code,
    )
}

/// Sends cumulative pointer, keyboard edge, and cumulative wheel (`INP-R3-02`):
/// unconditionally sets `POINTER_HAS_WHEEL_RX_RY` so scrolling back to cumulative `0`
/// (`+120 -> 0`) is never omitted or swallowed!
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn vibe_client_send_pointer_key_and_wheel(
    client_handle: u64,
    track_id: u8,
    seq: u32,
    x_or_dx: i32,
    y_or_dy: i32,
    pointer_mode_flags: u8,
    wheel_v_120: i16,
    wheel_h_120: i16,
    button_flags: u32,
    has_edge: u8,
    edge_is_down: u8,
    edge_gen: u8,
    edge_vk_code: u16,
) -> c_int {
    send_kbm_snapshot_inner(
        client_handle,
        track_id,
        seq,
        x_or_dx,
        y_or_dy,
        pointer_mode_flags | POINTER_HAS_WHEEL_RX_RY,
        wheel_v_120,
        wheel_h_120,
        button_flags,
        has_edge,
        edge_is_down,
        edge_gen,
        edge_vk_code,
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_send_key_all_up_sync(
    client_handle: u64,
    track_id: u32,
    sync_seq: u32,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(c) = get_client(client_handle) else {
            return -1;
        };
        let msg = KeyStateSyncMessage {
            track_id,
            sync_seq,
            all_keys_up: true,
            modifiers_mask: 0,
            pressed_vk_codes: Vec::new(),
        };
        if c.enqueue_release(msg) {
            0
        } else {
            -1
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_parse_easytier_min_route_cost(
    network_info_json: *const c_char,
) -> c_int {
    ffi_catch!(0, || {
        let Some(raw) = cstr_to_string(network_info_json) else {
            return 0;
        };
        if raw.trim().is_empty() {
            return 0;
        }
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
            return 0;
        };
        let mut min_cost: Option<u64> = None;
        fn scan_routes(v: &serde_json::Value, min_cost: &mut Option<u64>) {
            match v {
                serde_json::Value::Object(map) => {
                    if let Some(routes) = map.get("routes").and_then(|r| r.as_array()) {
                        for rt in routes {
                            if let Some(c) = rt.get("cost").and_then(|x| x.as_u64())
                                && c > 0
                            {
                                *min_cost = Some(min_cost.map_or(c, |m| m.min(c)));
                            }
                        }
                    }
                    if let Some(peers) = map.get("reachable_peers").and_then(|r| r.as_array()) {
                        for peer in peers {
                            let c = peer
                                .get("cost")
                                .and_then(|x| x.as_u64())
                                .filter(|&x| x > 0)
                                .or_else(|| {
                                    match peer.get("link_kind").and_then(|x| x.as_str()) {
                                        Some("PunchedP2p") => Some(1),
                                        Some("MeteredRelay") => Some(2),
                                        _ => None,
                                    }
                                });
                            if let Some(c) = c {
                                *min_cost = Some(min_cost.map_or(c, |m| m.min(c)));
                            }
                        }
                    }
                    for child in map.values() {
                        scan_routes(child, min_cost);
                    }
                }
                serde_json::Value::Array(arr) => {
                    for child in arr {
                        scan_routes(child, min_cost);
                    }
                }
                _ => {}
            }
        }
        scan_routes(&val, &mut min_cost);
        min_cost.unwrap_or(0).min(255) as c_int
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_client_analyze_e2e_frame(
    client_handle: u64,
    track_id: u8,
    frame_id: u32,
    client_decode_queue_us: u32,
    client_decode_dur_us: u32,
    target_frame_budget_us: u32,
    out_diag: *mut VibeCE2eDiagnostic,
) -> c_int {
    ffi_catch!(-1, || {
        if out_diag.is_null() {
            return -1;
        }
        let Some(c) = get_client(client_handle) else {
            return -1;
        };
        let Some(d) = c.analyze_timed_video_shard(track_id, frame_id,
            client_decode_queue_us,
            client_decode_dur_us,
            target_frame_budget_us,
        ) else {
            return 0;
        };
        unsafe {
            *out_diag = d.into();
        }
        1
    })
}

/// 0 indicates ordered queue admission. Return -28 for backpressure and
/// -1 for an invalid client, invalid text or a failed stream.
/// # Safety
/// A non-null pointer must refer to a live, NUL-terminated byte string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_client_send_ime_commit(
    client_handle: u64,
    utf8_text: *const c_char,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(c) = get_client(client_handle) else {
            return -1;
        };
        if utf8_text.is_null() { return -1; }
        let text = unsafe { std::ffi::CStr::from_ptr(utf8_text) };
        if text.to_bytes().len() > crate::protocol::MAX_CONTROL_FRAME_BYTES {
            return crate::ffi_server_io::VIBE_ERR_ENOSPC;
        }
        let Ok(text) = text.to_str() else {
            return -1;
        };
        let msg = ImeTextMessage {
            action: VSP_IME_ACTION_COMMIT_UTF8,
            text_utf8: text.to_owned(),
            cursor_char_offset: 0,
            delete_before_chars: 0,
            track_id: 0,
        };
        c.enqueue_ime(msg)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_send_quick_input(
    client_handle: u64,
    seq: u32,
    buttons: u32,
    lx: i16,
    ly: i16,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(c) = get_client(client_handle) else {
            return -1;
        };
        let pkt = InputSnapshotPacket {
            track_id: 0,
            controller_id: 0,
            edge_count: 0,
            input_seq: seq,
            client_ts_us: c.now_mono_us(),
            button_flags: buttons,
            lt: 0,
            rt: 0,
            lx,
            ly,
            rx: 0,
            ry: 0,
            accum_mouse_x: 0,
            accum_mouse_y: 0,
            edges: [InputEdgeEvent::empty(); 3],
            pointer_mode_and_mods: 0,
        };
        if c.send_pointer_snapshot(&pkt).is_ok() {
            0
        } else {
            -1
        }
    })
}
