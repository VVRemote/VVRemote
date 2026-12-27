//! Single-Source-of-Truth (SSOT) wire, permission, error, and policy constants shared across
//! Rust (`vibe-quic-core` & `vv-remote`), C++23 (`Vibepollo` & `vv-stage-worker`), and
//! TypeScript (`desktop/ui-workspace/src/generated/vspConstants.ts`, auto-exported by `build.rs`).

pub const VSP_PROTOCOL_VERSION_LABEL: &str = "VSP/1 v1.2";
pub const VSP_ALPN_PAIR: &str = "vibe-pair/1";
pub const VSP_ALPN_STREAM: &str = "vibe-stream/1";

pub const VSP_PORT_MIN: u16 = 1024;
pub const EASYTIER_LISTENER_PORT_MAX: u16 = 65534;
pub const VSP_QUIC_PORT_MAX: u16 = 65535;
pub const DEFAULT_EASYTIER_LISTENER_PORT: u16 = 11010;
pub const DEFAULT_VSP_QUIC_PORT: u16 = 47999;
pub const DEFAULT_BASE_STREAM_PORT: u16 = 47989;
pub const DEFAULT_EASYTIER_BOOTSTRAP_PEER: &str =
    include!("../../../core/easytier-v2.7.2/easytier-contrib/vv_mesh_seed.inc");

pub fn is_official_mesh_domain(peer: &str) -> bool {
    let authority = DEFAULT_EASYTIER_BOOTSTRAP_PEER.trim_start_matches("udp://");
    let (domain, _) = authority.rsplit_once(':').unwrap();
    let Some((scheme, rest)) = peer.trim().trim_end_matches('/').split_once("://") else {
        return false;
    };
    if !SUPPORTED_EASYTIER_PIPE_SCHEMES
        .iter()
        .any(|s| scheme.eq_ignore_ascii_case(s))
    {
        return false;
    }
    let auth = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host_port = auth.rsplit_once('@').map_or(auth, |(_, hp)| hp);
    if host_port.is_empty() || host_port.starts_with('[') {
        return false;
    }
    let host = host_port.rsplit_once(':').map_or(host_port, |(h, _)| h);
    host.strip_suffix('.').unwrap_or(host).eq_ignore_ascii_case(domain)
}

pub fn official_mesh_only(peers: &[String]) -> bool {
    let authority = DEFAULT_EASYTIER_BOOTSTRAP_PEER.trim_start_matches("udp://");
    let (domain, service) = authority.rsplit_once(':').unwrap();
    !peers.is_empty() && peers.iter().all(|peer| {
        peer.trim().trim_end_matches('/').split_once("://").is_some_and(|(scheme, rest)| {
            let auth = rest.split(['/', '?', '#']).next().unwrap_or(rest);
            let target = auth.rsplit_once('@').map_or(auth, |(_, hp)| hp);
            let (name, port) = target.rsplit_once(':').unwrap_or((target, service));
            (scheme.eq_ignore_ascii_case("tcp") || scheme.eq_ignore_ascii_case("udp"))
                && port == service
                && name.strip_suffix('.').unwrap_or(name).eq_ignore_ascii_case(domain)
        })
    })
}

pub const WEAK_NET_MIGRATION_PROBE_BYTES: u32 = 376;
pub const MIN_QUIC_1RTT_PROBE_OVERHEAD_BYTES: u32 = 27;
pub const SAFE_DGRAM_STRIPE_CAP_BYTES: u32 = 1120;
pub const VSP_QUIC_CID_LEN: u8 = 8;

pub const VSP_SYNTHETIC_ULA_PREFIX: &str = "fd56:5350:0100::/48";
pub const VSP_SYNTHETIC_OVERLAY_IPV4_CIDR: &str = "198.19.254.0/24";
pub const CLASH_FAKE_IP_CIDR: &str = "198.18.0.0/15";

pub const SUPPORTED_EASYTIER_PIPE_SCHEMES: [&str; 8] = [
    "udp", "tcp", "ws", "wss", "http", "https", "txt", "srv",
];

pub const VIBE_ERR_EINVAL: i32 = -22;
pub const VIBE_ERR_ENOSPC: i32 = -28;
pub const VSP_CONNECT_ERR_SECURITY_PIN_REJECTED: i32 = -403;
pub const VSP_ERR_CONNECTION_TIMED_OUT: i32 = -408;
pub const VSP_CONNECT_ERR_SELF_LOOPBACK: i32 = -409;
pub const VSP_ERR_HOST_DISCONNECTED: i32 = -410;
pub const VSP_ERR_PRIVACY_UNAVAILABLE: i32 = -412;
pub const VSP_ERR_APP_UNAVAILABLE: i32 = -413;
pub const VSP_ERR_DISPLAY_UNAVAILABLE: i32 = -414;

pub const VSP_PERM_PRESENCE: u32 = 0x01;
pub const VSP_PERM_LAUNCH: u32 = 0x02;
pub const VSP_PERM_INPUT: u32 = 0x04;
pub const VSP_PERM_IME: u32 = 0x08;
pub const VSP_PERM_CLIPBOARD: u32 = 0x10;
pub const VSP_PERM_FILE: u32 = 0x20;
pub const VSP_PERM_RESERVED: u32 = 0x40;
pub const VSP_PERM_MIC_UPLINK: u32 = 0x80;
pub const VSP_PERM_TERMINAL: u32 = 0x100;
pub const VSP_PERM_ALL_DEFAULT: u32 = 0x1BF;

pub const VSP_VIDEO_FLAG_KEYFRAME: u8 = 0x01;
pub const VSP_VIDEO_FLAG_END_OF_FRAME: u8 = 0x02;
pub const VSP_VIDEO_FLAG_PARITY_SHARD: u8 = 0x04;
pub const VSP_VIDEO_FLAG_LTR_MARK: u8 = 0x08;
pub const VSP_VIDEO_FLAG_LTR_REPAIR: u8 = 0x10;
pub const VSP_VIDEO_FLAG_INTRA_REFRESH: u8 = 0x20;
pub const VSP_VIDEO_FLAG_HAS_SIDEBAND_EXT: u8 = 0x40;
pub const VSP_VIDEO_FLAG_DESKTOP_IDLE_WAKE: u8 = 0x80;

pub const VSP_MIC_FLAG_CLIENT_HW_AEC_ACTIVE: u8 = 0x01;
pub const VSP_MIC_FLAG_VAD_SPEECH: u8 = 0x02;
pub const VSP_MIC_FLAG_OPUS_INBAND_FEC: u8 = 0x04;
pub const VSP_MIC_FLAG_STEREO: u8 = 0x08;
pub const VSP_MIC_FLAG_CODEC_G711_VM: u8 = 0x10;

pub const VSP_NOTICE_UPDATE_MAX_BITRATE: u32 = 1;
pub const VSP_NOTICE_DESKTOP_IDLE_STATE: u32 = 2;
pub const VSP_NOTICE_RELAY_CIRCUIT_TRIPPED: u32 = 3;
pub const VSP_NOTICE_PATH_MIGRATED: u32 = 4;
pub const VSP_NOTICE_CLIENT_TEARDOWN: u32 = 5;
pub const VSP_NOTICE_PRIVILEGE_DESKTOP_BLOCKED: u32 = 6;
pub const VSP_NOTICE_SET_PRIVACY_CURTAIN: u32 = 7;

pub const DEFAULT_VDD_DISCONNECT_GRACE_SEC: u32 = 300;
pub const VDD_GRACE_MAX_SEC: u32 = 3600;
pub const DEFAULT_TARGET_MAX_BITRATE_KBPS: u32 = 80_000;
pub const MIN_RUNTIME_FLOOR_BITRATE_KBPS: u32 = 4_000;
pub const ABSOLUTE_MIN_BITRATE_FLOOR_KBPS: u32 = 1_500;
pub const HDR_HUD_SDR_WHITE_NITS: u32 = 203;
pub const LOCAL_IPC_MAX_FRAME_BYTES: u32 = 262_144;

/// Renders the deterministic TypeScript SSOT module (`vspConstants.ts`) consumed by `desktop/ui-workspace`.
pub fn render_typescript_ssot_module() -> String {
    let schemes_ts = SUPPORTED_EASYTIER_PIPE_SCHEMES
        .iter()
        .map(|s| format!("'{s}'"))
        .collect::<Vec<_>>()
        .join(", ");

    format!(
        "// AUTO-GENERATED AT COMPILE TIME BY `desktop/src-tauri/build.rs` FROM `ssot_constants.rs`.\n\
         // DO NOT EDIT BY HAND — SINGLE SOURCE OF TRUTH FOR VSP/1 v1.2 WIRE & POLICY CONSTANTS.\n\n\
         export const VSP_PROTOCOL_VERSION_LABEL = '{VSP_PROTOCOL_VERSION_LABEL}' as const;\n\
         export const VSP_ALPN_PAIR = '{VSP_ALPN_PAIR}' as const;\n\
         export const VSP_ALPN_STREAM = '{VSP_ALPN_STREAM}' as const;\n\n\
         export const VSP_PORT_MIN = {VSP_PORT_MIN} as const;\n\
         export const EASYTIER_LISTENER_PORT_MAX = {EASYTIER_LISTENER_PORT_MAX} as const;\n\
         export const VSP_QUIC_PORT_MAX = {VSP_QUIC_PORT_MAX} as const;\n\
         export const DEFAULT_EASYTIER_LISTENER_PORT = {DEFAULT_EASYTIER_LISTENER_PORT} as const;\n\
         export const DEFAULT_VSP_QUIC_PORT = {DEFAULT_VSP_QUIC_PORT} as const;\n\
         export const DEFAULT_BASE_STREAM_PORT = {DEFAULT_BASE_STREAM_PORT} as const;\n\
         export const DEFAULT_EASYTIER_BOOTSTRAP_PEER = '{DEFAULT_EASYTIER_BOOTSTRAP_PEER}' as const;\n\n\
         export const WEAK_NET_MIGRATION_PROBE_BYTES = {WEAK_NET_MIGRATION_PROBE_BYTES} as const;\n\
         export const MIN_QUIC_1RTT_PROBE_OVERHEAD_BYTES = {MIN_QUIC_1RTT_PROBE_OVERHEAD_BYTES} as const;\n\
         export const SAFE_DGRAM_STRIPE_CAP_BYTES = {SAFE_DGRAM_STRIPE_CAP_BYTES} as const;\n\
         export const VSP_QUIC_CID_LEN = {VSP_QUIC_CID_LEN} as const;\n\n\
         export const VSP_SYNTHETIC_ULA_PREFIX = '{VSP_SYNTHETIC_ULA_PREFIX}' as const;\n\
         export const VSP_SYNTHETIC_OVERLAY_IPV4_CIDR = '{VSP_SYNTHETIC_OVERLAY_IPV4_CIDR}' as const;\n\
         export const CLASH_FAKE_IP_CIDR = '{CLASH_FAKE_IP_CIDR}' as const;\n\
         export const SUPPORTED_EASYTIER_PIPE_SCHEMES = [{schemes_ts}] as const;\n\n\
         export const VIBE_ERR_EINVAL = {VIBE_ERR_EINVAL} as const;\n\
         export const VIBE_ERR_ENOSPC = {VIBE_ERR_ENOSPC} as const;\n\
         export const VSP_CONNECT_ERR_SECURITY_PIN_REJECTED = {VSP_CONNECT_ERR_SECURITY_PIN_REJECTED} as const;\n\
         export const VSP_ERR_CONNECTION_TIMED_OUT = {VSP_ERR_CONNECTION_TIMED_OUT} as const;\n\
         export const VSP_CONNECT_ERR_SELF_LOOPBACK = {VSP_CONNECT_ERR_SELF_LOOPBACK} as const;\n\
         export const VSP_ERR_HOST_DISCONNECTED = {VSP_ERR_HOST_DISCONNECTED} as const;\n\n\
         export const VSP_PERM_PRESENCE = 0x{VSP_PERM_PRESENCE:02X} as const;\n\
         export const VSP_PERM_LAUNCH = 0x{VSP_PERM_LAUNCH:02X} as const;\n\
         export const VSP_PERM_INPUT = 0x{VSP_PERM_INPUT:02X} as const;\n\
         export const VSP_PERM_IME = 0x{VSP_PERM_IME:02X} as const;\n\
         export const VSP_PERM_CLIPBOARD = 0x{VSP_PERM_CLIPBOARD:02X} as const;\n\
         export const VSP_PERM_FILE = 0x{VSP_PERM_FILE:02X} as const;\n\
         export const VSP_PERM_RESERVED = 0x{VSP_PERM_RESERVED:02X} as const;\n\
         export const VSP_PERM_MIC_UPLINK = 0x{VSP_PERM_MIC_UPLINK:02X} as const;\n\
         export const VSP_PERM_TERMINAL = 0x{VSP_PERM_TERMINAL:02X} as const;\n\
         export const VSP_PERM_ALL_DEFAULT = 0x{VSP_PERM_ALL_DEFAULT:02X} as const;\n\n\
         export const VSP_VIDEO_FLAG_KEYFRAME = 0x{VSP_VIDEO_FLAG_KEYFRAME:02X} as const;\n\
         export const VSP_VIDEO_FLAG_END_OF_FRAME = 0x{VSP_VIDEO_FLAG_END_OF_FRAME:02X} as const;\n\
         export const VSP_VIDEO_FLAG_PARITY_SHARD = 0x{VSP_VIDEO_FLAG_PARITY_SHARD:02X} as const;\n\
         export const VSP_VIDEO_FLAG_LTR_MARK = 0x{VSP_VIDEO_FLAG_LTR_MARK:02X} as const;\n\
         export const VSP_VIDEO_FLAG_LTR_REPAIR = 0x{VSP_VIDEO_FLAG_LTR_REPAIR:02X} as const;\n\
         export const VSP_VIDEO_FLAG_INTRA_REFRESH = 0x{VSP_VIDEO_FLAG_INTRA_REFRESH:02X} as const;\n\
         export const VSP_VIDEO_FLAG_HAS_SIDEBAND_EXT = 0x{VSP_VIDEO_FLAG_HAS_SIDEBAND_EXT:02X} as const;\n\
         export const VSP_VIDEO_FLAG_DESKTOP_IDLE_WAKE = 0x{VSP_VIDEO_FLAG_DESKTOP_IDLE_WAKE:02X} as const;\n\n\
         export const VSP_MIC_FLAG_CLIENT_HW_AEC_ACTIVE = 0x{VSP_MIC_FLAG_CLIENT_HW_AEC_ACTIVE:02X} as const;\n\
         export const VSP_MIC_FLAG_VAD_SPEECH = 0x{VSP_MIC_FLAG_VAD_SPEECH:02X} as const;\n\
         export const VSP_MIC_FLAG_OPUS_INBAND_FEC = 0x{VSP_MIC_FLAG_OPUS_INBAND_FEC:02X} as const;\n\
         export const VSP_MIC_FLAG_STEREO = 0x{VSP_MIC_FLAG_STEREO:02X} as const;\n\
         export const VSP_MIC_FLAG_CODEC_G711_VM = 0x{VSP_MIC_FLAG_CODEC_G711_VM:02X} as const;\n\n\
         export const VSP_NOTICE_UPDATE_MAX_BITRATE = {VSP_NOTICE_UPDATE_MAX_BITRATE} as const;\n\
         export const VSP_NOTICE_DESKTOP_IDLE_STATE = {VSP_NOTICE_DESKTOP_IDLE_STATE} as const;\n\
         export const VSP_NOTICE_RELAY_CIRCUIT_TRIPPED = {VSP_NOTICE_RELAY_CIRCUIT_TRIPPED} as const;\n\
         export const VSP_NOTICE_PATH_MIGRATED = {VSP_NOTICE_PATH_MIGRATED} as const;\n\
         export const VSP_NOTICE_CLIENT_TEARDOWN = {VSP_NOTICE_CLIENT_TEARDOWN} as const;\n\
         export const VSP_NOTICE_PRIVILEGE_DESKTOP_BLOCKED = {VSP_NOTICE_PRIVILEGE_DESKTOP_BLOCKED} as const;\n\
         export const VSP_NOTICE_SET_PRIVACY_CURTAIN = {VSP_NOTICE_SET_PRIVACY_CURTAIN} as const;\n\n\
         export const DEFAULT_VDD_DISCONNECT_GRACE_SEC = {DEFAULT_VDD_DISCONNECT_GRACE_SEC} as const;\n\
         export const VDD_GRACE_MAX_SEC = {VDD_GRACE_MAX_SEC} as const;\n\
         export const DEFAULT_TARGET_MAX_BITRATE_KBPS = {DEFAULT_TARGET_MAX_BITRATE_KBPS} as const;\n\
         export const MIN_RUNTIME_FLOOR_BITRATE_KBPS = {MIN_RUNTIME_FLOOR_BITRATE_KBPS} as const;\n\
         export const ABSOLUTE_MIN_BITRATE_FLOOR_KBPS = {ABSOLUTE_MIN_BITRATE_FLOOR_KBPS} as const;\n\
         export const HDR_HUD_SDR_WHITE_NITS = {HDR_HUD_SDR_WHITE_NITS} as const;\n\
         export const LOCAL_IPC_MAX_FRAME_BYTES = {LOCAL_IPC_MAX_FRAME_BYTES} as const;\n"
    )
}

#[cfg(test)]
mod mesh_tests {
    use super::*;

    #[test]
    fn official_addresses_require_a_matching_authority_and_protocol() {
        let tcp = DEFAULT_EASYTIER_BOOTSTRAP_PEER.replacen("udp://", "tcp://", 1);
        assert!(official_mesh_only(&[DEFAULT_EASYTIER_BOOTSTRAP_PEER.into(),tcp.clone()]));
        assert!(!official_mesh_only(&[tcp.clone(), "udp://private.example:11010".into()]));
        assert!(official_mesh_only(&[tcp.replace(":11010", ".:11010")]));
        assert!(!official_mesh_only(&[format!("{tcp}1")]));
        assert!(!official_mesh_only(&[]));
    }
}
