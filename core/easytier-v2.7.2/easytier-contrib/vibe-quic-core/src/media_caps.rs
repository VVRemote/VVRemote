use prost::Message;
use serde::{Deserialize, Serialize};

pub use crate::media_sideband::{
    MAX_INFLIGHT_VIDEO_AUX_FRAMES, MAX_VIDEO_AUX_SHARDS_PER_FRAME,
    MAX_VIDEO_AUX_UNCOMPRESSED_BYTES, VideoAuxReassembler, VideoAuxShardHeader, VideoSidebandTlv,
    decode_video_sideband_block, encode_video_sideband_block, encoded_video_sideband_block_len,
};

pub const CODEC_H264: u32 = 1;
pub const CODEC_HEVC: u32 = 2;
pub const CODEC_AV1: u32 = 3;
pub const CODEC_VVC_H266: u32 = 4;
pub const CODEC_PYROWAVE: u32 = 5;
pub const CODEC_CUSTOM_EXT: u32 = 255;

pub const CHROMA_420: u32 = 1;
pub const CHROMA_422: u32 = 2;
pub const CHROMA_444: u32 = 3;
pub const CHROMA_RGB: u32 = 4;

pub const TRANSFER_BT709_SDR: u32 = 1;
pub const TRANSFER_ST2084_PQ: u32 = 2;
pub const TRANSFER_ARIB_HLG: u32 = 3;
pub const TRANSFER_LINEAR_FP16: u32 = 4;

pub const PRIMARIES_BT709: u32 = 1;
pub const PRIMARIES_BT2020: u32 = 2;
pub const PRIMARIES_DISPLAY_P3: u32 = 3;

pub const AUDIO_LAYOUT_STEREO_2_0: u32 = 1 << 0;
pub const AUDIO_LAYOUT_SURROUND_5_1: u32 = 1 << 1;
pub const AUDIO_LAYOUT_SURROUND_7_1: u32 = 1 << 2;
pub const AUDIO_LAYOUT_ATMOS_7_1_4: u32 = 1 << 3;

pub const SIDEBAND_TLV_HDR10_PLUS_ST2094_40: u8 = 0x02;
pub const SIDEBAND_TLV_DOLBY_VISION_RPU: u8 = 0x03;
pub const SIDEBAND_TLV_NPU_MV_MANIFEST: u8 = 0x04;

pub const AUX_KIND_MV_16X16_DELTA: u8 = 0x01;
pub const AUX_KIND_MV_8X8_DELTA: u8 = 0x02;
pub const AUX_KIND_QP_MAP: u8 = 0x03;

pub const EXT_URI_CLIENT_GPU_UPSCALE_GSR: &str = "urn:vsp:ext:client-gpu-upscale-gsr:v1";
pub const EXT_URI_AUX_MOTION_VECTORS: &str = "urn:vsp:ext:aux-mv:v1";

pub const DEFAULT_PING_PONG_LTR_SLOTS: u32 = 2;
pub const MAX_PROTOCOL_LTR_SLOTS: u32 = 4;

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct VideoFormatProfile {
    #[prost(uint32, tag = "1")]
    pub codec: u32,
    #[prost(uint32, tag = "2")]
    pub bit_depth: u32,
    #[prost(uint32, tag = "3")]
    pub chroma_subsampling: u32,
    #[prost(uint32, repeated, tag = "4")]
    pub color_transfers: Vec<u32>,
    #[prost(uint32, repeated, tag = "5")]
    pub color_primaries: Vec<u32>,
    #[prost(uint32, tag = "6")]
    pub max_width: u32,
    #[prost(uint32, tag = "7")]
    pub max_height: u32,
    #[prost(uint32, tag = "8")]
    pub max_fps_x100: u32,
    #[prost(bool, tag = "9")]
    pub hw_accelerated: bool,
    #[prost(uint32, tag = "10")]
    pub preference_rank: u32,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct SliceLowLatencyCap {
    #[prost(uint32, tag = "1")]
    pub codec: u32,
    #[prost(uint32, tag = "2")]
    pub max_slices_per_frame: u32,
    #[prost(bool, tag = "3")]
    pub sub_frame_delivery: bool,
    #[prost(bool, tag = "4")]
    pub per_slice_micro_header: bool,
    #[prost(bool, tag = "5")]
    pub intra_refresh_wave: bool,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct DynamicHdrCap {
    #[prost(bool, tag = "1")]
    pub hdr10_static_st2086: bool,
    #[prost(bool, tag = "2")]
    pub hdr10_plus_st2094_40: bool,
    #[prost(uint32, tag = "3")]
    pub dolby_vision_profiles_mask: u32,
    #[prost(bool, tag = "4")]
    pub prefer_out_of_band_sideband: bool,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct NpuMotionAssistCap {
    #[prost(bool, tag = "1")]
    pub mv_grid_16x16: bool,
    #[prost(bool, tag = "2")]
    pub mv_grid_8x8: bool,
    #[prost(bool, tag = "3")]
    pub qp_map_export: bool,
    #[prost(bool, tag = "4")]
    pub quarter_pel_precision: bool,
    #[prost(uint32, tag = "5")]
    pub max_aux_bitrate_kbps: u32,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct DownlinkAudioCap {
    #[prost(uint32, repeated, tag = "1")]
    pub supported_frame_durations_us: Vec<u32>,
    #[prost(uint32, tag = "2")]
    pub channel_layouts_mask: u32,
    #[prost(bool, tag = "3")]
    pub spatial_object_metadata_capable: bool,
    #[prost(uint32, tag = "4")]
    pub max_spatial_objects: u32,
    #[prost(bool, tag = "5")]
    pub head_tracking_quat_uplink: bool,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct UplinkMicCap {
    #[prost(bool, tag = "1")]
    pub opus_inband_fec: bool,
    #[prost(uint32, repeated, tag = "2")]
    pub supported_sample_rates_hz: Vec<u32>,
    #[prost(uint32, tag = "3")]
    pub max_channels: u32,
    #[prost(bool, tag = "4")]
    pub client_hw_aec_available: bool,
    #[prost(bool, tag = "5")]
    pub client_ns_agc_available: bool,
    #[prost(bool, tag = "6")]
    pub requires_host_software_aec_alignment: bool,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct AudioCapabilityCatalog {
    #[prost(message, optional, tag = "1")]
    pub downlink: Option<DownlinkAudioCap>,
    #[prost(message, optional, tag = "2")]
    pub uplink_mic: Option<UplinkMicCap>,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct CapabilityExtension {
    #[prost(string, tag = "1")]
    pub namespace_uri: String,
    #[prost(uint32, tag = "2")]
    pub version: u32,
    #[prost(bool, tag = "3")]
    pub critical: bool,
    #[prost(bytes = "vec", tag = "4")]
    pub payload: Vec<u8>,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct MediaCapabilityCatalog {
    #[prost(message, repeated, tag = "1")]
    pub video_profiles: Vec<VideoFormatProfile>,
    #[prost(message, repeated, tag = "2")]
    pub slice_caps: Vec<SliceLowLatencyCap>,
    #[prost(message, optional, tag = "3")]
    pub dynamic_hdr: Option<DynamicHdrCap>,
    #[prost(message, optional, tag = "4")]
    pub npu_motion_assist: Option<NpuMotionAssistCap>,
    #[prost(message, optional, tag = "5")]
    pub audio: Option<AudioCapabilityCatalog>,
    #[prost(message, repeated, tag = "6")]
    pub extensions: Vec<CapabilityExtension>,
    #[prost(uint32, tag = "7")]
    pub max_ltr_slots: u32,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct NegotiatedVideoFormat {
    #[prost(uint32, tag = "1")]
    pub codec: u32,
    #[prost(uint32, tag = "2")]
    pub bit_depth: u32,
    #[prost(uint32, tag = "3")]
    pub chroma_subsampling: u32,
    #[prost(uint32, tag = "4")]
    pub color_transfer: u32,
    #[prost(uint32, tag = "5")]
    pub color_primaries: u32,
    #[prost(uint32, tag = "6")]
    pub active_slices_per_frame: u32,
    #[prost(bool, tag = "7")]
    pub sub_frame_delivery: bool,
    #[prost(bool, tag = "8")]
    pub hdr10_plus_dynamic_active: bool,
    #[prost(uint32, tag = "9")]
    pub active_dolby_vision_profile: u32,
    #[prost(bool, tag = "10")]
    pub npu_mv_assist_active: bool,
    #[prost(uint32, tag = "11")]
    pub npu_mv_block_size: u32,
    #[prost(uint32, tag = "12")]
    pub active_ltr_slots: u32,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct NegotiatedAudioFormat {
    #[prost(uint32, tag = "1")]
    pub downlink_frame_duration_us: u32,
    #[prost(uint32, tag = "2")]
    pub downlink_channel_layout: u32,
    #[prost(bool, tag = "3")]
    pub spatial_objects_active: bool,
    #[prost(uint32, tag = "4")]
    pub max_spatial_objects: u32,
    #[prost(bool, tag = "5")]
    pub uplink_mic_active: bool,
    #[prost(uint32, tag = "6")]
    pub uplink_sample_rate_hz: u32,
    #[prost(bool, tag = "7")]
    pub client_hw_aec_active: bool,
    #[prost(bool, tag = "8")]
    pub host_software_aec_active: bool,
}

impl MediaCapabilityCatalog {
    pub fn default_desktop_host_catalog() -> Self {
        let mk_vp = |codec, bit_depth, chroma, transfers, primaries, max_w, max_h, rank| {
            VideoFormatProfile {
                codec,
                bit_depth,
                chroma_subsampling: chroma,
                color_transfers: transfers,
                color_primaries: primaries,
                max_width: max_w,
                max_height: max_h,
                max_fps_x100: 24_000,
                hw_accelerated: true,
                preference_rank: rank,
            }
        };
        let hdr_transfers = vec![TRANSFER_BT709_SDR, TRANSFER_ST2084_PQ, TRANSFER_ARIB_HLG];
        let wide_primaries = vec![PRIMARIES_BT709, PRIMARIES_BT2020];
        Self {
            video_profiles: vec![
                mk_vp(
                    CODEC_AV1,
                    10,
                    CHROMA_444,
                    hdr_transfers.clone(),
                    vec![PRIMARIES_BT709, PRIMARIES_BT2020, PRIMARIES_DISPLAY_P3],
                    7680,
                    4320,
                    1,
                ),
                mk_vp(CODEC_AV1, 10, CHROMA_420, hdr_transfers.clone(), wide_primaries.clone(), 7680, 4320, 2),
                mk_vp(CODEC_HEVC, 10, CHROMA_444, hdr_transfers.clone(), wide_primaries.clone(), 7680, 4320, 3),
                mk_vp(CODEC_HEVC, 10, CHROMA_420, hdr_transfers, wide_primaries, 7680, 4320, 4),
                mk_vp(CODEC_HEVC, 8, CHROMA_420, vec![TRANSFER_BT709_SDR], vec![PRIMARIES_BT709], 7680, 4320, 5),
                mk_vp(CODEC_H264, 8, CHROMA_420, vec![TRANSFER_BT709_SDR], vec![PRIMARIES_BT709], 4096, 2160, 10),
            ],
            slice_caps: [CODEC_HEVC, CODEC_AV1]
                .into_iter()
                .map(|codec| SliceLowLatencyCap {
                    codec,
                    max_slices_per_frame: 8,
                    sub_frame_delivery: true,
                    per_slice_micro_header: true,
                    intra_refresh_wave: true,
                })
                .collect(),
            dynamic_hdr: Some(DynamicHdrCap {
                hdr10_static_st2086: true,
                hdr10_plus_st2094_40: true,
                dolby_vision_profiles_mask: 0b1010,
                prefer_out_of_band_sideband: true,
            }),
            npu_motion_assist: None,
            audio: Some(AudioCapabilityCatalog {
                downlink: Some(DownlinkAudioCap {
                    supported_frame_durations_us: vec![2_500, 5_000, 10_000, 20_000],
                    channel_layouts_mask: AUDIO_LAYOUT_STEREO_2_0
                        | AUDIO_LAYOUT_SURROUND_5_1
                        | AUDIO_LAYOUT_SURROUND_7_1,
                    spatial_object_metadata_capable: false,
                    max_spatial_objects: 0,
                    head_tracking_quat_uplink: false,
                }),
                uplink_mic: Some(UplinkMicCap {
                    opus_inband_fec: true,
                    supported_sample_rates_hz: vec![48_000, 24_000, 16_000],
                    max_channels: 2,
                    client_hw_aec_available: false,
                    client_ns_agc_available: false,
                    requires_host_software_aec_alignment: true,
                }),
            }),
            extensions: vec![CapabilityExtension {
                namespace_uri: EXT_URI_CLIENT_GPU_UPSCALE_GSR.to_string(),
                version: 1,
                critical: false,
                payload: Vec::new(),
            }],
            max_ltr_slots: DEFAULT_PING_PONG_LTR_SLOTS,
        }
    }

    pub fn from_host_capabilities(
        supported_codecs_mask: u32,
        hw_codecs_mask: u32,
        hdr10_capable: bool,
        dynamic_hdr_capable: bool,
        max_bit_depth: u8,
        ltr_capable: bool,
        existing: Option<&Self>,
    ) -> Self {
        let base = existing.cloned().unwrap_or_else(Self::default_desktop_host_catalog);
        let eff_codecs = supported_codecs_mask & 0x07;
        let eff_hw = hw_codecs_mask & eff_codecs;
        let has_av1 = (eff_codecs & (1 << (CODEC_AV1 - 1))) != 0;
        let has_hevc = (eff_codecs & (1 << (CODEC_HEVC - 1))) != 0;
        let has_h264 = (eff_codecs & (1 << (CODEC_H264 - 1))) != 0;
        let allow_10bit_hdr = hdr10_capable && max_bit_depth >= 10 && (has_av1 || has_hevc);

        let mk_vp = |codec, bit_depth, chroma, transfers, primaries, max_w, max_h, hw, rank| {
            VideoFormatProfile {
                codec,
                bit_depth,
                chroma_subsampling: chroma,
                color_transfers: transfers,
                color_primaries: primaries,
                max_width: max_w,
                max_height: max_h,
                max_fps_x100: 24_000,
                hw_accelerated: hw,
                preference_rank: rank,
            }
        };
        let hdr_transfers = vec![TRANSFER_BT709_SDR, TRANSFER_ST2084_PQ, TRANSFER_ARIB_HLG];
        let sdr_transfers = vec![TRANSFER_BT709_SDR];
        let wide_primaries = vec![PRIMARIES_BT709, PRIMARIES_BT2020];
        let sdr_primaries = vec![PRIMARIES_BT709];

        let mut video_profiles = Vec::new();
        if has_av1 {
            let hw = (eff_hw & (1 << (CODEC_AV1 - 1))) != 0;
            if allow_10bit_hdr {
                video_profiles.push(mk_vp(
                    CODEC_AV1,
                    10,
                    CHROMA_420,
                    hdr_transfers.clone(),
                    wide_primaries.clone(),
                    7680,
                    4320,
                    hw,
                    2,
                ));
            }
            video_profiles.push(mk_vp(
                CODEC_AV1,
                8,
                CHROMA_420,
                sdr_transfers.clone(),
                sdr_primaries.clone(),
                7680,
                4320,
                hw,
                3,
            ));
        }
        if has_hevc {
            let hw = (eff_hw & (1 << (CODEC_HEVC - 1))) != 0;
            if allow_10bit_hdr {
                video_profiles.push(mk_vp(
                    CODEC_HEVC,
                    10,
                    CHROMA_420,
                    hdr_transfers,
                    wide_primaries,
                    7680,
                    4320,
                    hw,
                    4,
                ));
            }
            video_profiles.push(mk_vp(
                CODEC_HEVC,
                8,
                CHROMA_420,
                sdr_transfers.clone(),
                sdr_primaries.clone(),
                7680,
                4320,
                hw,
                5,
            ));
        }
        if has_h264 {
            let hw = (eff_hw & (1 << (CODEC_H264 - 1))) != 0;
            video_profiles.push(mk_vp(
                CODEC_H264,
                8,
                CHROMA_420,
                sdr_transfers,
                sdr_primaries,
                4096,
                2160,
                hw,
                10,
            ));
        }

        let slice_caps = if ltr_capable {
            [CODEC_HEVC, CODEC_AV1]
                .into_iter()
                .filter(|&codec| (eff_hw & (1 << (codec - 1))) != 0)
                .map(|codec| SliceLowLatencyCap {
                    codec,
                    max_slices_per_frame: 8,
                    sub_frame_delivery: true,
                    per_slice_micro_header: true,
                    intra_refresh_wave: true,
                })
                .collect()
        } else {
            Vec::new()
        };

        let dynamic_hdr = if !allow_10bit_hdr {
            None
        } else if dynamic_hdr_capable {
            Some(DynamicHdrCap {
                hdr10_static_st2086: true,
                hdr10_plus_st2094_40: true,
                dolby_vision_profiles_mask: 0b1010,
                prefer_out_of_band_sideband: true,
            })
        } else {
            Some(DynamicHdrCap {
                hdr10_static_st2086: true,
                hdr10_plus_st2094_40: false,
                dolby_vision_profiles_mask: 0,
                prefer_out_of_band_sideband: false,
            })
        };

        Self {
            video_profiles,
            slice_caps,
            dynamic_hdr,
            npu_motion_assist: base.npu_motion_assist,
            audio: base.audio,
            extensions: base.extensions,
            max_ltr_slots: if ltr_capable { base.max_ltr_slots } else { 0 },
        }
    }

    pub fn from_host_capabilities_fallback(caps: &crate::protocol::HostCapabilities) -> Self {
        if caps.video_codecs_mask == 0x0F && caps.hdr10_capable && caps.ltr_frame_repair_capable {
            return Self::default_desktop_host_catalog();
        }
        let supported = if (caps.video_codecs_mask & 0x07) != 0 {
            caps.video_codecs_mask & 0x07
        } else {
            1 << (CODEC_H264 - 1)
        };
        let hw_mask = supported & ((1 << (CODEC_HEVC - 1)) | (1 << (CODEC_AV1 - 1)));
        Self::from_host_capabilities(
            supported,
            hw_mask,
            caps.hdr10_capable,
            false,
            if caps.hdr10_capable { 10 } else { 8 },
            caps.ltr_frame_repair_capable,
            None,
        )
    }
}

#[allow(clippy::too_many_arguments)]
pub fn negotiate_media_capabilities(
    host: &MediaCapabilityCatalog,
    client_opt: Option<&MediaCapabilityCatalog>,
    req_width: u32,
    req_height: u32,
    req_fps_x100: u32,
    fallback_codec: u32,
    prefer_hdr: bool,
    request_mic_uplink: bool,
) -> (NegotiatedVideoFormat, NegotiatedAudioFormat) {
    let host_ltr = host.max_ltr_slots.min(MAX_PROTOCOL_LTR_SLOTS);
    let Some(client) = client_opt else {
        return (
            NegotiatedVideoFormat {
                codec: fallback_codec.max(CODEC_H264),
                bit_depth: if prefer_hdr { 10 } else { 8 },
                chroma_subsampling: CHROMA_420,
                color_transfer: if prefer_hdr { TRANSFER_ST2084_PQ } else { TRANSFER_BT709_SDR },
                color_primaries: if prefer_hdr { PRIMARIES_BT2020 } else { PRIMARIES_BT709 },
                active_slices_per_frame: 1,
                sub_frame_delivery: false,
                hdr10_plus_dynamic_active: false,
                active_dolby_vision_profile: 0,
                npu_mv_assist_active: false,
                npu_mv_block_size: 0,
                active_ltr_slots: host_ltr.min(DEFAULT_PING_PONG_LTR_SLOTS),
            },
            NegotiatedAudioFormat {
                downlink_frame_duration_us: 5_000,
                downlink_channel_layout: AUDIO_LAYOUT_STEREO_2_0,
                spatial_objects_active: false,
                max_spatial_objects: 0,
                uplink_mic_active: request_mic_uplink,
                uplink_sample_rate_hz: if request_mic_uplink { 48_000 } else { 0 },
                client_hw_aec_active: false,
                host_software_aec_active: request_mic_uplink,
            },
        );
    };

    let active_ltr_slots = host_ltr.min(client.max_ltr_slots.min(MAX_PROTOCOL_LTR_SLOTS));
    let mut sorted_client = client.video_profiles.clone();
    sorted_client.sort_by_key(|p| p.preference_rank);
    let desired_transfer = if prefer_hdr { TRANSFER_ST2084_PQ } else { TRANSFER_BT709_SDR };

    let mut chosen_video: Option<(&VideoFormatProfile, u32, u32)> = None;
    for cp in &sorted_client {
        if cp.max_width < req_width || cp.max_height < req_height || cp.max_fps_x100 < req_fps_x100 {
            continue;
        }
        for hp in &host.video_profiles {
            if hp.codec != cp.codec
                || hp.bit_depth != cp.bit_depth
                || hp.chroma_subsampling != cp.chroma_subsampling
                || hp.max_width < req_width
                || hp.max_height < req_height
                || hp.max_fps_x100 < req_fps_x100
                || (prefer_hdr && cp.bit_depth < 10)
            {
                continue;
            }
            let transfer = if cp.color_transfers.contains(&desired_transfer)
                && hp.color_transfers.contains(&desired_transfer)
            {
                desired_transfer
            } else if cp.color_transfers.contains(&TRANSFER_BT709_SDR) {
                TRANSFER_BT709_SDR
            } else {
                continue;
            };
            let primaries = if transfer == TRANSFER_ST2084_PQ
                && cp.color_primaries.contains(&PRIMARIES_BT2020)
                && hp.color_primaries.contains(&PRIMARIES_BT2020)
            {
                PRIMARIES_BT2020
            } else {
                PRIMARIES_BT709
            };
            chosen_video = Some((cp, transfer, primaries));
            break;
        }
        if chosen_video.is_some() {
            break;
        }
    }

    let (codec, bit_depth, chroma, transfer, primaries) = match chosen_video {
        Some((cp, tr, pr)) => (cp.codec, cp.bit_depth, cp.chroma_subsampling, tr, pr),
        None => (fallback_codec.max(CODEC_H264), 8, CHROMA_420, TRANSFER_BT709_SDR, PRIMARIES_BT709),
    };

    let (active_slices, sub_frame_delivery) = client
        .slice_caps
        .iter()
        .find(|s| s.codec == codec)
        .and_then(|cs| {
            host.slice_caps.iter().find(|hs| hs.codec == codec).map(|hs| {
                let slices = cs.max_slices_per_frame.min(hs.max_slices_per_frame).max(1);
                let sub_frame = cs.sub_frame_delivery
                    && hs.sub_frame_delivery
                    && cs.per_slice_micro_header
                    && hs.per_slice_micro_header
                    && slices > 1;
                (slices, sub_frame)
            })
        })
        .unwrap_or((1, false));

    let (hdr10_plus_active, dv_profile) = if transfer == TRANSFER_ST2084_PQ {
        match (&client.dynamic_hdr, &host.dynamic_hdr) {
            (Some(cd), Some(hd)) => {
                let hdr10p = cd.hdr10_plus_st2094_40 && hd.hdr10_plus_st2094_40;
                let dv_mask = cd.dolby_vision_profiles_mask & hd.dolby_vision_profiles_mask;
                let dv = if (dv_mask & 0b1000) != 0 && codec == CODEC_AV1 {
                    10
                } else if (dv_mask & 0b0010) != 0 {
                    81
                } else {
                    0
                };
                (hdr10p, dv)
            }
            _ => (false, 0),
        }
    } else {
        (false, 0)
    };

    let (npu_mv_active, npu_block_size) = match (&client.npu_motion_assist, &host.npu_motion_assist) {
        (Some(cn), Some(hn)) if cn.mv_grid_8x8 && hn.mv_grid_8x8 => (true, 8),
        (Some(cn), Some(hn)) if cn.mv_grid_16x16 && hn.mv_grid_16x16 => (true, 16),
        _ => (false, 0),
    };

    let mut frame_dur_us = 5_000;
    let mut layout = AUDIO_LAYOUT_STEREO_2_0;
    let mut spatial_active = false;
    let mut max_spatial_objs = 0;
    let mut mic_active = false;
    let mut mic_rate = 0;
    let mut client_hw_aec = false;
    let mut host_sw_aec = false;

    if let (Some(ca), Some(ha)) = (&client.audio, &host.audio) {
        if let (Some(cd), Some(hd)) = (&ca.downlink, &ha.downlink) {
            for &cand in &[2_500u32, 5_000, 10_000, 20_000] {
                if cd.supported_frame_durations_us.contains(&cand)
                    && hd.supported_frame_durations_us.contains(&cand)
                {
                    frame_dur_us = cand;
                    break;
                }
            }
            let common_layouts = cd.channel_layouts_mask & hd.channel_layouts_mask;
            for &cand_l in &[
                AUDIO_LAYOUT_ATMOS_7_1_4,
                AUDIO_LAYOUT_SURROUND_7_1,
                AUDIO_LAYOUT_SURROUND_5_1,
                AUDIO_LAYOUT_STEREO_2_0,
            ] {
                if (common_layouts & cand_l) != 0 {
                    layout = cand_l;
                    break;
                }
            }
            if cd.spatial_object_metadata_capable && hd.spatial_object_metadata_capable {
                spatial_active = true;
                max_spatial_objs = cd.max_spatial_objects.min(hd.max_spatial_objects);
            }
        }
        if request_mic_uplink && let (Some(cu), Some(hu)) = (&ca.uplink_mic, &ha.uplink_mic) {
            mic_active = true;
            mic_rate = [48_000u32, 24_000, 16_000]
                .into_iter()
                .find(|r| cu.supported_sample_rates_hz.contains(r) && hu.supported_sample_rates_hz.contains(r))
                .unwrap_or(48_000);
            if cu.client_hw_aec_available && !cu.requires_host_software_aec_alignment {
                client_hw_aec = true;
            } else {
                host_sw_aec = true;
            }
        }
    }

    (
        NegotiatedVideoFormat {
            codec,
            bit_depth,
            chroma_subsampling: chroma,
            color_transfer: transfer,
            color_primaries: primaries,
            active_slices_per_frame: active_slices,
            sub_frame_delivery,
            hdr10_plus_dynamic_active: hdr10_plus_active,
            active_dolby_vision_profile: dv_profile,
            npu_mv_assist_active: npu_mv_active,
            npu_mv_block_size: npu_block_size,
            active_ltr_slots,
        },
        NegotiatedAudioFormat {
            downlink_frame_duration_us: frame_dur_us,
            downlink_channel_layout: layout,
            spatial_objects_active: spatial_active,
            max_spatial_objects: max_spatial_objs,
            uplink_mic_active: mic_active,
            uplink_sample_rate_hz: mic_rate,
            client_hw_aec_active: client_hw_aec,
            host_software_aec_active: host_sw_aec,
        },
    )
}
