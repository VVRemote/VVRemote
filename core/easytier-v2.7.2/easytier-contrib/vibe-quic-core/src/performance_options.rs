//! Negotiation for independently opt-in streaming experiments. No global
//! protocol switch. Unknown capabilities never enable a new wire format.
use crate::media_caps::{
    CHROMA_420, CODEC_AV1, CODEC_H264, CODEC_HEVC, CapabilityExtension, MediaCapabilityCatalog,
    PRIMARIES_BT709, PRIMARIES_BT2020, TRANSFER_BT709_SDR, TRANSFER_ST2084_PQ, VideoFormatProfile,
};
use crate::protocol::StartSessionRequest;
pub const LOCAL: u32 = 7;
pub const REGIONS: u32 = 1 << 3;
pub const CODEC: u32 = 1 << 4;
pub const MOVES: u32 = 1 << 5;
pub const DETAIL: u32 = 1 << 6;
pub const CENTER: u32 = 1 << 7;
pub const PATCH_MODES: u32 = REGIONS | MOVES | DETAIL;
const URI: &str = "vsp.desktop-options.v1";
pub(crate) const REQUESTS: &str = "vsp.experiment-requests.v1";
pub(crate) const LIVE: u32 = LOCAL | REGIONS | DETAIL;
pub(crate) const RESTART: u32 = 1 << 8;
pub(crate) const HOST_PROBED: u32 = 1 << 15;
pub(crate) const MEDIA_BITS: u64 = (1 << 48) - 1;
const KNOWN: u64 = 1 << 56;
// Session format, outside both experiment masks and the mutable resize fields.
pub(crate) const YUV444: u64 = 1 << 57;

/// Unknown and a successful probe of zero supported options are distinct.
pub(crate) fn capabilities(host: u32) -> Option<u32> {
    (host & !crate::desktop_media::DESKTOP != 0).then_some(host & 255)
}

pub(crate) fn with_capabilities(plan: u64, supported: Option<u32>) -> u64 {
    (plan & MEDIA_BITS) | supported.map_or(0, |bits| KNOWN | (u64::from(bits & 255) << 48))
}

pub(crate) fn valid_capabilities(plan: u64) -> bool {
    if plan & YUV444 != 0 && (plan & 0xffff != u64::from(CODEC_H264) << 8 || plan & KNOWN == 0) {
        return false;
    }
    let meta = plan & !YUV444;
    meta >> 48 == 0 || (meta >> 56 == 1 && (meta & 255) & !(meta >> 48) == 0)
}
pub(crate) fn valid_change(mask: u32) -> bool {
    mask <= 0x1ff
}

/// Codec selection belongs to the controller's format dropdown. Bit 4 is
/// still the wire capability for decoder selection, never a saved opt-out.
/// Preserve the other seven bits and the in-session restart flag verbatim.
pub(crate) fn controller_requests(saved: u32, available: u32) -> u32 {
    (saved & !CODEC) | (available & CODEC)
}

/// The controller resolves per-device and global settings before sending them.
pub(crate) fn requests(mask: u8) -> CapabilityExtension {
    CapabilityExtension {
        namespace_uri: REQUESTS.into(),
        version: 1,
        critical: false,
        payload: vec![mask],
    }
}

pub(crate) fn requested(catalog: Option<&MediaCapabilityCatalog>) -> u32 {
    let Some(catalog) = catalog else {
        return 0;
    };
    let mut choices = catalog
        .extensions
        .iter()
        .filter(|e| e.namespace_uri == REQUESTS);
    match choices.next() {
        None => 0,
        Some(e) if e.version == 1 && e.payload.len() == 1 && choices.next().is_none() => {
            u32::from(e.payload[0])
        }
        Some(_) => 0,
    }
}

pub(crate) fn requested_policy(host: u32, mask: u32) -> u32 {
    // Host bits describe availability only. No local policy can turn on
    // an option the controller did not request.
    (host & 0x70000) | (host & mask & 255)
}

#[cfg(test)]
pub(crate) fn capability(flags: u32) -> CapabilityExtension {
    offer(flags, 0)
}

pub(crate) fn offer(flags: u32, preferred: u8) -> CapabilityExtension {
    CapabilityExtension {
        namespace_uri: URI.to_owned(),
        version: 1,
        critical: false,
        payload: vec![(flags & !LOCAL) as u8, preferred],
    }
}

pub(crate) fn offer_bytes(catalog: Option<&MediaCapabilityCatalog>) -> [u8; 2] {
    catalog
        .and_then(|c| {
            c.extensions
                .iter()
                .find(|ext| ext.namespace_uri == URI && ext.version == 1 && ext.payload.len() == 2)
        })
        .map_or([0, 0], |ext| [ext.payload[0], ext.payload[1]])
}

pub(crate) fn offered(catalog: Option<&MediaCapabilityCatalog>) -> u32 {
    u32::from(offer_bytes(catalog)[0]) & !LOCAL
}

/// 8-bit SDR only. A successful probe is needed on the host and a matching
/// decoder profile on the peer. Manual preferences are honoured within that set.
pub(crate) fn choose_codec(host: u32, req: &StartSessionRequest) -> Option<u32> {
    if host & CODEC == 0 || req.app_id == 0 || req.enable_hdr10 {
        return None;
    }
    let peer = req.client_media_catalog.as_ref()?;
    let [available, preferred] = offer_bytes(Some(peer));
    if u32::from(available) & CODEC == 0 {
        return None;
    }
    let options = (host >> 16) & 7;
    let supports = |c: u32| {
        options & (1 << (c - 1)) != 0
            && peer.video_profiles.iter().any(|p| {
                p.codec == c
                    && p.bit_depth == 8
                    && p.chroma_subsampling == CHROMA_420
                    && p.hw_accelerated
                    && p.max_width >= req.width
                    && p.max_height >= req.height
                    && p.max_fps_x100 >= req.fps_x100
                    && p.color_transfers.contains(&TRANSFER_BT709_SDR)
            })
    };
    if (1..=3).contains(&preferred) {
        return supports(preferred.into()).then_some(preferred.into());
    }
    let cost = u64::from(req.width)
        .saturating_mul(u64::from(req.height))
        .saturating_mul(u64::from(req.fps_x100));
    // Prefer AVC for light loads. At high pixel rates, try hardware AV1
    // before HEVC. The chosen stream format is pinned until the next session.
    let high_load =
        cost >= 1920 * 1080 * 6000 || cost > u64::from(req.target_max_bitrate_kbps) * 1_000_000;
    let priority = if high_load {
        [CODEC_AV1, CODEC_HEVC, CODEC_H264]
    } else {
        [CODEC_H264, CODEC_HEVC, CODEC_AV1]
    };
    priority.into_iter().find(|codec| supports(*codec))
}

pub(crate) fn profile(codec: u32) -> VideoFormatProfile {
    VideoFormatProfile {
        codec,
        bit_depth: 8,
        chroma_subsampling: CHROMA_420,
        color_transfers: vec![TRANSFER_BT709_SDR],
        color_primaries: vec![PRIMARIES_BT709],
        max_width: 8192,
        max_height: 8192,
        max_fps_x100: 24000,
        hw_accelerated: true,
        preference_rank: 1,
    }
}

pub(crate) fn hdr10_profile(codec: u32) -> VideoFormatProfile {
    VideoFormatProfile {
        codec,
        bit_depth: 10,
        chroma_subsampling: CHROMA_420,
        color_transfers: vec![TRANSFER_BT709_SDR, TRANSFER_ST2084_PQ],
        color_primaries: vec![PRIMARIES_BT709, PRIMARIES_BT2020],
        max_width: 8192,
        max_height: 8192,
        max_fps_x100: 24000,
        hw_accelerated: true,
        preference_rank: 1,
    }
}

pub(crate) fn negotiate(host: u32, peer: u32, patches: bool) -> u32 {
    let compatible = if patches { peer & PATCH_MODES } else { 0 };
    host & (LOCAL | compatible)
}

pub(crate) fn center_allowed(policy: u32, peer: u32, req: &StartSessionRequest) -> bool {
    policy & peer & CENTER != 0
        && req.app_id != 0
        && !req.enable_hdr10
        && req.width.max(req.height) >= 1280
        && req.width.min(req.height) >= 720
        && req.width.max(req.height) <= 8192
        && (req.width | req.height) & 1 == 0
}

/// Fixed C/JNI representation. Low byte: chosen features, next byte: codec.
/// Keep logical dimensions exact. The coded size alone cannot distinguish
/// adjacent even resolutions rounded to the same fixed-center margin.
pub(crate) fn plan(flags: u32, codec: u32, w: u32, h: u32) -> u64 {
    u64::from(flags & 255)
        | (u64::from(codec & 255) << 8)
        | (u64::from(w.min(65535)) << 16)
        | (u64::from(h.min(65535)) << 32)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn codec_uses_mutual_hardware_sdr_and_geometry() {
        let policy = CODEC | (7 << 16);
        let mut catalog = MediaCapabilityCatalog::default_desktop_host_catalog();
        catalog.video_profiles = (1..=3).map(profile).collect();
        catalog.extensions = vec![offer(CODEC, 0)];
        let mut req = StartSessionRequest {
            app_id: 1,
            width: 3200,
            height: 2136,
            fps_x100: 14400,
            target_max_bitrate_kbps: 50000,
            client_media_catalog: Some(catalog),
            ..Default::default()
        };
        assert_eq!(choose_codec(policy, &req), Some(CODEC_AV1));
        assert_eq!(choose_codec(policy & !(4 << 16), &req), Some(CODEC_HEVC));
        assert_eq!(choose_codec(0, &req), None);
        req.client_media_catalog.as_mut().unwrap().video_profiles[2].max_fps_x100 = 12000;
        assert_eq!(choose_codec(policy, &req), Some(CODEC_HEVC));
        req.client_media_catalog.as_mut().unwrap().video_profiles[1].hw_accelerated = false;
        assert_eq!(choose_codec(policy, &req), Some(CODEC_H264));
        req.client_media_catalog.as_mut().unwrap().extensions = vec![offer(CODEC, 3)];
        assert_eq!(choose_codec(policy, &req), None);
        req.enable_hdr10 = true;
        assert_eq!(choose_codec(policy, &req), None);
    }
}
