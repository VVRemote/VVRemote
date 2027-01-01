//! VSP/1 v1.2 Control-Stream Wire Protocol, Fine-Grained Ed25519 Capability Permissions,
//! Datagram Tags (`0x01..0x09`), Session Control Notices (`NOTICE_SET_PRIVACY_CURTAIN = 7`),
//! and Fail-Closed Connection Error Taxonomy (`VibeError`, `-403` Pin Reject, `-409` Self-Loopback).

use std::fmt;

use bytes::{BufMut, Bytes, BytesMut};
use prost::Message;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub use crate::media_caps::{
    MAX_VIDEO_AUX_SHARDS_PER_FRAME, MAX_VIDEO_AUX_UNCOMPRESSED_BYTES,
};
use crate::media_caps::{MediaCapabilityCatalog, NegotiatedAudioFormat, NegotiatedVideoFormat};
pub use crate::protocol_dgram::{
    AudioFrameHeader, CONTROLLER_ID_KEYBOARD_MOUSE, DecodedVideoShard,
    ERR_VIDEO_STREAM_DEADLINE_EXPIRED, ERR_VIDEO_STREAM_OVERSIZED, ERR_VIDEO_STREAM_STALE_EPOCH,
    ERR_VIDEO_STREAM_SUPERSEDED, InputEdgeEvent, InputSnapshotPacket, KEY_EDGE_EXTENDED_E0,
    KEY_EDGE_PAUSE_E1, KEY_EDGE_VK_MASK, MAX_DGRAM_DATA_SHARDS, MAX_DGRAM_PARITY_SHARDS,
    MAX_DPLPMTUD_DGRAM_FEC_ENVELOPE_BYTES, MAX_DPLPMTUD_DGRAM_STRIPE_CAP,
    MAX_STREAM_SIDEBAND_BYTES, MAX_STREAM_VIDEO_FRAME_BYTES, MIC_FLAG_CLIENT_HW_AEC_ACTIVE,
    MIC_FLAG_CODEC_G711_VM, MIC_FLAG_OPUS_INBAND_FEC, MIC_FLAG_STEREO, MIC_FLAG_VAD_SPEECH,
    MIN_DGRAM_STRIPE_CAP, POINTER_HAS_WHEEL_RX_RY, POINTER_MODE_ABSOLUTE, PacketArrivalSample,
    RollingKeyEdgeRing, SAFE_DGRAM_STRIPE_CAP, TrackDecodeFeedbackBlock, TransportFeedbackPacket,
    VK_PAUSE, VK_RSHIFT, VM_MULAW_UPLINK_PACKET_BYTES, VSP_UNI_VIDEO_MAGIC, VideoShardHeader,
    VideoStreamFrameHeader,
    compute_dynamic_dgram_stripe_cap, is_vm_mulaw_uplink_packet,
};

pub const ALPN_VIBE_PAIR: &[u8] = b"vibe-pair/1";
pub const ALPN_VIBE_STREAM: &[u8] = b"vibe-stream/1";
/// One authenticated bootstrap query, without acquiring stream ownership.
pub const ALPN_VIBE_STATUS: &[u8] = b"vibe-status/1";
/// Explicit paired clipboard transfers from the workbench must not seize a video session.
pub const ALPN_VIBE_CLIPBOARD: &[u8] = b"vibe-clipboard/1";
/// Non-evicting paired file & folder browser and resumable transfer channel.
pub const ALPN_VIBE_FILE: &[u8] = b"vibe-file/1";
/// Non-evicting paired interactive remote terminal (PTY / ConPTY) channel.
pub const ALPN_VIBE_TERMINAL: &[u8] = b"vibe-terminal/1";

pub const MAX_CONTROL_FRAME_BYTES: usize = 4 * 1024 * 1024;
const CONTROL_READ_CHUNK_BYTES: usize = 16 * 1024;

/// Fail-closed mTLS Ed25519 pin/certificate rejection sentinel (`-403`).
pub const CONNECT_ERR_SECURITY_PIN_REJECTED: i64 = -403;
/// Fail-closed self-loopback anti-avalanche rejection sentinel (`-409`, QUIC close `409`).
pub const CONNECT_ERR_SELF_LOOPBACK: i64 = -409;
pub const QUIC_CLOSE_SELF_LOOPBACK: u32 = 409;
/// Terminal host-initiated session disconnect (`410` on wire, `-410` across FFI).
pub const QUIC_CLOSE_HOST_DISCONNECTED: u32 = 410;
pub const VSP_ERR_HOST_DISCONNECTED: i32 = -410;
/// Only an authenticated, explicit installer handoff signals maintenance.
pub const QUIC_CLOSE_HOST_UPDATING: u32 = 411;
pub const VSP_ERR_HOST_UPDATING: i32 = -411;
pub const VSP_ERR_PRIVACY_UNAVAILABLE: i32 = -412;
pub const VSP_ERR_APP_UNAVAILABLE: i32 = -413;
/// The display owner failed after accepting a session. This is not a transient link loss.
pub const QUIC_CLOSE_DISPLAY_UNAVAILABLE: u32 = 414;
pub const VSP_ERR_DISPLAY_UNAVAILABLE: i32 = -414;
pub(crate) const PRIVACY_UNAVAILABLE: &str = "host cannot provide the requested privacy mode";

/// Structured protocol & security error taxonomy across `VibeQuicClient` and `VibeQuicServer`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VibeError {
    /// Server or client Ed25519 certificate pin mismatch or unauthorized device (`-403`).
    SecurityPinRejected(String),
    /// `client_ed25519_pubkey == server_ed25519_pubkey` mirror-capture avalanche guard (`-409`).
    SelfLoopbackForbidden,
    /// Invalid parameter or wire frame bound violation.
    InvalidArgument(String),
    /// Underlying QUIC / socket transport failure.
    Transport(String),
}

impl fmt::Display for VibeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SecurityPinRejected(msg) => write!(f, "security-pin-rejected (403): {}", msg),
            Self::SelfLoopbackForbidden => {
                write!(f, "self-loopback-forbidden (409): client_ed25519 == server_ed25519")
            }
            Self::InvalidArgument(msg) => write!(f, "invalid-argument: {}", msg),
            Self::Transport(msg) => write!(f, "transport-error: {}", msg),
        }
    }
}

impl std::error::Error for VibeError {}

// Fine-Grained Ed25519 Capability Permission Bits
pub const PERM_PRESENCE: u32 = 1 << 0;
pub const PERM_LAUNCH: u32 = 1 << 1;
pub const PERM_INPUT: u32 = 1 << 2;
pub const PERM_IME: u32 = 1 << 3;
pub const PERM_CLIPBOARD: u32 = 1 << 4;
pub const PERM_FILE: u32 = 1 << 5;
/// Retired permission bit. Never grant capabilities through it or reuse its wire value.
pub const PERM_RESERVED: u32 = 1 << 6;
pub const PERM_MIC_UPLINK: u32 = 1 << 7;
pub const PERM_TERMINAL: u32 = 1 << 8;
pub const PERM_ALL_DEFAULT: u32 = PERM_PRESENCE
    | PERM_LAUNCH
    | PERM_INPUT
    | PERM_IME
    | PERM_CLIPBOARD
    | PERM_FILE
    | PERM_MIC_UPLINK
    | PERM_TERMINAL;

// Control Stream Frame Types (4-byte header: [u8 frame_type][u24_be payload_len][prost_payload])
pub const FRAME_PAIR_REQUEST: u8 = 0x01;
pub const FRAME_PAIR_CHALLENGE: u8 = 0x02;
pub const FRAME_PAIR_CONFIRM: u8 = 0x03;
pub const FRAME_PAIR_COMPLETE: u8 = 0x04;

pub const FRAME_BOOTSTRAP_REQUEST: u8 = 0x10;
pub const FRAME_BOOTSTRAP_RESPONSE: u8 = 0x11;
pub const FRAME_START_SESSION_REQUEST: u8 = 0x12;
pub const FRAME_START_SESSION_RESPONSE: u8 = 0x13;
pub const FRAME_SESSION_CONTROL: u8 = 0x14;
/// Canonical control-stream notice tag alias (`SessionControlNotice`).
pub const CTRL_TAG_NOTICE: u8 = FRAME_SESSION_CONTROL;
pub const FRAME_RECONFIGURE_SESSION_REQUEST: u8 = 0x15;
pub const FRAME_RECONFIGURE_SESSION_RESPONSE: u8 = 0x16;
pub const FRAME_PRESENCE_PUSH_EVENT: u8 = 0x17;
pub const FRAME_SET_OBSERVABILITY_CONFIG: u8 = 0x18;
pub const FRAME_SET_OBSERVABILITY_RESPONSE: u8 = 0x19;
pub const FRAME_INPUT_KEY_SYNC: u8 = 0x1A;
pub const FRAME_SET_RELAY_POLICY: u8 = 0x1B;
pub const FRAME_SET_RELAY_POLICY_RESPONSE: u8 = 0x1C;
/// Display DPI is a property of a live monitor. It never changes the video epoch.
pub const FRAME_DISPLAY_SCALE_REQUEST: u8 = 0x1D;
pub const FRAME_DISPLAY_SCALE_RESPONSE: u8 = 0x1E;
pub const FRAME_EXPERIMENT_REQUEST: u8 = 0x1F;
pub const FRAME_EXPERIMENT_RESPONSE: u8 = 0x20;
pub const FRAME_CURSOR_MODE: u8 = 0x21;
pub const FRAME_CURSOR_MODE_RESPONSE: u8 = 0x22;
pub const FRAME_PRIVACY_SCREEN_MODE: u8 = 0x23;
pub const FRAME_PRIVACY_SCREEN_MODE_RESPONSE: u8 = 0x24;
pub const FRAME_AUDIO_OUTPUT_MODE: u8 = 0x25;
pub const FRAME_AUDIO_OUTPUT_MODE_RESPONSE: u8 = 0x26;
pub const FRAME_P2P_RENDEZVOUS_REQUEST: u8 = 0x27;
pub const FRAME_P2P_RENDEZVOUS_RESPONSE: u8 = 0x28;
pub const FRAME_NETWORK_SAMPLE: u8 = 0x29;
pub const FRAME_NETWORK_SAMPLE_REPLY: u8 = 0x2A;

pub const DISPLAY_MODE_STRETCH_BIT: u32 = 0x100;
pub const DISPLAY_MODE_PRIVACY_SCREEN_BIT: u32 = 0x200;
pub const PRIVACY_OPTIONS_EXT_URI: &str = "vsp.privacy-screen.v1";
pub const AUDIO_OUTPUT_EXT_URI: &str = "vsp.audio-output.v1";

pub const AUDIO_OUTPUT_CONTROLLER: u32 = 0;
pub const AUDIO_OUTPUT_HOST: u32 = 1;
pub const AUDIO_OUTPUT_BOTH: u32 = 2;

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct CursorRenderMode {
    #[prost(bool, tag = "1")]
    pub local: bool,
    #[prost(bool, tag = "2")]
    pub applied: bool,
}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct PrivacyScreenMode {
    #[prost(bool, tag = "1")]
    pub enabled: bool,
    #[prost(bool, tag = "2")]
    pub restore_curtain: bool,
    #[prost(bool, tag = "3")]
    pub applied: bool,
    /// Optional session binding on requests, echoed by hosts supporting state reports.
    #[prost(uint64, tag = "4")]
    pub session: u64,
    /// Host ordering shared with the asynchronous window visibility reports.
    #[prost(uint64, tag = "5")]
    pub revision: u64,
}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct AudioOutputModeMessage {
    #[prost(uint32, tag = "1")]
    pub mode: u32,
    #[prost(bool, tag = "2")]
    pub applied: bool,
    #[prost(uint32, tag = "3")]
    pub effective_mode: u32,
}

// RFC 9221 Unreliable Datagram 1-Byte Channel Dispatcher Tags
pub const DGRAM_VIDEO_SHARD: u8 = 0x01;
pub const DGRAM_AUDIO_FRAME: u8 = 0x02;
pub const DGRAM_INPUT_SNAPSHOT: u8 = 0x03;
pub const DGRAM_TRANSPORT_FEEDBACK: u8 = 0x04;
pub const DGRAM_AUDIO_UPLINK_MIC: u8 = 0x05;
pub const DGRAM_VIDEO_AUX_SHARD: u8 = 0x06;
pub const DGRAM_TIMING_PROBE: u8 = 0x08;
/// 1-RTT AEAD-authenticated path-migration probe recharging RFC 9000 `3x` anti-amplification budget.
pub const DGRAM_PATH_MIGRATION_PROBE: u8 = 0x09;
/// Receiver queued the latest cumulative desktop update for presentation.
pub const DGRAM_DESKTOP_PRESENTED: u8 = 0x0a;
pub const DGRAM_GAMEPAD_MOTION: u8 = 0x0b;
pub const DGRAM_GAMEPAD_RUMBLE: u8 = 0x0c;

// VideoShardHeader.flags bitmask
pub const VIDEO_FLAG_KEYFRAME: u8 = 0x01;
pub const VIDEO_FLAG_END_OF_FRAME: u8 = 0x02;
pub const VIDEO_FLAG_PARITY_SHARD: u8 = 0x04;
pub const VIDEO_FLAG_LTR_MARK: u8 = 0x08;
pub const VIDEO_FLAG_LTR_REPAIR: u8 = 0x10;
pub const VIDEO_FLAG_INTRA_REFRESH: u8 = 0x20;
pub const VIDEO_FLAG_HAS_SIDEBAND_EXT: u8 = 0x40;
pub const VIDEO_FLAG_DESKTOP_IDLE_WAKE: u8 = 0x80;

// 3-Tier Decoder Hardware Refresh Tiers returned by ReconfigureSessionResponse
pub const RECONFIG_TIER_PARAM_ONLY_PFRAME: u32 = 1;
pub const RECONFIG_TIER_ADAPTIVE_CSD_IDR: u32 = 2;
pub const RECONFIG_TIER_SURFACE_CODEC_REINIT: u32 = 3;

// SessionControlNotice.kind constants
pub const NOTICE_UPDATE_MAX_BITRATE: u32 = 1;
pub const NOTICE_DESKTOP_IDLE_STATE: u32 = 2;
pub const NOTICE_RELAY_CIRCUIT_TRIPPED: u32 = 3;
pub const NOTICE_PATH_MIGRATED: u32 = 4;
pub const NOTICE_CLIENT_TEARDOWN: u32 = 5;
pub const NOTICE_PRIVILEGE_DESKTOP_BLOCKED: u32 = 6;
/// Live Quick-Sidebar toggle for Windows host `WDA_EXCLUDEFROMCAPTURE` / black privacy curtain (`extra_payload = [0|1]`).
pub const NOTICE_SET_PRIVACY_CURTAIN: u32 = 7;
pub const NOTICE_HOST_FILE_OFFER: u32 = 8;
pub const NOTICE_HOST_PRIVACY_STATE: u32 = 9;
/// Host to client only. extra_payload is the revoked media session ID (u64 LE).
pub const NOTICE_HOST_MIC_STOPPED: u32 = 10;
pub const NOTICE_HOST_GAMEPAD_CAPABILITIES: u32 = 11;
/// Session-scoped display readiness, independent of privacy and permissions.
pub const NOTICE_HOST_DISPLAY_WAIT: u32 = 12;
/// Host to client only. A usable virtual desktop does not match the requested size.
pub const NOTICE_HOST_DISPLAY_MISMATCH: u32 = 13;

pub const PRIV_BLOCK_WINLOGON_SECURE_DESKTOP: u8 = 1;
pub const PRIV_BLOCK_UIPI_ELEVATED_FOREGROUND: u8 = 2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivilegeDesktopBlockedPayload {
    pub block_kind: u8,
    pub helper_broker_active: bool,
    pub desktop_label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathMigratedNoticePayload {
    pub generation: u64,
    pub is_metered_relay: bool,
    pub ceiling_kbps: u32,
    #[serde(default)]
    pub rtt_hint_us: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct PairRequest {
    #[prost(string, tag = "1")]
    pub device_uuid: String,
    #[prost(string, tag = "2")]
    pub device_name: String,
    #[prost(bytes = "vec", tag = "3")]
    pub client_nonce: Vec<u8>,
    #[prost(bytes = "vec", tag = "4")]
    pub ed25519_pubkey: Vec<u8>,
    #[prost(uint32, tag = "5")]
    pub requested_permissions: u32,
    #[prost(bool, tag = "6")]
    pub use_enrollment_token: bool,
    #[prost(bool, tag = "7")]
    pub wait_for_host_pin: bool,
}

#[derive(Clone, PartialEq, Message)]
pub struct PairChallenge {
    #[prost(string, tag = "1")]
    pub server_uuid: String,
    #[prost(string, tag = "2")]
    pub host_name: String,
    #[prost(bytes = "vec", tag = "3")]
    pub server_nonce: Vec<u8>,
    #[prost(bytes = "vec", tag = "4")]
    pub server_ed25519_pubkey: Vec<u8>,
    #[prost(bytes = "vec", tag = "5")]
    pub cpace_public_element: Vec<u8>,
}

#[derive(Clone, PartialEq, Message)]
pub struct PairConfirm {
    #[prost(bytes = "vec", tag = "1")]
    pub client_mac: Vec<u8>,
    #[prost(bytes = "vec", tag = "2")]
    pub cpace_public_element: Vec<u8>,
}

#[derive(Clone, PartialEq, Message)]
pub struct PairComplete {
    #[prost(bool, tag = "1")]
    pub paired: bool,
    #[prost(bytes = "vec", tag = "2")]
    pub server_mac: Vec<u8>,
    #[prost(uint32, tag = "3")]
    pub granted_permissions: u32,
    #[prost(string, tag = "4")]
    pub error_message: String,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct HostCapabilities {
    #[prost(uint32, tag = "1")]
    pub video_codecs_mask: u32,
    #[prost(bool, tag = "2")]
    pub hdr10_capable: bool,
    #[prost(bool, tag = "3")]
    pub virtual_display_capable: bool,
    #[prost(bool, tag = "4")]
    pub ltr_frame_repair_capable: bool,
    #[prost(bool, tag = "5")]
    pub dynamic_session_reconfigure: bool,
    #[prost(uint32, tag = "6")]
    pub max_quic_datagram_payload: u32,
    #[prost(string, repeated, tag = "7")]
    pub supported_extension_channels: Vec<String>,
    #[prost(message, optional, tag = "8")]
    pub media_catalog: Option<MediaCapabilityCatalog>,
    #[prost(bool, tag = "9")]
    pub toggleable_e2e_observability: bool,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct AppSummary {
    #[prost(uint32, tag = "1")]
    pub app_id: u32,
    #[prost(string, tag = "2")]
    pub app_uuid: String,
    #[prost(string, tag = "3")]
    pub title: String,
    #[prost(bool, tag = "4")]
    pub hdr_supported: bool,
}

#[derive(Clone, PartialEq, Message)]
pub struct GetHostBootstrapRequest {
    #[prost(string, tag = "1")]
    pub cached_applist_etag: String,
    #[prost(uint32, tag = "2")]
    pub protocol_version: u32,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct GetHostBootstrapResponse {
    #[prost(string, tag = "1")]
    pub server_uuid: String,
    #[prost(string, tag = "2")]
    pub host_name: String,
    #[prost(uint32, tag = "3")]
    pub running_app_id: u32,
    #[prost(string, tag = "4")]
    pub applist_etag: String,
    #[prost(bool, tag = "5")]
    pub applist_unmodified: bool,
    #[prost(message, optional, tag = "6")]
    pub capabilities: Option<HostCapabilities>,
    #[prost(message, repeated, tag = "7")]
    pub apps: Vec<AppSummary>,
    #[prost(uint32, tag = "8")]
    pub granted_permissions: u32,
    /// Physical desktop before applying any per-session virtual display.
    #[prost(uint32, tag = "9")]
    #[serde(default)]
    pub desktop_width: u32,
    #[prost(uint32, tag = "10")]
    #[serde(default)]
    pub desktop_height: u32,
    #[prost(uint32, tag = "11")]
    #[serde(default)]
    pub desktop_fps_x100: u32,
    /// Installed host capabilities only. No controller settings or session status.
    #[prost(uint32, optional, tag = "12")]
    #[serde(default, rename = "experimentCapabilities", skip_serializing_if = "Option::is_none")]
    pub experiment_capabilities: Option<u32>,
    #[prost(bool, tag = "13")]
    #[serde(default)]
    pub privacy_screen_active: bool,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct StartSessionRequest {
    #[prost(uint32, tag = "1")]
    pub app_id: u32,
    #[prost(uint32, tag = "2")]
    pub width: u32,
    #[prost(uint32, tag = "3")]
    pub height: u32,
    #[prost(uint32, tag = "4")]
    pub fps_x100: u32,
    #[prost(uint32, tag = "5")]
    pub codec: u32,
    #[prost(bool, tag = "6")]
    pub enable_hdr10: bool,
    #[prost(uint32, tag = "7")]
    pub target_max_bitrate_kbps: u32,
    #[prost(uint32, tag = "8")]
    pub min_floor_bitrate_kbps: u32,
    #[prost(uint32, tag = "9")]
    pub audio_channels: u32,
    #[prost(bool, tag = "10")]
    pub request_virtual_display: bool,
    #[prost(uint32, tag = "11")]
    pub mtu_payload_size: u32,
    #[prost(bool, tag = "12")]
    pub prefer_local_cursor_channel: bool,
    #[prost(message, optional, tag = "13")]
    pub client_media_catalog: Option<MediaCapabilityCatalog>,
    #[prost(bool, tag = "14")]
    pub request_mic_uplink: bool,
    #[prost(bool, tag = "15")]
    pub enable_wire_observability: bool,
    #[prost(uint32, tag = "16")]
    pub observability_sample_interval: u32,
    #[prost(uint32, tag = "17")]
    pub track_id: u32,
    #[prost(uint32, tag = "18")]
    pub host_dpi_scale_percent: u32,
    #[prost(bool, tag = "19")]
    pub allow_single_session_relay: bool,
    #[prost(uint32, tag = "20")]
    pub relay_max_bitrate_kbps: u32,
    /// When a virtual display is requested, extend only on explicit opt-in.
    #[prost(bool, tag = "21")]
    #[serde(default)]
    pub virtual_display_as_secondary: bool,
    #[prost(bool, tag = "22")]
    #[serde(default)]
    pub adjust_physical_display: bool,
    #[prost(bool, tag = "23")]
    #[serde(default)]
    pub stretch_to_fit: bool,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct StartSessionResponse {
    #[prost(bool, tag = "1")]
    pub accepted: bool,
    #[prost(uint64, tag = "2")]
    pub session_id: u64,
    #[prost(uint32, tag = "3")]
    pub media_epoch: u32,
    #[prost(uint32, tag = "4")]
    pub negotiated_codec: u32,
    #[prost(uint32, tag = "5")]
    pub negotiated_initial_bitrate_kbps: u32,
    #[prost(uint32, tag = "6")]
    pub negotiated_initial_fec_pct: u32,
    #[prost(uint32, tag = "7")]
    pub max_datagram_bytes: u32,
    #[prost(string, tag = "8")]
    pub error_message: String,
    #[prost(message, optional, tag = "9")]
    pub negotiated_video: Option<NegotiatedVideoFormat>,
    #[prost(message, optional, tag = "10")]
    pub negotiated_audio: Option<NegotiatedAudioFormat>,
    #[prost(bool, tag = "11")]
    pub wire_observability_active: bool,
    #[prost(bool, tag = "12")]
    #[serde(default)]
    pub desktop_patches: bool,
    #[prost(uint32, tag = "13")]
    #[serde(default)]
    pub performance_flags: u32,
    // Tag 14 is reserved. Experiment preferences are controller-owned.
    #[prost(uint32, optional, tag = "15")]
    #[serde(default, rename = "experimentCapabilities", skip_serializing_if = "Option::is_none")]
    pub experiment_capabilities: Option<u32>,
    #[prost(bool, tag = "16")]
    #[serde(default)]
    pub privacy_screen_active: bool,
    /// Permission to negotiate physical UDP on this stream. Older hosts omit it.
    #[prost(bool, tag = "17")]
    #[serde(default)]
    pub p2p_rendezvous: bool,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct ReconfigureSessionRequest {
    #[prost(uint32, tag = "1")]
    pub width: u32,
    #[prost(uint32, tag = "2")]
    pub height: u32,
    #[prost(uint32, tag = "3")]
    pub fps_x100: u32,
    #[prost(bool, tag = "4")]
    pub enable_hdr10: bool,
    #[prost(uint32, tag = "5")]
    pub target_max_bitrate_kbps: u32,
    #[prost(uint32, tag = "6")]
    pub min_floor_bitrate_kbps: u32,
    #[prost(uint32, tag = "7")]
    pub reason: u32,
    #[prost(uint32, tag = "8")]
    pub track_id: u32,
    #[prost(uint32, tag = "9")]
    pub codec: u32,
    #[prost(uint32, tag = "10")]
    pub bit_depth: u32,
    #[prost(uint32, tag = "11")]
    pub chroma_subsampling: u32,
    #[prost(uint32, tag = "12")]
    pub host_dpi_scale_percent: u32,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct ReconfigureSessionResponse {
    #[prost(bool, tag = "1")]
    pub applied: bool,
    #[prost(uint32, tag = "2")]
    pub new_media_epoch: u32,
    #[prost(bool, tag = "3")]
    pub encoder_rebuilt_cleanly: bool,
    #[prost(uint32, tag = "4")]
    pub active_width: u32,
    #[prost(uint32, tag = "5")]
    pub active_height: u32,
    #[prost(uint32, tag = "6")]
    pub active_fps_x100: u32,
    #[prost(uint32, tag = "7")]
    pub negotiated_bitrate_kbps: u32,
    #[prost(bytes = "vec", tag = "8")]
    pub inline_codec_csd: Vec<u8>,
    #[prost(string, tag = "9")]
    pub error_message: String,
    #[prost(uint32, tag = "10")]
    pub refresh_tier: u32,
    #[prost(uint32, tag = "11")]
    pub active_codec: u32,
    #[prost(uint32, tag = "12")]
    pub active_bit_depth: u32,
    #[prost(uint32, tag = "13")]
    pub active_chroma: u32,
    #[prost(uint32, tag = "14")]
    pub active_dpi_scale_percent: u32,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct KeyStateSyncMessage {
    #[prost(uint32, tag = "1")]
    pub track_id: u32,
    #[prost(uint32, tag = "2")]
    pub sync_seq: u32,
    #[prost(bool, tag = "3")]
    pub all_keys_up: bool,
    #[prost(uint32, tag = "4")]
    pub modifiers_mask: u32,
    #[prost(uint32, repeated, tag = "5")]
    pub pressed_vk_codes: Vec<u32>,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct SetRelayPolicyMessage {
    #[prost(bool, tag = "1")]
    pub allow_single_session_relay: bool,
    #[prost(uint32, tag = "2")]
    pub relay_max_bitrate_kbps: u32,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct SetRelayPolicyResponse {
    #[prost(bool, tag = "1")]
    pub relay_allowed: bool,
    #[prost(uint32, tag = "2")]
    pub active_route_cost: u32,
    #[prost(uint32, tag = "3")]
    pub effective_cap_kbps: u32,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct HostPresencePushEvent {
    #[prost(uint64, tag = "1")]
    pub sequence: u64,
    #[prost(uint32, tag = "2")]
    pub event_kind: u32,
    #[prost(uint32, tag = "3")]
    pub running_app_id: u32,
    #[prost(string, tag = "4")]
    pub running_app_title: String,
    #[prost(uint32, tag = "5")]
    pub active_width: u32,
    #[prost(uint32, tag = "6")]
    pub active_height: u32,
    #[prost(uint32, tag = "7")]
    pub active_fps_x100: u32,
    #[prost(string, tag = "8")]
    pub applist_etag: String,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct SessionControlNotice {
    #[prost(uint32, tag = "1")]
    pub kind: u32,
    #[prost(uint32, tag = "2")]
    pub target_max_bitrate_kbps: u32,
    #[prost(uint32, tag = "3")]
    pub ltr_slot_id: u32,
    #[prost(uint32, tag = "4")]
    pub corrupted_frame_id: u32,
    #[prost(bytes = "vec", tag = "5")]
    pub extra_payload: Vec<u8>,
}

/// Out-of-band physical-NIC STUN & direct-candidate rendezvous request exchanged over an
/// already-authenticated `vibe-stream/1` QUIC control stream to coordinate simultaneous `VP01`
/// hole-punching and zero-downtime overlay-to-native-UDP breakout.
#[derive(Clone, PartialEq, Message)]
pub struct P2pRendezvousRequest {
    #[prost(uint64, tag = "1")]
    pub punch_token: u64,
    #[prost(string, tag = "2")]
    pub client_wan_endpoint: String,
    #[prost(uint32, repeated, tag = "3")]
    pub client_extra_ports: Vec<u32>,
    #[prost(uint32, tag = "4")]
    pub client_nat_behavior: u32,
    #[prost(int32, tag = "5")]
    pub client_port_stride: i32,
    #[prost(string, repeated, tag = "6")]
    pub client_direct_endpoints: Vec<String>,
    #[prost(bool, tag = "7")]
    pub client_is_mobile: bool,
}

#[derive(Clone, PartialEq, Message)]
pub struct P2pRendezvousResponse {
    #[prost(bool, tag = "1")]
    pub accepted: bool,
    #[prost(uint64, tag = "2")]
    pub punch_token: u64,
    #[prost(string, tag = "3")]
    pub host_wan_endpoint: String,
    #[prost(string, tag = "4")]
    pub host_mapped_wan_endpoint: String,
    #[prost(string, repeated, tag = "5")]
    pub host_direct_endpoints: Vec<String>,
    #[prost(uint32, tag = "6")]
    pub host_nat_behavior: u32,
    #[prost(int32, tag = "7")]
    pub host_port_stride: i32,
}

pub async fn write_control_frame<W, M>(
    writer: &mut W,
    frame_type: u8,
    msg: &M,
) -> Result<(), String>
where
    W: AsyncWrite + Unpin,
    M: Message,
{
    let encoded_len = msg.encoded_len();
    if encoded_len > MAX_CONTROL_FRAME_BYTES {
        return Err(format!("control frame too large: {} bytes", encoded_len));
    }
    let mut buf = BytesMut::with_capacity(4 + encoded_len);
    let len_u32 = encoded_len as u32;
    buf.put_u8(frame_type);
    buf.put_u8(((len_u32 >> 16) & 0xFF) as u8);
    buf.put_u8(((len_u32 >> 8) & 0xFF) as u8);
    buf.put_u8((len_u32 & 0xFF) as u8);
    msg.encode(&mut buf).map_err(|e| e.to_string())?;
    writer
        .write_all(&buf)
        .await
        .map_err(|e| format!("write_control_frame io error: {}", e))
}

pub async fn read_control_frame_after_head<R>(
    reader: &mut R,
    hdr: [u8; 4],
) -> Result<(u8, Bytes), String>
where
    R: AsyncRead + Unpin,
{
    let frame_type = hdr[0];
    let len = ((hdr[1] as usize) << 16) | ((hdr[2] as usize) << 8) | (hdr[3] as usize);
    if len > MAX_CONTROL_FRAME_BYTES {
        return Err(format!("control frame exceeds max cap: {} bytes", len));
    }
    if len == 0 {
        return Ok((frame_type, Bytes::new()));
    }
    let mut out = BytesMut::with_capacity(len.min(CONTROL_READ_CHUNK_BYTES));
    let mut scratch = [0u8; CONTROL_READ_CHUNK_BYTES];
    let mut remaining = len;
    while remaining > 0 {
        let want = remaining.min(CONTROL_READ_CHUNK_BYTES);
        let n = reader
            .read(&mut scratch[..want])
            .await
            .map_err(|e| format!("read_control_frame payload error: {}", e))?;
        if n == 0 {
            return Err("read_control_frame payload error: unexpected EOF".to_string());
        }
        out.extend_from_slice(&scratch[..n]);
        remaining -= n;
    }
    Ok((frame_type, out.freeze()))
}

pub async fn read_control_frame_raw<R>(reader: &mut R) -> Result<(u8, Bytes), String>
where
    R: AsyncRead + Unpin,
{
    let mut hdr = [0u8; 4];
    reader
        .read_exact(&mut hdr)
        .await
        .map_err(|e| format!("read_control_frame header error: {}", e))?;
    read_control_frame_after_head(reader, hdr).await
}
