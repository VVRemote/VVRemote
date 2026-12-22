//! Binary datagram & uni-stream wire codecs re-exported across cohesive single-responsibility submodules:
//! - `dgram_video`: `VVF1` unidirectional video stream header & `DGRAM_VIDEO_SHARD (0x01)` (`k <= 64`)
//! - `dgram_audio`: `DGRAM_AUDIO_FRAME (0x02)`
//! - `dgram_input`: `DGRAM_INPUT_SNAPSHOT (0x03)`, `EXTENDEDKEY` / `PAUSE_E1`, `pointer_mode_and_mods`, `RollingKeyEdgeRing`
//! - `dgram_feedback`: `DGRAM_TRANSPORT_FEEDBACK (0x04)`

pub use crate::audio_duplex::{
    MIC_FLAG_CLIENT_HW_AEC_ACTIVE, MIC_FLAG_CODEC_G711_VM, MIC_FLAG_OPUS_INBAND_FEC,
    MIC_FLAG_STEREO, MIC_FLAG_VAD_SPEECH, VM_MULAW_UPLINK_PACKET_BYTES, is_vm_mulaw_uplink_packet,
};
pub use crate::dgram_audio::AudioFrameHeader;
pub use crate::dgram_feedback::{
    PacketArrivalSample, TrackDecodeFeedbackBlock, TransportFeedbackPacket,
};
pub use crate::dgram_input::{
    CONTROLLER_ID_KEYBOARD_MOUSE, InputEdgeEvent, InputSnapshotPacket, KEY_EDGE_CLEAN_HIGH_MASK,
    KEY_EDGE_EXTENDED_E0, KEY_EDGE_PAUSE_E1, KEY_EDGE_PS2_EXTENDED_E0, KEY_EDGE_PS2_PAUSE_E1,
    KEY_EDGE_VK_MASK, LEGACY_MOONLIGHT_KEY_PREFIX, POINTER_HAS_WHEEL_RX_RY, POINTER_MODE_ABSOLUTE,
    POINTER_MODE_CUMULATIVE_REL, RollingKeyEdgeRing, VK_PAUSE, VK_RSHIFT,
};
pub use crate::dgram_video::{
    DecodedVideoShard, ERR_VIDEO_STREAM_DEADLINE_EXPIRED, ERR_VIDEO_STREAM_OVERSIZED,
    ERR_VIDEO_STREAM_STALE_EPOCH, ERR_VIDEO_STREAM_SUPERSEDED, MAX_DGRAM_DATA_SHARDS,
    MAX_DGRAM_PARITY_SHARDS, MAX_DPLPMTUD_DGRAM_FEC_ENVELOPE_BYTES,
    MAX_DPLPMTUD_DGRAM_STRIPE_CAP, MAX_STREAM_SIDEBAND_BYTES, MAX_STREAM_VIDEO_FRAME_BYTES,
    MIN_DGRAM_STRIPE_CAP, SAFE_DGRAM_STRIPE_CAP, VSP_UNI_VIDEO_MAGIC, VideoShardHeader,
    VideoStreamFrameHeader, compute_dynamic_dgram_stripe_cap,
};
