//! VSP/1 v1.2 Unified ABR, `DesktopIdleGate`, Zero-Copy ROI QP Matrix, Low-Latency SPS VUI,
//! and Flexible Client `MediaCapabilityCatalog` C-ABI Surface
//! (`ARCH-R2-01`: `DashMap<u64, Arc<Mutex<T>>>` + `-403` Pin Reject + `-409` Self-Loopback Sentinel).

use std::ffi::{c_char, c_int};
use std::sync::atomic::Ordering;
use std::sync::{Arc, LazyLock, Mutex};

use dashmap::DashMap;

use crate::crypto_pair::hex_decode_32;
use crate::desktop_abr::{
    DesktopCaptureHealth, DesktopIdleGate, IdleGateTickInput, RoiDirtyRect,
    RoiQpMapBuilder, SpsVuiLowLatencyParams,
};
use crate::media_caps::{CODEC_H264, CODEC_HEVC, MediaCapabilityCatalog};
use crate::net_policy::{VspMigrationPolicy, VspMtuPolicy};
use crate::protocol::{CONNECT_ERR_SELF_LOOPBACK, StartSessionRequest};
use crate::transport::InProcessTunnelEndpoint;
use crate::{
    CLIENTS, IDENTITIES, NEXT_HANDLE_ID, cstr_to_string, ffi_block_on, ffi_catch, get_server,
};

static IDLE_GATES: LazyLock<DashMap<u64, Arc<Mutex<DesktopIdleGate>>>> =
    LazyLock::new(DashMap::new);
const MAX_SAFE_DIRTY_RECT_SLICE: usize =
    (isize::MAX as usize) / std::mem::size_of::<RoiDirtyRect>();

#[inline]
fn get_idle_gate(handle: u64) -> Option<Arc<Mutex<DesktopIdleGate>>> {
    IDLE_GATES.get(&handle).map(|r| Arc::clone(r.value()))
}

/// Cross-language 16-byte C-ABI ROI dirty rectangle (`vibe_quic_ffi.h:260-266`).
pub type VibeCRoiDirtyRect = RoiDirtyRect;
const _: () = assert!(std::mem::size_of::<VibeCRoiDirtyRect>() == 16);

/// Cross-language 8-byte C-ABI H.264/HEVC low-latency SPS VUI descriptor (`vibe_quic_ffi.h:268-278`).
pub type VibeCSpsVuiLowLatencyParams = SpsVuiLowLatencyParams;
const _: () = assert!(std::mem::size_of::<VibeCSpsVuiLowLatencyParams>() == 8);

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VibeCIdleGateDecision {
    pub phase: u8,
    pub should_encode_frame: u8,
    pub wakeup_from_deep_sleep: u8,
    pub force_ltr_repair_pto: u8,
    pub has_pto_ref_ltr_slot: u8,
    pub pto_ref_ltr_slot: u8,
    pub force_intra_fallback: u8,
    pub min_parity_shards: u8,
    pub anchor_still_frame_id: u32,
    pub latest_emitted_frame_id: u32,
}
const _: () = assert!(std::mem::size_of::<VibeCIdleGateDecision>() == 16);

#[unsafe(no_mangle)]
pub extern "C" fn vibe_idle_gate_create(grace_duration_us: u64) -> u64 {
    ffi_catch!(0, || {
        let h = NEXT_HANDLE_ID.fetch_add(1, Ordering::Relaxed);
        IDLE_GATES.insert(h, Arc::new(Mutex::new(DesktopIdleGate::new(grace_duration_us))));
        h
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_idle_gate_destroy(handle: u64) {
    ffi_catch!((), || {
        IDLE_GATES.remove(&handle);
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_idle_gate_notify_emitted(handle: u64, frame_id: u32, is_dirty: u8) -> c_int {
    ffi_catch!(-1, || {
        let Some(gate) = get_idle_gate(handle) else {
            return -1;
        };
        gate.lock()
            .unwrap()
            .notify_frame_emitted(frame_id, is_dirty != 0);
        0
    })
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn vibe_idle_gate_step(
    handle: u64,
    now_us: u64,
    dirty_rect_count: u32,
    srtt_us: u64,
    client_has_decoded: u8,
    client_last_decoded_frame_id: u32,
    loss_repair_requested: u8,
    has_acked_ltr_slot: u8,
    acked_ltr_slot: u8,
    out_decision: *mut VibeCIdleGateDecision,
) -> c_int {
    unsafe {
        vibe_idle_gate_step_with_capture_health(
            handle,
            now_us,
            dirty_rect_count,
            srtt_us,
            client_has_decoded,
            client_last_decoded_frame_id,
            loss_repair_requested,
            has_acked_ltr_slot,
            acked_ltr_slot,
            DesktopCaptureHealth::Healthy as u8,
            std::ptr::null_mut(),
            out_decision,
        )
    }
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn vibe_idle_gate_step_with_capture_health(
    handle: u64,
    now_us: u64,
    dirty_rect_count: u32,
    srtt_us: u64,
    client_has_decoded: u8,
    client_last_decoded_frame_id: u32,
    loss_repair_requested: u8,
    has_acked_ltr_slot: u8,
    acked_ltr_slot: u8,
    capture_health: u8,
    out_privilege_blocked_kind: *mut u8,
    out_decision: *mut VibeCIdleGateDecision,
) -> c_int {
    ffi_catch!(-1, || {
        if out_decision.is_null() {
            return -1;
        }
        let Some(gate) = get_idle_gate(handle) else {
            return -1;
        };
        let out = gate.lock().unwrap().step(IdleGateTickInput {
            now_us,
            dirty_rect_count,
            srtt_us,
            client_has_decoded: client_has_decoded != 0,
            client_last_decoded_frame_id,
            loss_repair_requested: loss_repair_requested != 0,
            acked_ltr_slot: (has_acked_ltr_slot != 0).then_some(acked_ltr_slot & 0x03),
            capture_health: DesktopCaptureHealth::from_u8(capture_health),
        });
        unsafe {
            if !out_privilege_blocked_kind.is_null() {
                *out_privilege_blocked_kind = out.privilege_blocked_kind;
            }
            *out_decision = VibeCIdleGateDecision {
                phase: out.phase as u8,
                should_encode_frame: u8::from(out.should_encode_frame),
                wakeup_from_deep_sleep: u8::from(out.wakeup_from_deep_sleep),
                force_ltr_repair_pto: u8::from(out.force_ltr_repair_pto),
                has_pto_ref_ltr_slot: u8::from(out.pto_ref_ltr_slot.is_some()),
                pto_ref_ltr_slot: out.pto_ref_ltr_slot.unwrap_or(0),
                force_intra_fallback: u8::from(out.force_intra_fallback),
                min_parity_shards: out.min_parity_shards,
                anchor_still_frame_id: out.anchor_still_frame_id.unwrap_or(0),
                latest_emitted_frame_id: out.latest_emitted_frame_id.unwrap_or(0),
            };
        }
        0
    })
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn vibe_build_roi_qp_map(
    frame_width: u32,
    frame_height: u32,
    block_size: u32,
    has_cursor: u8,
    cursor_x: i32,
    cursor_y: i32,
    cursor_radius_px: u32,
    dirty_rects_ptr: *const VibeCRoiDirtyRect,
    dirty_rects_len: usize,
    out_qp_map_ptr: *mut i8,
    out_qp_map_cap: usize,
) -> isize {
    ffi_catch!(-1, || {
        if dirty_rects_len > MAX_SAFE_DIRTY_RECT_SLICE || out_qp_map_cap > isize::MAX as usize {
            return -1;
        }
        if dirty_rects_len > 0 && dirty_rects_ptr.is_null() {
            return -1;
        }
        let rects = if dirty_rects_len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(dirty_rects_ptr, dirty_rects_len) }
        };
        let cursor_opt = (has_cursor != 0).then_some((cursor_x, cursor_y));
        unsafe {
            RoiQpMapBuilder::write_qp_map_raw(
                frame_width,
                frame_height,
                block_size,
                cursor_opt,
                cursor_radius_px,
                rects,
                out_qp_map_ptr,
                out_qp_map_cap,
            )
        }
        .map_or(-1, |n| n as isize)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_compute_sps_vui_low_latency(
    active_ltr_slots: u32,
    out_params: *mut VibeCSpsVuiLowLatencyParams,
) -> c_int {
    ffi_catch!(-1, || {
        if out_params.is_null() {
            return -1;
        }
        unsafe {
            *out_params = SpsVuiLowLatencyParams::compute(active_ltr_slots);
        }
        0
    })
}

pub const CONNECT_ERR_KIND_NONE: i32 = 0;
pub const CONNECT_ERR_KIND_SECURITY_REJECTED: i32 = 1;
pub const CONNECT_ERR_KIND_SELF_LOOPBACK: i32 = 2;
pub const CONNECT_ERR_KIND_DIRECT_ONLY_FAILED: i32 = 3;
pub const CONNECT_ERR_KIND_TIMEOUT: i32 = 4;
pub const CONNECT_ERR_KIND_REFUSED_OR_UNREACHABLE: i32 = 5;
pub const CONNECT_ERR_KIND_PRIVACY_UNAVAILABLE: i32 = 6;
pub const CONNECT_ERR_KIND_OTHER: i32 = 7;

std::thread_local! {
    static LAST_CONNECT_SECURITY_REJECTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static LAST_CONNECT_SELF_LOOPBACK_REJECTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static LAST_CONNECT_ERROR_KIND: std::cell::Cell<i32> = const { std::cell::Cell::new(CONNECT_ERR_KIND_NONE) };
}

#[inline]
pub fn take_last_connect_security_rejected() -> bool {
    LAST_CONNECT_SECURITY_REJECTED.with(|c| c.replace(false))
}

#[inline]
pub fn take_last_connect_self_loopback_rejected() -> bool {
    LAST_CONNECT_SELF_LOOPBACK_REJECTED.with(|c| c.replace(false))
}

#[inline]
pub fn take_last_connect_error_kind() -> i32 {
    LAST_CONNECT_ERROR_KIND.with(|c| c.replace(CONNECT_ERR_KIND_NONE))
}

#[inline]
pub fn set_last_connect_error_kind(kind: i32) {
    LAST_CONNECT_ERROR_KIND.with(|c| c.set(kind));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_take_last_connect_security_rejected() -> i32 {
    i32::from(take_last_connect_security_rejected())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_take_last_connect_error_kind() -> i32 {
    take_last_connect_error_kind()
}

#[inline]
pub fn classify_connect_error_kind(err: &str) -> i32 {
    if err.trim().is_empty() {
        return CONNECT_ERR_KIND_NONE;
    }
    if err == crate::protocol::PRIVACY_UNAVAILABLE {
        return CONNECT_ERR_KIND_PRIVACY_UNAVAILABLE;
    }
    if is_connect_error_self_loopback(err) {
        return CONNECT_ERR_KIND_SELF_LOOPBACK;
    }
    if is_connect_error_security_rejection(err) {
        return CONNECT_ERR_KIND_SECURITY_REJECTED;
    }
    let lower = err.to_ascii_lowercase();
    if lower.contains("p2p direct connection unavailable") || lower.contains("direct_only") {
        return CONNECT_ERR_KIND_DIRECT_ONLY_FAILED;
    }
    if lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("deadline")
        || lower.contains("elapsed")
    {
        return CONNECT_ERR_KIND_TIMEOUT;
    }
    if lower.contains("refused")
        || lower.contains("unreachable")
        || lower.contains("connection reset")
        || lower.contains("no route")
        || lower.contains("host is down")
    {
        return CONNECT_ERR_KIND_REFUSED_OR_UNREACHABLE;
    }
    CONNECT_ERR_KIND_OTHER
}

#[inline]
pub fn is_connect_error_self_loopback(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("self-loopback") || lower.contains("-409")
}

#[inline]
pub fn is_connect_error_security_rejection(err: &str) -> bool {
    if is_connect_error_self_loopback(err) {
        return false;
    }
    let lower = err.to_ascii_lowercase();
    lower.contains("mtls certificate")
        || lower.contains("ed25519")
        || lower.contains("mismatch")
        || lower.contains("certificate")
        || lower.contains("authorized_keys")
        || lower.contains("unauthorized")
        || lower.contains("-403")
        || lower.contains("status 401")
        || lower.contains("status 403")
}

#[derive(Clone, Copy, Default)]
struct RouteTierOverride {
    has_override: bool,
    width: u32,
    height: u32,
    follow_size: bool,
    has_size: bool,
    fps_x100: u32,
    follow_rate: bool,
    has_rate: bool,
    bitrate_kbps: u32,
}

impl RouteTierOverride {
    fn parse(v: &serde_json::Value) -> Self {
        let Some(obj) = v.as_object() else {
            return Self::default();
        };
        let follow_size = obj.get("followHostResolution").and_then(|x| x.as_bool()).unwrap_or(false);
        let width = obj
            .get("width")
            .or_else(|| obj.get("maxWidth"))
            .and_then(|x| x.as_u64())
            .unwrap_or(0) as u32;
        let height = obj
            .get("height")
            .or_else(|| obj.get("maxHeight"))
            .and_then(|x| x.as_u64())
            .unwrap_or(0) as u32;
        let has_size = follow_size || (width >= 320 && height >= 240);
        let follow_rate = obj.get("followHostFrameRate").and_then(|x| x.as_bool()).unwrap_or(false);
        let fps_x100 = obj
            .get("fpsX100")
            .and_then(|x| x.as_u64())
            .or_else(|| obj.get("maxFps").and_then(|x| x.as_u64()).map(|f| if f <= 300 { f * 100 } else { f }))
            .unwrap_or(0) as u32;
        let has_rate = follow_rate || (1500..=24_000).contains(&fps_x100);
        let bitrate_kbps = obj.get("bitrateKbps").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
        let has_bitrate = (1_500..=250_000).contains(&bitrate_kbps);
        Self {
            has_override: has_size || has_rate || has_bitrate,
            width,
            height,
            follow_size,
            has_size,
            fps_x100,
            follow_rate,
            has_rate,
            bitrate_kbps: if has_bitrate { bitrate_kbps } else { 0 },
        }
    }
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn vibe_client_connect_and_launch_with_catalog(
    server_addr_str: *const c_char,
    client_identity_handle: u64,
    pinned_server_ed25519_hex: *const c_char,
    app_id: u32,
    width: u32,
    height: u32,
    fps_x100: u32,
    target_max_bitrate_kbps: u32,
    catalog_json: *const c_char,
    out_initial_bitrate_kbps: *mut u32,
) -> u64 {
    ffi_catch!(0, || {
        LAST_CONNECT_SECURITY_REJECTED.with(|c| c.set(false));
        LAST_CONNECT_SELF_LOOPBACK_REJECTED.with(|c| c.set(false));
        set_last_connect_error_kind(CONNECT_ERR_KIND_NONE);
        let Some(target) = cstr_to_string(server_addr_str) else {
            return 0;
        };
        let Some(cid) = IDENTITIES.get(&client_identity_handle).map(|v| v.clone()) else {
            return 0;
        };
        let Some(ed_pub) = cstr_to_string(pinned_server_ed25519_hex)
            .and_then(|h| hex_decode_32(&h).ok())
        else {
            return 0;
        };
        if cid.ed25519_pubkey == ed_pub {
            LAST_CONNECT_SELF_LOOPBACK_REJECTED.with(|c| c.set(true));
            set_last_connect_error_kind(CONNECT_ERR_KIND_SELF_LOOPBACK);
            return CONNECT_ERR_SELF_LOOPBACK as u64;
        }
        let mut request_virtual_display = false;
        let mut virtual_display_as_secondary = false;
        let mut adjust_physical_display = false;
        let mut stretch_to_fit = false;
        let mut privacy_screen = false;
        let mut privacy_curtain = false;
        let mut audio_output_mode: u8 = crate::protocol::AUDIO_OUTPUT_CONTROLLER as u8;
        let mut requested_audio_layouts_mask: Option<u32> = None;
        let mut follow_size = false;
        let mut follow_rate = false;
        let mut want_mic = false;
        let mut local_cursor = true;
        let mut want_hdr = true;
        let mut want_yuv444 = false;
        let mut allow_single_session_relay = false;
        let mut lan_tier = RouteTierOverride::default();
        let mut p2p_tier = RouteTierOverride::default();
        let mut relay_tier = RouteTierOverride::default();
        let mut preferred = 0;
        let mut catalog = match cstr_to_string(catalog_json) {
            Some(raw) if !raw.trim().is_empty() => {
                if let Ok(options) = serde_json::from_str::<serde_json::Value>(&raw) {
                    local_cursor = options["preferLocalCursorChannel"].as_bool().unwrap_or(true);
                    want_mic = options["requestMicUplink"].as_bool().unwrap_or(false);
                    want_yuv444 = options["requestYuv444"].as_bool() == Some(true);
                    want_hdr = options["requestHdr10"].as_bool().unwrap_or(!want_yuv444);
                    allow_single_session_relay = options["allowSingleSessionRelay"].as_bool().unwrap_or(false);
                    lan_tier = RouteTierOverride::parse(&options["lanProfile"]);
                    p2p_tier = RouteTierOverride::parse(&options["p2pProfile"]);
                    relay_tier = RouteTierOverride::parse(&options["relayProfile"]);
                    preferred = crate::media_caps_json::preferred_codec(&options);
                    follow_size = options["followHostResolution"].as_bool().unwrap_or(false);
                    follow_rate = options["followHostFrameRate"].as_bool().unwrap_or(false);
                    request_virtual_display = options["requestVirtualDisplay"].as_bool().unwrap_or(false);
                    virtual_display_as_secondary = options["virtualDisplayAsSecondary"].as_bool().unwrap_or(false);
                    request_virtual_display |= virtual_display_as_secondary;
                    adjust_physical_display = !request_virtual_display
                        && options["adjustPhysicalDisplay"].as_bool().unwrap_or(false);
                    stretch_to_fit = options["stretchToFit"].as_bool().unwrap_or(false);
                    privacy_screen = options["privacyScreen"].as_bool().unwrap_or(false);
                    privacy_curtain = options["privacyCurtain"].as_bool().unwrap_or(false);
                    audio_output_mode = if let Some(m) = options["audioOutputMode"].as_u64() {
                        if m <= 2 { m as u8 } else { 0 }
                    } else {
                        match options["audioOutputMode"].as_str() {
                            Some("host") => crate::protocol::AUDIO_OUTPUT_HOST as u8,
                            Some("both") => crate::protocol::AUDIO_OUTPUT_BOTH as u8,
                            Some("controller") => crate::protocol::AUDIO_OUTPUT_CONTROLLER as u8,
                            _ if options["playHostAudio"].as_bool().unwrap_or(false) => {
                                crate::protocol::AUDIO_OUTPUT_BOTH as u8
                            }
                            _ => crate::protocol::AUDIO_OUTPUT_CONTROLLER as u8,
                        }
                    };
                    if let Some(layout_str) = options["audioChannelLayout"]
                        .as_str()
                        .or_else(|| options["audioChannels"].as_str())
                    {
                        let norm = layout_str.trim().to_ascii_lowercase();
                        requested_audio_layouts_mask = Some(match norm.as_str() {
                            "7.1" | "surround_7_1" | "7_1" => {
                                crate::media_caps::AUDIO_LAYOUT_STEREO_2_0
                                    | crate::media_caps::AUDIO_LAYOUT_SURROUND_5_1
                                    | crate::media_caps::AUDIO_LAYOUT_SURROUND_7_1
                            }
                            "5.1" | "surround_5_1" | "5_1" => {
                                crate::media_caps::AUDIO_LAYOUT_STEREO_2_0
                                    | crate::media_caps::AUDIO_LAYOUT_SURROUND_5_1
                            }
                            _ => crate::media_caps::AUDIO_LAYOUT_STEREO_2_0,
                        });
                    }
                }
                let Ok(cat) = MediaCapabilityCatalog::from_client_json_flexible(&raw) else {
                    return 0;
                };
                cat
            }
            _ => MediaCapabilityCatalog::default_desktop_host_catalog(),
        };
        if let Some(mask) = requested_audio_layouts_mask {
            let audio_cat = catalog
                .audio
                .get_or_insert_with(|| crate::media_caps::AudioCapabilityCatalog {
                    downlink: None,
                    uplink_mic: None,
                });
            let dl = audio_cat
                .downlink
                .get_or_insert_with(|| crate::media_caps::DownlinkAudioCap {
                    supported_frame_durations_us: vec![2_500, 5_000, 10_000, 20_000],
                    channel_layouts_mask: mask,
                    spatial_object_metadata_capable: false,
                    max_spatial_objects: 0,
                    head_tracking_quat_uplink: false,
                });
            dl.channel_layouts_mask = mask;
        }
        let req_audio_channels = catalog
            .audio
            .as_ref()
            .and_then(|a| a.downlink.as_ref())
            .map_or(2u32, |d| {
                if (d.channel_layouts_mask & crate::media_caps::AUDIO_LAYOUT_SURROUND_7_1) != 0 {
                    8
                } else if (d.channel_layouts_mask & crate::media_caps::AUDIO_LAYOUT_SURROUND_5_1) != 0 {
                    6
                } else {
                    2
                }
            });
        // Do not reinterpret a hardware profile or a cached extension as
        // consent. Explicit HDR takes precedence even on an SDR-only host.
        crate::desktop_media::yuv444::set_request(
            &mut catalog, want_yuv444 && !want_hdr && matches!(preferred, 0 | CODEC_H264),
        );
        if privacy_screen || privacy_curtain {
            let bits = u8::from(privacy_curtain || privacy_screen)
                | (u8::from(privacy_screen) << 1);
            catalog.extensions.retain(|e| e.namespace_uri != crate::protocol::PRIVACY_OPTIONS_EXT_URI);
            catalog.extensions.push(crate::media_caps::CapabilityExtension {
                namespace_uri: crate::protocol::PRIVACY_OPTIONS_EXT_URI.into(),
                version: 1,
                critical: false,
                payload: vec![bits],
            });
        }
        catalog
            .extensions
            .retain(|e| e.namespace_uri != crate::protocol::AUDIO_OUTPUT_EXT_URI);
        catalog.extensions.push(crate::media_caps::CapabilityExtension {
            namespace_uri: crate::protocol::AUDIO_OUTPUT_EXT_URI.into(),
            version: 1,
            critical: false,
            payload: vec![audio_output_mode],
        });
        if app_id != 0 {
            catalog.extensions.push(crate::media_caps::CapabilityExtension {
                namespace_uri: crate::network_debug::URI.into(),
                version: 1, critical: false, payload: Vec::new(),
            });
        }
        // An AVC-only sink must never fall back to HEVC when the desktop
        // dimensions or refresh rate exceed the advertised profile limits.
        let avc_only = !catalog.video_profiles.is_empty()
            && catalog.video_profiles.iter().all(|p| p.codec == CODEC_H264);
        let desktop_sdr = crate::performance_options::offered(Some(&catalog)) != 0;
        let codec = if avc_only { CODEC_H264 }
            else if preferred > 0 && catalog.video_profiles.iter().any(|p| p.codec == preferred) {
                preferred
            } else { CODEC_HEVC };
        let mut req = StartSessionRequest {
            app_id,
            width,
            height,
            fps_x100,
            codec,
            enable_hdr10: want_hdr && codec != CODEC_H264 && !desktop_sdr,
            target_max_bitrate_kbps,
            min_floor_bitrate_kbps: (target_max_bitrate_kbps / 12).max(1_500),
            audio_channels: req_audio_channels,
            request_virtual_display,
            virtual_display_as_secondary,
            adjust_physical_display,
            stretch_to_fit,
            mtu_payload_size: VspMtuPolicy::QUIC_MAX_DPLPMTUD_UPPER_BOUND as u32,
            prefer_local_cursor_channel: local_cursor,
            client_media_catalog: Some(catalog),
            request_mic_uplink: want_mic,
            enable_wire_observability: false,
            observability_sample_interval: 1,
            track_id: 0,
            host_dpi_scale_percent: 0,
            allow_single_session_relay,
            relay_max_bitrate_kbps: if relay_tier.bitrate_kbps > 0 {
                relay_tier.bitrate_kbps
            } else if allow_single_session_relay {
                target_max_bitrate_kbps
            } else {
                VspMigrationPolicy::DEFAULT_RELAY_CEILING_KBPS
            },
        };
        let (client, init_kbps) = match ffi_block_on(async {
            let mut client = crate::p2p_prewarm::connect_controller(&target, &cid, ed_pub).await?;
            let boot = client.fetch_bootstrap("").await?;
            let (w, h, rate) = (boot.desktop_width, boot.desktop_height, boot.desktop_fps_x100);
            client.host_display_mode = [w, h, rate];
            let active_tier = crate::ffi_vsp_ext::live_path(&client)
                .map_or(0, |(cost, ep)| crate::ffi_vsp_ext::classify_live_route_tier(cost, ep));
            let tier_override = if active_tier >= 2 {
                Some(relay_tier)
            } else if active_tier == 1 || active_tier < 0 {
                Some(p2p_tier)
            } else {
                Some(lan_tier)
            };
            if let Some(ov) = tier_override.filter(|o| o.has_override) {
                if ov.has_size {
                    follow_size = ov.follow_size;
                    if !ov.follow_size {
                        req.width = ov.width & !1;
                        req.height = ov.height & !1;
                    }
                }
                if ov.has_rate {
                    follow_rate = ov.follow_rate;
                    if !ov.follow_rate {
                        req.fps_x100 = ov.fps_x100;
                    }
                }
                if ov.bitrate_kbps > 0 {
                    req.target_max_bitrate_kbps = ov.bitrate_kbps;
                    req.min_floor_bitrate_kbps = (ov.bitrate_kbps / 12).max(1_500);
                    if active_tier >= 2 {
                        req.relay_max_bitrate_kbps = ov.bitrate_kbps;
                    }
                }
            }
            if active_tier >= 2 && allow_single_session_relay && relay_tier.bitrate_kbps == 0 {
                req.relay_max_bitrate_kbps = req.target_max_bitrate_kbps;
            }
            if follow_size && (320..=4096).contains(&w) && (240..=4096).contains(&h) {
                req.width = w & !1;
                req.height = h & !1;
                // Matching dimensions do not change the requested display mode.
            }
            if follow_rate && (1500..=24_000).contains(&rate) {
                req.fps_x100 = rate;
            }
            // A failed display open can close QUIC before StartSessionResponse arrives.
            let launch = client.start_session(&req).await.map_err(|error| {
                if client.terminal_close_code() == Some(crate::protocol::VSP_ERR_DISPLAY_UNAVAILABLE) {
                    crate::host_actions::MODE_UNSUPPORTED.to_string()
                } else {
                    error
                }
            })?;
            if !launch.accepted {
                client.close();
                return Err(launch.error_message);
            }
            if avc_only && launch.negotiated_codec != CODEC_H264 {
                client.close();
                return Err("host did not accept the configured AVC decoder".into());
            }
            Ok((client, launch.negotiated_initial_bitrate_kbps))
        }) {
            Ok(pair) => pair,
            Err(err) => {
                set_last_connect_error_kind(classify_connect_error_kind(&err));
                if err == crate::protocol::PRIVACY_UNAVAILABLE {
                    return crate::protocol::VSP_ERR_PRIVACY_UNAVAILABLE as u64;
                }
                if err == crate::host_actions::NOT_AVAILABLE {
                    return crate::protocol::VSP_ERR_APP_UNAVAILABLE as u64;
                }
                if err == crate::host_actions::MODE_UNSUPPORTED {
                    return crate::protocol::VSP_ERR_DISPLAY_UNAVAILABLE as u64;
                }
                if is_connect_error_self_loopback(&err) {
                    LAST_CONNECT_SELF_LOOPBACK_REJECTED.with(|c| c.set(true));
                    return CONNECT_ERR_SELF_LOOPBACK as u64;
                }
                if is_connect_error_security_rejection(&err) {
                    LAST_CONNECT_SECURITY_REJECTED.with(|c| c.set(true));
                }
                return 0;
            }
        };
        if !out_initial_bitrate_kbps.is_null() {
            unsafe {
                *out_initial_bitrate_kbps = init_kbps;
            }
        }
        let h = NEXT_HANDLE_ID.fetch_add(1, Ordering::Relaxed);
        let client = Arc::new(client);
        let _ = client.network_debug.owner.set(Arc::downgrade(&client));
        CLIENTS.insert(h, client);
        h
    })
}

pub fn attach_tunnel_to_server_handle(
    server_handle: u64,
    tunnel: Option<Arc<dyn InProcessTunnelEndpoint>>,
) -> bool {
    let Some(srv) = get_server(server_handle) else {
        return false;
    };
    srv.hybrid_socket().attach_tunnel(tunnel);
    if srv.hybrid_socket().mesh_requires_direct() {
        srv.state.relay_breaker.reset_session_authorization();
    }
    crate::peer_rendezvous::install(&srv.state);
    true
}

#[test]
fn idle_gate_basic_call_matches_healthy_capture() {
    let basic = vibe_idle_gate_create(120_000);
    let extended = vibe_idle_gate_create(120_000);
    for handle in [basic, extended] {
        assert_eq!(vibe_idle_gate_notify_emitted(handle, 10, 1), 0);
    }
    for (now, dirty, repair) in [(1, 1, 0), (200_000, 0, 0), (400_000, 0, 1)] {
        let mut a = VibeCIdleGateDecision::default();
        let mut b = VibeCIdleGateDecision::default();
        let mut blocked = u8::MAX;
        unsafe {
            assert_eq!(vibe_idle_gate_step(basic, now, dirty, 10_000, 1, 10, repair, 1, 3, &mut a), 0);
            assert_eq!(vibe_idle_gate_step_with_capture_health(
                extended, now, dirty, 10_000, 1, 10, repair, 1, 3,
                DesktopCaptureHealth::Healthy as u8, &mut blocked, &mut b,
            ), 0);
        }
        assert_eq!(blocked, 0);
        assert_eq!(a, b);
    }
    vibe_idle_gate_destroy(basic);
    vibe_idle_gate_destroy(extended);
}
