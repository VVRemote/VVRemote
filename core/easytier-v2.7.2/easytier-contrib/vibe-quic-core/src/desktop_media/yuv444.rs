//! The decoder profile describes what is possible. A separate, optional
//! extension is the controller's explicit choice for a fresh desktop stream.
use super::{
    CHROMA_444, CODEC_H264, HostCapabilities, PRIMARIES_BT709, TRANSFER_BT709_SDR, supports,
};
use crate::media_caps::CapabilityExtension;
use crate::performance_options as opt;
use crate::protocol::{ReconfigureSessionResponse, StartSessionRequest, StartSessionResponse};

const URI: &str = "vsp.desktop-yuv444.v1";

pub(crate) fn set_request(catalog: &mut super::MediaCapabilityCatalog, enabled: bool) {
    catalog.extensions.retain(|ext| ext.namespace_uri != URI);
    if enabled {
        catalog.extensions.push(CapabilityExtension {
            namespace_uri: URI.into(),
            version: 1,
            critical: false,
            payload: Vec::new(),
        });
    }
}

fn requested(req: &StartSessionRequest) -> bool {
    let Some(peer) = req.client_media_catalog.as_ref() else {
        return false;
    };
    let mut choices = peer.extensions.iter().filter(|e| e.namespace_uri == URI);
    req.app_id != 0
        && !req.enable_hdr10
        && matches!(opt::offer_bytes(Some(peer))[1], 0 | 1)
        && choices
            .next()
            .is_some_and(|e| e.version == 1 && !e.critical && e.payload.is_empty())
        && choices.next().is_none()
        && supports(
            peer,
            CODEC_H264,
            CHROMA_444,
            req.width,
            req.height,
            req.fps_x100,
        )
}

pub(super) fn available(caps: &HostCapabilities, req: &StartSessionRequest) -> bool {
    caps.video_codecs_mask & 1 != 0
        && requested(req)
        && caps.media_catalog.as_ref().is_some_and(|cat| {
            supports(
                cat,
                CODEC_H264,
                CHROMA_444,
                req.width,
                req.height,
                req.fps_x100,
            )
        })
}

fn negotiated(resp: &StartSessionResponse) -> bool {
    resp.negotiated_video
        .as_ref()
        .is_some_and(|v| v.codec == CODEC_H264 && v.chroma_subsampling == CHROMA_444)
}

pub(crate) fn valid_launch(req: &StartSessionRequest, resp: &StartSessionResponse) -> bool {
    if resp
        .negotiated_video
        .as_ref()
        .is_some_and(|v| v.chroma_subsampling == CHROMA_444 && resp.negotiated_codec != v.codec)
    {
        return false;
    }
    !negotiated(resp)
        || (requested(req)
            && resp.experiment_capabilities.is_some()
            && resp.negotiated_codec == CODEC_H264
            && resp.performance_flags == 0
            && !resp.desktop_patches
            && resp.negotiated_video.as_ref().is_some_and(|v| {
                v.bit_depth == 8
                    && v.color_transfer == TRANSFER_BT709_SDR
                    && v.color_primaries == PRIMARIES_BT709
            }))
}

pub(crate) fn launch_plan(resp: &StartSessionResponse, width: u32, height: u32) -> u64 {
    let plan = opt::plan(resp.performance_flags, resp.negotiated_codec, width, height);
    let plan = opt::with_capabilities(plan, resp.experiment_capabilities);
    if negotiated(resp) {
        plan | opt::YUV444
    } else {
        plan
    }
}

pub(crate) fn valid_resize(plan: u64, resp: &ReconfigureSessionResponse) -> bool {
    let active = resp.active_codec == CODEC_H264 && resp.active_chroma == CHROMA_444;
    active == (plan & opt::YUV444 != 0) && (!active || resp.active_bit_depth == 8)
}
