// AUTO-GENERATED AT COMPILE TIME BY `desktop/src-tauri/build.rs` FROM `ssot_constants.rs`.
// DO NOT EDIT BY HAND — SINGLE SOURCE OF TRUTH FOR VSP/1 v1.2 WIRE & POLICY CONSTANTS.

export const VSP_PROTOCOL_VERSION_LABEL = 'VSP/1 v1.2' as const;
export const VSP_ALPN_PAIR = 'vibe-pair/1' as const;
export const VSP_ALPN_STREAM = 'vibe-stream/1' as const;

export const VSP_PORT_MIN = 1024 as const;
export const EASYTIER_LISTENER_PORT_MAX = 65534 as const;
export const VSP_QUIC_PORT_MAX = 65535 as const;
export const DEFAULT_EASYTIER_LISTENER_PORT = 11010 as const;
export const DEFAULT_VSP_QUIC_PORT = 47999 as const;
export const DEFAULT_BASE_STREAM_PORT = 47989 as const;
export const DEFAULT_EASYTIER_BOOTSTRAP_PEER = 'udp://mesh.goallout.cc:11010' as const;

export const WEAK_NET_MIGRATION_PROBE_BYTES = 376 as const;
export const MIN_QUIC_1RTT_PROBE_OVERHEAD_BYTES = 27 as const;
export const SAFE_DGRAM_STRIPE_CAP_BYTES = 1120 as const;
export const VSP_QUIC_CID_LEN = 8 as const;

export const VSP_SYNTHETIC_ULA_PREFIX = 'fd56:5350:0100::/48' as const;
export const VSP_SYNTHETIC_OVERLAY_IPV4_CIDR = '198.19.254.0/24' as const;
export const CLASH_FAKE_IP_CIDR = '198.18.0.0/15' as const;
export const SUPPORTED_EASYTIER_PIPE_SCHEMES = ['udp', 'tcp', 'ws', 'wss', 'http', 'https', 'txt', 'srv'] as const;

export const VIBE_ERR_EINVAL = -22 as const;
export const VIBE_ERR_ENOSPC = -28 as const;
export const VSP_CONNECT_ERR_SECURITY_PIN_REJECTED = -403 as const;
export const VSP_ERR_CONNECTION_TIMED_OUT = -408 as const;
export const VSP_CONNECT_ERR_SELF_LOOPBACK = -409 as const;
export const VSP_ERR_HOST_DISCONNECTED = -410 as const;

export const VSP_PERM_PRESENCE = 0x01 as const;
export const VSP_PERM_LAUNCH = 0x02 as const;
export const VSP_PERM_INPUT = 0x04 as const;
export const VSP_PERM_IME = 0x08 as const;
export const VSP_PERM_CLIPBOARD = 0x10 as const;
export const VSP_PERM_FILE = 0x20 as const;
export const VSP_PERM_RESERVED = 0x40 as const;
export const VSP_PERM_MIC_UPLINK = 0x80 as const;
export const VSP_PERM_TERMINAL = 0x100 as const;
export const VSP_PERM_ALL_DEFAULT = 0x1BF as const;

export const VSP_VIDEO_FLAG_KEYFRAME = 0x01 as const;
export const VSP_VIDEO_FLAG_END_OF_FRAME = 0x02 as const;
export const VSP_VIDEO_FLAG_PARITY_SHARD = 0x04 as const;
export const VSP_VIDEO_FLAG_LTR_MARK = 0x08 as const;
export const VSP_VIDEO_FLAG_LTR_REPAIR = 0x10 as const;
export const VSP_VIDEO_FLAG_INTRA_REFRESH = 0x20 as const;
export const VSP_VIDEO_FLAG_HAS_SIDEBAND_EXT = 0x40 as const;
export const VSP_VIDEO_FLAG_DESKTOP_IDLE_WAKE = 0x80 as const;

export const VSP_MIC_FLAG_CLIENT_HW_AEC_ACTIVE = 0x01 as const;
export const VSP_MIC_FLAG_VAD_SPEECH = 0x02 as const;
export const VSP_MIC_FLAG_OPUS_INBAND_FEC = 0x04 as const;
export const VSP_MIC_FLAG_STEREO = 0x08 as const;
export const VSP_MIC_FLAG_CODEC_G711_VM = 0x10 as const;

export const VSP_NOTICE_UPDATE_MAX_BITRATE = 1 as const;
export const VSP_NOTICE_DESKTOP_IDLE_STATE = 2 as const;
export const VSP_NOTICE_RELAY_CIRCUIT_TRIPPED = 3 as const;
export const VSP_NOTICE_PATH_MIGRATED = 4 as const;
export const VSP_NOTICE_CLIENT_TEARDOWN = 5 as const;
export const VSP_NOTICE_PRIVILEGE_DESKTOP_BLOCKED = 6 as const;
export const VSP_NOTICE_SET_PRIVACY_CURTAIN = 7 as const;

export const DEFAULT_VDD_DISCONNECT_GRACE_SEC = 300 as const;
export const VDD_GRACE_MAX_SEC = 3600 as const;
export const DEFAULT_TARGET_MAX_BITRATE_KBPS = 80000 as const;
export const MIN_RUNTIME_FLOOR_BITRATE_KBPS = 4000 as const;
export const ABSOLUTE_MIN_BITRATE_FLOOR_KBPS = 1500 as const;
export const HDR_HUD_SDR_WHITE_NITS = 203 as const;
export const LOCAL_IPC_MAX_FRAME_BYTES = 262144 as const;
