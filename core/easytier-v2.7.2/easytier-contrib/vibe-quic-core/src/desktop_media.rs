//! Media formats the native desktop capture and encoder pipeline can produce.
//! A controller preference can prioritize a probed format, never create one.

use crate::media_caps::{
    AUDIO_LAYOUT_STEREO_2_0, AudioCapabilityCatalog, CHROMA_420, CHROMA_444, CODEC_AV1, CODEC_H264,
    CODEC_HEVC, DownlinkAudioCap, DynamicHdrCap, MediaCapabilityCatalog, NegotiatedAudioFormat,
    PRIMARIES_BT709, PRIMARIES_BT2020, TRANSFER_BT709_SDR, TRANSFER_ST2084_PQ, UplinkMicCap,
    VideoFormatProfile,
};
use crate::performance_options as opt;
use crate::protocol::{HostCapabilities, ReconfigureSessionRequest, StartSessionRequest};
use crate::server::VibeServerState;
use crate::{ffi_catch, get_server};
use std::ffi::c_int;
use std::sync::atomic::Ordering;

// Host-only discriminator. Never part of a performance plan or wire capability.
// Generic hosts used by the protocol tests can supply their own HDR/LTR catalog.
pub(crate) const DESKTOP: u32 = 1 << 14;
const CODECS: u32 = 7;
// Both native masks use bit 8 relative to the start of the codec bits.
// This probe is independent of the 4:2:0 AVC backend and of experiments.
const AVC_444: u32 = 1 << 8;
const HARDWARE_AVC_444: u32 = AVC_444 << 16;

pub(crate) mod yuv444;

#[cfg(test)]
mod tests_yuv444;

pub(crate) fn catalog(
    hardware: u32,
    software: u32,
    frame_us: u32,
    microphone: bool,
) -> MediaCapabilityCatalog {
    let video_profiles = (CODEC_H264..=CODEC_AV1)
        .filter(|codec| (hardware | software) & (1 << (codec - 1)) != 0)
        .map(|codec| VideoFormatProfile {
            hw_accelerated: hardware & (1 << (codec - 1)) != 0,
            ..opt::profile(codec)
        })
        .collect();
    MediaCapabilityCatalog {
        video_profiles,
        audio: (frame_us != 0 || microphone).then(|| AudioCapabilityCatalog {
            downlink: (frame_us != 0).then(|| DownlinkAudioCap {
                supported_frame_durations_us: vec![frame_us],
                channel_layouts_mask: AUDIO_LAYOUT_STEREO_2_0,
                ..Default::default()
            }),
            uplink_mic: microphone.then(|| UplinkMicCap {
                supported_sample_rates_hz: vec![16_000],
                max_channels: 1,
                requires_host_software_aec_alignment: true,
                ..Default::default()
            }),
        }),
        ..Default::default()
    }
}

/// Atomically replace the probe result, including an explicit empty result.
/// The caller supplies hardware bits in options 16..18, software bits in 0..2.
/// Bit 24 in options / bit 8 in software_codecs adds the AVC 4:4:4 profile.
/// Zero frame duration means no downlink. The microphone is an independent sink.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_set_desktop_media_capabilities(
    handle: u64,
    options: u32,
    software_codecs: u32,
    downlink_frame_us: u32,
    uplink_mic: u8,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(server) = get_server(handle) else {
            return -1;
        };
        if options & !(0x6700ff | HARDWARE_AVC_444) != 0
            || software_codecs & !(CODECS | AVC_444) != 0
            || uplink_mic > 1
            || !matches!(
                downlink_frame_us,
                0 | 2500 | 5000 | 10000 | 20000 | 40000 | 60000
            )
        {
            return -1;
        }
        let hardware = (options >> 16) & CODECS;
        let hdr10 = ((options >> 20) & 6) & hardware;
        let available = hardware | (software_codecs & CODECS);
        let mut media = catalog(
            hardware,
            software_codecs & CODECS,
            downlink_frame_us,
            uplink_mic != 0,
        );
        if options & HARDWARE_AVC_444 != 0 || software_codecs & AVC_444 != 0 {
            if available & 1 == 0 {
                return -1;
            }
            media.video_profiles.push(VideoFormatProfile {
                chroma_subsampling: CHROMA_444,
                hw_accelerated: options & HARDWARE_AVC_444 != 0,
                ..opt::profile(CODEC_H264)
            });
        }
        if hdr10 != 0 {
            for codec in [CODEC_HEVC, CODEC_AV1] {
                if hdr10 & (1 << (codec - 1)) != 0 {
                    media.video_profiles.push(opt::hdr10_profile(codec));
                }
            }
            media.dynamic_hdr = Some(DynamicHdrCap {
                hdr10_static_st2086: true,
                hdr10_plus_st2094_40: false,
                dolby_vision_profiles_mask: 0,
                prefer_out_of_band_sideband: false,
            });
        }
        let options = options & !HARDWARE_AVC_444;
        let options = if available == 0 {
            0
        } else if hardware == 0 {
            options & opt::PATCH_MODES
        } else {
            (options & 0x700ff) | (hdr10 << 20)
        };
        let mut boot = server.state.bootstrap.write().unwrap();
        let caps = &mut boot.capabilities;
        caps.video_codecs_mask = available;
        caps.hdr10_capable = hdr10 != 0;
        caps.ltr_frame_repair_capable = false;
        caps.media_catalog = Some(media);
        for app in &mut boot.apps {
            app.hdr_supported = false;
        }
        server
            .state
            .performance_options
            .store(options | opt::HOST_PROBED | DESKTOP, Ordering::Release);
        if downlink_frame_us == 0 {
            server
                .state
                .active_downlink_frame_us
                .store(0, Ordering::Release);
        }
        drop(boot);
        if uplink_mic == 0
            && let Some(active) = server.state.streaming_client()
        {
            server.state.revoke_mic(&active.pubkey);
        }
        server.publish_desktop_listener();
        0
    })
}

pub(crate) fn supports(
    catalog: &MediaCapabilityCatalog,
    codec: u32,
    chroma: u32,
    width: u32,
    height: u32,
    fps_x100: u32,
) -> bool {
    catalog.video_profiles.iter().any(|p| {
        p.codec == codec
            && p.bit_depth == 8
            && p.chroma_subsampling == chroma
            && p.color_transfers.contains(&TRANSFER_BT709_SDR)
            && p.color_primaries.contains(&PRIMARIES_BT709)
            && p.max_width >= width
            && p.max_height >= height
            && p.max_fps_x100 >= fps_x100
    })
}

pub(crate) fn supports_hdr10(
    catalog: &MediaCapabilityCatalog,
    codec: u32,
    width: u32,
    height: u32,
    fps_x100: u32,
) -> bool {
    catalog.video_profiles.iter().any(|p| {
        p.codec == codec
            && p.bit_depth >= 10
            && p.chroma_subsampling == CHROMA_420
            && p.color_transfers.contains(&TRANSFER_ST2084_PQ)
            && p.color_primaries.contains(&PRIMARIES_BT2020)
            && p.max_width >= width
            && p.max_height >= height
            && p.max_fps_x100 >= fps_x100
    })
}

/// A resize is not an encoder replacement. The native media loop keeps the
/// current codec until a prepared switch can commit at a frame boundary.
pub(crate) fn constrain_resize(
    state: &VibeServerState,
    plan: u64,
    req: &mut ReconfigureSessionRequest,
) -> bool {
    let boot = state.bootstrap.read().unwrap();
    let host = state.performance_options.load(Ordering::Acquire);
    let hdr10_capable = boot.capabilities.hdr10_capable;
    let active_codec = ((plan >> 8) & 255) as u32;
    let chroma = if plan & opt::YUV444 != 0 {
        CHROMA_444
    } else {
        CHROMA_420
    };
    let codec = if host & DESKTOP != 0 {
        let keep = |value, active| if value == 0 { active } else { value };
        let w = keep(req.width, boot.active_width);
        let h = keep(req.height, boot.active_height);
        let fps = keep(req.fps_x100, boot.active_fps_x100);
        let want_hdr10 = hdr10_capable && req.enable_hdr10;
        let permitted = boot
            .capabilities
            .media_catalog
            .as_ref()
            .is_some_and(|cat| {
                supports(cat, active_codec, chroma, w, h, fps)
                    || (want_hdr10
                        && chroma == CHROMA_420
                        && supports_hdr10(cat, active_codec, w, h, fps))
            });
        // The experiment owner takes the offer lock before reading bootstrap.
        drop(boot);
        if !permitted
            || !state.streaming_client().is_some_and(|client| {
                client
                    .experiments
                    .supports_desktop_format(active_codec, chroma, w, h, fps)
            })
        {
            return false;
        }
        if want_hdr10 && active_codec >= CODEC_HEVC {
            req.codec = active_codec;
            req.enable_hdr10 = true;
            req.bit_depth = 10;
            req.chroma_subsampling = CHROMA_420;
            return true;
        }
        active_codec
    } else if plan & u64::from(opt::CODEC) != 0
        || (plan != 0 && host >> 16 != 0 && (!hdr10_capable || !req.enable_hdr10))
    {
        active_codec
    } else if boot.capabilities.video_codecs_mask == 1 << (CODEC_H264 - 1) {
        CODEC_H264
    } else {
        req.enable_hdr10 &= hdr10_capable;
        return true;
    };
    req.codec = codec;
    req.enable_hdr10 = false;
    req.bit_depth = 8;
    req.chroma_subsampling = chroma;
    true
}

/// Only a fresh session may select a new chroma mode. In-session encoder
/// restarts use the original mode, including after a 4:2:0 fallback.
pub(crate) fn launch_format(
    caps: &HostCapabilities,
    policy: u32,
    req: &StartSessionRequest,
) -> Option<(u32, u32, bool)> {
    if yuv444::available(caps, req) {
        return Some((CODEC_H264, CHROMA_444, false));
    }
    choose(caps, policy, req).map(|(codec, accelerated)| (codec, CHROMA_420, accelerated))
}

/// The hardware policy is unchanged. Software codecs can service an explicit
/// preference or a peer without an AVC decoder, but never qualify as hardware.
pub(crate) fn choose(
    caps: &HostCapabilities,
    policy: u32,
    req: &StartSessionRequest,
) -> Option<(u32, bool)> {
    let host = caps.media_catalog.as_ref()?;
    let peer = req.client_media_catalog.as_ref();
    let compatible = |codec: u32| {
        (CODEC_H264..=CODEC_AV1).contains(&codec)
            && caps.video_codecs_mask & (1 << (codec - 1)) != 0
            && supports(host, codec, CHROMA_420, req.width, req.height, req.fps_x100)
            && peer
                .filter(|cat| !cat.video_profiles.is_empty())
                .map_or_else(
                    || codec == CODEC_H264 || codec == req.codec,
                    |cat| supports(cat, codec, CHROMA_420, req.width, req.height, req.fps_x100),
                )
    };
    if req.enable_hdr10 && caps.hdr10_capable {
        let hdr_compatible = |codec: u32| {
            (CODEC_HEVC..=CODEC_AV1).contains(&codec)
                && caps.video_codecs_mask & (1 << (codec - 1)) != 0
                && supports_hdr10(host, codec, req.width, req.height, req.fps_x100)
                && peer.filter(|cat| !cat.video_profiles.is_empty()).map_or_else(
                    || codec == req.codec,
                    |cat| supports_hdr10(cat, codec, req.width, req.height, req.fps_x100),
                )
        };
        let preferred = u32::from(opt::offer_bytes(peer)[1]);
        if let Some(codec) = [req.codec, preferred, CODEC_HEVC, CODEC_AV1]
            .into_iter()
            .find(|codec| hdr_compatible(*codec))
        {
            return Some((codec, true));
        }
    }
    if let Some(codec) = opt::choose_codec(policy, req).filter(|codec| compatible(*codec)) {
        return Some((codec, true));
    }
    let preferred = u32::from(opt::offer_bytes(peer)[1]);
    [preferred, CODEC_H264, CODEC_HEVC, CODEC_AV1]
        .into_iter()
        .find(|codec| compatible(*codec))
        .map(|codec| (codec, false))
}

/// Desktop audio always uses the opened encoder's frame size. In particular
/// the generic 5 ms default cannot re-enable a disabled audio capture path.
pub(crate) fn match_downlink(
    host: &MediaCapabilityCatalog,
    peer: Option<&MediaCapabilityCatalog>,
    audio: &mut NegotiatedAudioFormat,
) {
    let duration = host
        .audio
        .as_ref()
        .and_then(|a| a.downlink.as_ref())
        .and_then(|d| d.supported_frame_durations_us.first())
        .copied()
        .filter(|us| {
            peer.is_none_or(|p| {
                p.audio
                    .as_ref()
                    .and_then(|a| a.downlink.as_ref())
                    .is_some_and(|d| {
                        d.channel_layouts_mask & AUDIO_LAYOUT_STEREO_2_0 != 0
                            && d.supported_frame_durations_us.contains(us)
                    })
            })
        });
    audio.downlink_frame_duration_us = duration.unwrap_or(0);
    audio.downlink_channel_layout = duration.map_or(0, |_| AUDIO_LAYOUT_STEREO_2_0);
}
