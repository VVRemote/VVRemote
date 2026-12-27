//! Flexible JSON deserializer for `MediaCapabilityCatalog` supporting both native Rust
//! `snake_case` JSON and Android `VibeMediaCapCatalog.CatalogSnapshot.toJson()` `camelCase` JSON.

use serde::Deserialize;

use crate::media_caps::{
    AUDIO_LAYOUT_STEREO_2_0, AUDIO_LAYOUT_SURROUND_5_1, AUDIO_LAYOUT_SURROUND_7_1,
    AudioCapabilityCatalog, CHROMA_420, CHROMA_422, CHROMA_444, CHROMA_RGB, CODEC_AV1, CODEC_H264,
    CODEC_HEVC, CODEC_PYROWAVE, CODEC_VVC_H266, CapabilityExtension, DEFAULT_PING_PONG_LTR_SLOTS,
    DownlinkAudioCap, DynamicHdrCap, EXT_URI_CLIENT_GPU_UPSCALE_GSR, MAX_PROTOCOL_LTR_SLOTS,
    MediaCapabilityCatalog, PRIMARIES_BT709, PRIMARIES_BT2020, SliceLowLatencyCap,
    TRANSFER_ARIB_HLG, TRANSFER_BT709_SDR, TRANSFER_LINEAR_FP16, TRANSFER_ST2084_PQ,
    UplinkMicCap, VideoFormatProfile,
};

#[derive(Deserialize)]
#[serde(untagged)]
enum FlexibleStrOrU32 {
    Num(u32),
    Str(String),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AndroidVideoProfileJson {
    codec: FlexibleStrOrU32,
    #[serde(default = "default_bit_depth_8")]
    bit_depth: u32,
    #[serde(default, alias = "chroma")]
    chroma_subsampling: Option<FlexibleStrOrU32>,
    #[serde(default)]
    color_transfer: Option<FlexibleStrOrU32>,
    #[serde(default = "default_true")]
    hardware_accelerated: bool,
    #[serde(default, alias = "lowLatencyMode")]
    low_latency_feature: bool,
    #[serde(default)]
    max_bitrate_kbps: u32,
    #[serde(default)]
    max_width: Option<u32>,
    #[serde(default)]
    max_height: Option<u32>,
    #[serde(default, alias = "maxFps")]
    max_fps_x100: Option<u32>,
}

fn default_bit_depth_8() -> u32 {
    8
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AndroidCatalogSnapshotJson {
    #[serde(default)]
    max_width: u32,
    #[serde(default)]
    max_height: u32,
    #[serde(default, alias = "maxFpsX100")]
    max_fps: u32,
    #[serde(default = "default_ltr_2")]
    max_ltr_slots: u32,
    #[serde(default, alias = "supportsSubframeSlice")]
    sub_frame_slice_delivery: bool,
    #[serde(default = "default_true")]
    per_slice_micro_header: bool,
    #[serde(default = "default_slices_1")]
    max_slices_per_frame: u32,
    #[serde(default)]
    supports_hdr10_static: bool,
    #[serde(default)]
    supports_hdr10_plus_dynamic: bool,
    #[serde(default)]
    supports_dolby_vision_rpu: bool,
    #[serde(default)]
    supports_zero_copy_gpu_upscale: bool,
    #[serde(default)]
    supports_desktop_patches: bool,
    #[serde(default)]
    desktop_options: u32,
    #[serde(default)]
    preferred_desktop_codec: u8,
    #[serde(default)]
    supports_duplex_mic_opus: bool,
    #[serde(default)]
    supports_duplex_mic_vm: bool,
    #[serde(default = "default_true")]
    has_hardware_aec: bool,
    #[serde(default, alias = "supportsSpatializerBed")]
    supports_multichannel_spatializer_bed: bool,
    #[serde(default)]
    supports_spatial_audio_objects: bool,
    #[serde(default)]
    max_spatial_objects: u32,
    #[serde(default)]
    display_hdr_max_luminance_nits: f32,
    video_profiles: Vec<AndroidVideoProfileJson>,
}

fn default_ltr_2() -> u32 {
    DEFAULT_PING_PONG_LTR_SLOTS
}

fn default_slices_1() -> u32 {
    1
}

/// The desktop sends a named preference, Android sends a numeric codec ID.
/// Keep "auto" distinct from an explicit HEVC request.
pub(crate) fn preferred_codec(options: &serde_json::Value) -> u32 {
    match options["preferredCodec"].as_str() {
        Some("av1") => CODEC_AV1,
        Some("hevc") => CODEC_HEVC,
        Some("h264") => CODEC_H264,
        _ => 0,
    }
}

fn parse_flexible_codec(v: &FlexibleStrOrU32) -> u32 {
    match v {
        FlexibleStrOrU32::Num(n) => *n,
        FlexibleStrOrU32::Str(s) => match s.trim().to_ascii_uppercase().as_str() {
            "AV1" | "VIDEO/AV01" => CODEC_AV1,
            "HEVC" | "H265" | "H.265" | "VIDEO/HEVC" => CODEC_HEVC,
            "H264" | "AVC" | "H.264" | "VIDEO/AVC" => CODEC_H264,
            "VVC" | "H266" | "H.266" => CODEC_VVC_H266,
            "PYROWAVE" => CODEC_PYROWAVE,
            _ => CODEC_HEVC,
        },
    }
}

fn parse_flexible_chroma(v: Option<&FlexibleStrOrU32>) -> u32 {
    match v {
        None => CHROMA_420,
        Some(FlexibleStrOrU32::Num(n)) => match *n {
            444 | 3 => CHROMA_444,
            422 | 2 => CHROMA_422,
            4 => CHROMA_RGB,
            _ => CHROMA_420,
        },
        Some(FlexibleStrOrU32::Str(s)) => {
            let up = s.trim().to_ascii_uppercase();
            if up.contains("444") || up.contains("4:4:4") {
                CHROMA_444
            } else if up.contains("422") || up.contains("4:2:2") {
                CHROMA_422
            } else if up.contains("RGB") {
                CHROMA_RGB
            } else {
                CHROMA_420
            }
        }
    }
}

fn parse_flexible_transfer(v: Option<&FlexibleStrOrU32>, bit_depth: u32) -> Vec<u32> {
    match v {
        None => {
            if bit_depth >= 10 {
                vec![TRANSFER_BT709_SDR, TRANSFER_ST2084_PQ]
            } else {
                vec![TRANSFER_BT709_SDR]
            }
        }
        Some(FlexibleStrOrU32::Num(n)) => match *n {
            2 => vec![TRANSFER_BT709_SDR, TRANSFER_ST2084_PQ],
            3 => vec![TRANSFER_BT709_SDR, TRANSFER_ARIB_HLG],
            4 => vec![TRANSFER_BT709_SDR, TRANSFER_LINEAR_FP16],
            _ => vec![TRANSFER_BT709_SDR],
        },
        Some(FlexibleStrOrU32::Str(s)) => {
            let up = s.trim().to_ascii_uppercase();
            if up.contains("PQ") || up.contains("2084") || up.contains("HDR10") {
                vec![TRANSFER_BT709_SDR, TRANSFER_ST2084_PQ]
            } else if up.contains("HLG") {
                vec![TRANSFER_BT709_SDR, TRANSFER_ARIB_HLG]
            } else if up.contains("LINEAR") || up.contains("FP16") {
                vec![TRANSFER_BT709_SDR, TRANSFER_LINEAR_FP16]
            } else {
                vec![TRANSFER_BT709_SDR]
            }
        }
    }
}

impl MediaCapabilityCatalog {
    /// Deserializes either native Rust `snake_case` `MediaCapabilityCatalog` JSON OR Android
    /// `VibeMediaCapCatalog.CatalogSnapshot.toJson()` `camelCase` JSON without manual string splitting!
    pub fn from_client_json_flexible(json: &str) -> Result<Self, String> {
        let trimmed = json.trim();
        if trimmed.is_empty() {
            return Err("empty client media capability catalog JSON".to_string());
        }
        let val: serde_json::Value = serde_json::from_str(trimmed)
            .map_err(|e| format!("invalid media catalog JSON: {}", e))?;

        let requested = val.get("experimentRequests").map(|mask| {
            mask.as_u64().and_then(|n| u8::try_from(n).ok())
                .map(crate::performance_options::requests)
                .ok_or_else(|| "experimentRequests must be an integer from 0 through 255".to_string())
        }).transpose()?;
        if val.get("video_profiles").is_some() {
            let mut catalog: Self = serde_json::from_value(val)
                .map_err(|e| format!("native MediaCapabilityCatalog parse error: {}", e))?;
            catalog.extensions.extend(requested);
            return Ok(catalog);
        }

        let named_codec = preferred_codec(&val);
        let snap: AndroidCatalogSnapshotJson = serde_json::from_value(val)
            .map_err(|e| format!("Android camelCase VibeMediaCapCatalog parse error: {}", e))?;

        let global_w = if snap.max_width > 0 { snap.max_width } else { 3840 };
        let global_h = if snap.max_height > 0 { snap.max_height } else { 2160 };
        let global_fps_x100 = if snap.max_fps > 300 {
            snap.max_fps
        } else if snap.max_fps > 0 {
            snap.max_fps * 100
        } else {
            12_000
        };

        let mut profiles = Vec::with_capacity(snap.video_profiles.len());
        let mut slice_codecs = Vec::new();
        let mut has_hdr_profile =
            snap.supports_hdr10_static || snap.display_hdr_max_luminance_nits >= 300.0;

        for (idx, vp) in snap.video_profiles.iter().enumerate() {
            let codec = parse_flexible_codec(&vp.codec);
            let chroma = parse_flexible_chroma(vp.chroma_subsampling.as_ref());
            let transfers = parse_flexible_transfer(vp.color_transfer.as_ref(), vp.bit_depth);
            if transfers.contains(&TRANSFER_ST2084_PQ) || vp.bit_depth >= 10 {
                has_hdr_profile = true;
            }
            let primaries = if transfers.contains(&TRANSFER_ST2084_PQ) {
                vec![PRIMARIES_BT709, PRIMARIES_BT2020]
            } else {
                vec![PRIMARIES_BT709]
            };
            let prof_fps = match vp.max_fps_x100 {
                Some(f) if f > 300 => f,
                Some(f) if f > 0 => f * 100,
                _ => global_fps_x100,
            };
            let rank_bonus = if vp.hardware_accelerated { 0 } else { 50 }
                + if vp.low_latency_feature { 0 } else { 10 };
            let _ = vp.max_bitrate_kbps;
            profiles.push(VideoFormatProfile {
                codec,
                bit_depth: vp.bit_depth.max(8),
                chroma_subsampling: chroma,
                color_transfers: transfers,
                color_primaries: primaries,
                max_width: vp.max_width.unwrap_or(global_w).max(640),
                max_height: vp.max_height.unwrap_or(global_h).max(480),
                max_fps_x100: prof_fps,
                hw_accelerated: vp.hardware_accelerated,
                preference_rank: (idx as u32 + 1) + rank_bonus,
            });
            if !slice_codecs.contains(&codec) {
                slice_codecs.push(codec);
            }
        }

        let slice_caps = if snap.sub_frame_slice_delivery && snap.max_slices_per_frame > 1 {
            slice_codecs
                .into_iter()
                .map(|c| SliceLowLatencyCap {
                    codec: c,
                    max_slices_per_frame: snap.max_slices_per_frame.min(128),
                    sub_frame_delivery: true,
                    per_slice_micro_header: snap.per_slice_micro_header,
                    intra_refresh_wave: true,
                })
                .collect()
        } else {
            Vec::new()
        };

        let mut extensions = Vec::new();
        extensions.extend(requested);
        let preferred = if named_codec == 0 { snap.preferred_desktop_codec } else { named_codec as u8 };
        // Keep an explicit codec preference even when this decoder does not
        // offer any desktop optimizations. This does not grant hardware support.
        if snap.desktop_options != 0 || (1..=3).contains(&preferred) {
            extensions.push(crate::performance_options::offer(snap.desktop_options, preferred));
        }
        if snap.supports_desktop_patches {
            extensions.push(crate::desktop_patch::capability());
        }
        if snap.supports_zero_copy_gpu_upscale {
            extensions.push(CapabilityExtension {
                namespace_uri: EXT_URI_CLIENT_GPU_UPSCALE_GSR.to_string(),
                version: 1,
                critical: false,
                payload: Vec::new(),
            });
        }

        let layouts = if snap.supports_multichannel_spatializer_bed {
            AUDIO_LAYOUT_STEREO_2_0 | AUDIO_LAYOUT_SURROUND_5_1 | AUDIO_LAYOUT_SURROUND_7_1
        } else {
            AUDIO_LAYOUT_STEREO_2_0
        };

        Ok(Self {
            video_profiles: profiles,
            slice_caps,
            dynamic_hdr: Some(DynamicHdrCap {
                hdr10_static_st2086: has_hdr_profile,
                hdr10_plus_st2094_40: snap.supports_hdr10_plus_dynamic
                    || snap.display_hdr_max_luminance_nits >= 400.0,
                dolby_vision_profiles_mask: if snap.supports_dolby_vision_rpu { 1 } else { 0 },
                prefer_out_of_band_sideband: true,
            }),
            npu_motion_assist: None,
            audio: Some(AudioCapabilityCatalog {
                downlink: Some(DownlinkAudioCap {
                    supported_frame_durations_us: vec![2_500, 5_000, 10_000, 20_000],
                    channel_layouts_mask: layouts,
                    spatial_object_metadata_capable: snap.supports_spatial_audio_objects,
                    max_spatial_objects: snap.max_spatial_objects,
                    head_tracking_quat_uplink: snap.supports_spatial_audio_objects,
                }),
                uplink_mic: if snap.supports_duplex_mic_vm {
                    Some(UplinkMicCap {
                        opus_inband_fec: false,
                        supported_sample_rates_hz: vec![16_000],
                        max_channels: 1,
                        client_hw_aec_available: false,
                        client_ns_agc_available: false,
                        requires_host_software_aec_alignment: true,
                    })
                } else if snap.supports_duplex_mic_opus || snap.has_hardware_aec {
                    Some(UplinkMicCap {
                        opus_inband_fec: true,
                        supported_sample_rates_hz: vec![48_000, 24_000, 16_000],
                        max_channels: 1,
                        client_hw_aec_available: snap.has_hardware_aec,
                        client_ns_agc_available: true,
                        requires_host_software_aec_alignment: !snap.has_hardware_aec,
                    })
                } else {
                    None
                },
            }),
            extensions,
            max_ltr_slots: snap.max_ltr_slots.min(MAX_PROTOCOL_LTR_SLOTS),
        })
    }
}
