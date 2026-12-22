//! Full-Duplex Audio Wire Codecs & O(1) Dual-Index AEC Reference Aligner:
//! - **Downlink Spatial Audio (`DGRAM_AUDIO_FRAME = 0x02`)**: Shares `AudioFrameHeader::put_header_into`
//!   with `dgram_audio.rs` so plain multichannel beds and optional 3D spatial object TLV extensions
//!   use one 16-byte header serializer.
//! - **Uplink Microphone (`DGRAM_AUDIO_UPLINK_MIC = 0x05`)**: 24-byte `AudioUplinkMicHeader` with
//!   explicit `MIC_FLAG_CODEC_G711_VM (0x10)` discriminator (for 164B `"VM"` 16 kHz G.711 mu-law speech)
//!   vs Opus LBRR, serialized via single-writer `AudioUplinkMicHeader::put_header_into`.
//! - **Post-Pacer Unified `tw_seq` AEC Alignment (`AecReferenceAligner`)**:
//!   Maintains both an `audio_seq` ring and a `tw_to_audio_seq` lookup ring so clients anchoring
//!   `render_ref_audio_seq` to the unified wire `tw_seq` resolve the exact speaker frame in O(1).

use bytes::{Buf, BufMut, Bytes, BytesMut};
use serde::{Deserialize, Serialize};

use crate::protocol::AudioFrameHeader;
use crate::seq_arith::{seq_gt_u16, seq_step_back_u32};

pub const DGRAM_AUDIO_UPLINK_MIC: u8 = 0x05;

pub const MIC_FLAG_CLIENT_HW_AEC_ACTIVE: u8 = 0x01;
pub const MIC_FLAG_VAD_SPEECH: u8 = 0x02;
pub const MIC_FLAG_OPUS_INBAND_FEC: u8 = 0x04;
pub const MIC_FLAG_STEREO: u8 = 0x08;
/// Explicit wire codec discriminator marking the 164-byte `"VM"` 16 kHz G.711 mu-law speech
/// envelope (eliminating any Opus TOC `0x56 0x4D` payload byte collision).
pub const MIC_FLAG_CODEC_G711_VM: u8 = 0x10;

/// Exact byte length of Android `"VM"` compact G.711 mu-law speech packets (`4B header + 160 samples`).
pub const VM_MULAW_UPLINK_PACKET_BYTES: usize = 164;

/// Returns `true` when `payload` is an Android `"VM"` (`[0x56, 0x4D, valid_lo, valid_hi, ...]`,
/// `valid_48k <= 480`) G.711 mu-law speech frame rather than an Opus LBRR bitstream.
#[inline]
pub const fn is_vm_mulaw_uplink_packet(payload: &[u8]) -> bool {
    if payload.len() != VM_MULAW_UPLINK_PACKET_BYTES {
        return false;
    }
    if payload[0] != b'V' || payload[1] != b'M' {
        return false;
    }
    let valid_48k = u16::from_le_bytes([payload[2], payload[3]]);
    valid_48k <= 480
}

pub const AUDIO_FLAG_HAS_SIDEBAND_TLV: u8 = 0x01;
/// Optional experimental object-audio extension TLV (v1.2 primary path streams Opus 2.0/5.1/7.1
/// Multichannel Bed -> Android 12L+ `Spatializer` hardware binaural virtualization).
pub const AUDIO_TLV_SPATIAL_OBJECTS: u8 = 0x01;

/// 24-byte Little-Endian Full-Duplex Microphone Uplink Datagram Header (`DGRAM_AUDIO_UPLINK_MIC = 0x05`).
/// Uses `u64` monotonic microsecond capture timestamps (never wraps) and RFC 1982 wraparound-safe
/// `mic_seq: u16` + `render_ref_audio_seq: u32` O(1) reference frame alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioUplinkMicHeader {
    pub flags: u8,
    pub mic_seq: u16,
    pub tw_seq: u32,
    pub client_capture_ts_us: u64,
    pub render_ref_audio_seq: u32,
    pub acoustic_echo_delay_us: u32,
}

impl AudioUplinkMicHeader {
    pub const WIRE_LEN: usize = 24;

    #[inline]
    pub const fn client_hw_aec_active(&self) -> bool {
        (self.flags & MIC_FLAG_CLIENT_HW_AEC_ACTIVE) != 0
    }

    #[inline]
    pub const fn is_g711_vm_codec(&self) -> bool {
        (self.flags & MIC_FLAG_CODEC_G711_VM) != 0
    }

    /// Single source of truth for the 24-byte `DGRAM_AUDIO_UPLINK_MIC (0x05)` wire header prefix.
    #[inline]
    pub fn put_header_into(&self, buf: &mut BytesMut) {
        buf.put_u8(DGRAM_AUDIO_UPLINK_MIC);
        buf.put_u8(self.flags);
        buf.put_u16_le(self.mic_seq);
        buf.put_u32_le(self.tw_seq);
        buf.put_u64_le(self.client_capture_ts_us);
        buf.put_u32_le(self.render_ref_audio_seq);
        buf.put_u32_le(self.acoustic_echo_delay_us);
    }

    pub fn encode(&self, opus_payload: &[u8]) -> Bytes {
        let mut buf = BytesMut::with_capacity(Self::WIRE_LEN + opus_payload.len());
        self.put_header_into(&mut buf);
        buf.extend_from_slice(opus_payload);
        buf.freeze()
    }

    pub fn decode(mut raw: Bytes) -> Option<(Self, Bytes)> {
        if raw.len() < Self::WIRE_LEN || raw[0] != DGRAM_AUDIO_UPLINK_MIC {
            return None;
        }
        let _tag = raw.get_u8();
        let hdr = Self {
            flags: raw.get_u8(),
            mic_seq: raw.get_u16_le(),
            tw_seq: raw.get_u32_le(),
            client_capture_ts_us: raw.get_u64_le(),
            render_ref_audio_seq: raw.get_u32_le(),
            acoustic_echo_delay_us: raw.get_u32_le(),
        };
        Some((hdr, raw))
    }
}

/// Optional 8-byte Experimental Object-Based 3D Spatial Audio Descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpatialAudioObject {
    pub object_id: u8,
    pub spread_and_flags: u8,
    pub azimuth_cdeg: i16,   // -18000..+18000 (0.01 deg)
    pub elevation_cdeg: i16, // -9000..+9000 (0.01 deg)
    pub distance_log8: u8,   // log-scaled distance [0..255]
    pub gain_half_db: i8,    // 0.5 dB step [-64dB..+63.5dB]
}

impl SpatialAudioObject {
    pub const WIRE_LEN: usize = 8;
}

pub fn encode_audio_frame_with_spatial(
    mut hdr: AudioFrameHeader,
    bed_layout_id: u8,
    objects: &[SpatialAudioObject],
    opus_payload: &[u8],
) -> Bytes {
    if objects.is_empty() {
        return hdr.encode(opus_payload);
    }
    hdr.flags |= AUDIO_FLAG_HAS_SIDEBAND_TLV;
    let capped = objects.len().min(15);
    let sideband_bytes = 4 + capped * SpatialAudioObject::WIRE_LEN;
    let mut buf =
        BytesMut::with_capacity(AudioFrameHeader::WIRE_LEN + sideband_bytes + opus_payload.len());
    hdr.put_header_into(&mut buf);

    let bed_and_count = ((bed_layout_id & 0x0F) << 4) | ((capped as u8) & 0x0F);
    buf.put_u8(AUDIO_TLV_SPATIAL_OBJECTS);
    buf.put_u8(bed_and_count);
    buf.put_u16_le((capped * SpatialAudioObject::WIRE_LEN) as u16);
    for obj in objects.iter().take(capped) {
        buf.put_u8(obj.object_id);
        buf.put_u8(obj.spread_and_flags);
        buf.put_i16_le(obj.azimuth_cdeg);
        buf.put_i16_le(obj.elevation_cdeg);
        buf.put_u8(obj.distance_log8);
        buf.put_i8(obj.gain_half_db);
    }
    buf.extend_from_slice(opus_payload);
    buf.freeze()
}

pub fn decode_audio_frame_with_spatial(
    raw: Bytes,
) -> Option<(AudioFrameHeader, u8, Vec<SpatialAudioObject>, Bytes)> {
    let (hdr, mut body) = AudioFrameHeader::decode(raw)?;
    if (hdr.flags & AUDIO_FLAG_HAS_SIDEBAND_TLV) == 0 {
        return Some((hdr, 0, Vec::new(), body));
    }
    if body.len() < 4 {
        return None;
    }
    let tlv_type = body.get_u8();
    let bed_and_count = body.get_u8();
    let obj_bytes = body.get_u16_le() as usize;
    if tlv_type != AUDIO_TLV_SPATIAL_OBJECTS || body.len() < obj_bytes {
        return None;
    }
    let bed_layout = (bed_and_count >> 4) & 0x0F;
    let count = (bed_and_count & 0x0F) as usize;
    if obj_bytes != count * SpatialAudioObject::WIRE_LEN {
        return None;
    }
    let mut objs = Vec::with_capacity(count);
    for _ in 0..count {
        objs.push(SpatialAudioObject {
            object_id: body.get_u8(),
            spread_and_flags: body.get_u8(),
            azimuth_cdeg: body.get_i16_le(),
            elevation_cdeg: body.get_i16_le(),
            distance_log8: body.get_u8(),
            gain_half_db: body.get_i8(),
        });
    }
    Some((hdr, bed_layout, objs, body))
}

#[derive(Debug, Clone, Copy)]
struct DownlinkRefEntry {
    audio_seq: u32,
    send_ts_us: u64,
    rms_energy_q15: u16,
    frame_duration_us: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlignedUplinkMicPacket {
    pub header: AudioUplinkMicHeader,
    pub opus_payload: Vec<u8>,
    pub bypass_host_software_aec: bool,
    pub matched_downlink_ref_seq: Option<u32>,
    pub matched_downlink_rms_q15: u16,
    pub effective_filter_tail_us: u32,
}

/// O(1) Ring Buffer Aligner anchoring uplink microphone packets to downlink speaker frames
/// (resolving either consecutive `audio_seq` OR unified post-pacer transport-wide `wire_tw_seq`)
/// with full RFC 1982 `u16` / `u32` wraparound safety.
pub struct AecReferenceAligner {
    ring: [Option<DownlinkRefEntry>; 256],
    tw_to_audio_seq: [Option<(u32, u32)>; 256],
    last_mic_seq: Option<u16>,
}

impl Default for AecReferenceAligner {
    fn default() -> Self {
        Self::new()
    }
}

impl AecReferenceAligner {
    pub fn new() -> Self {
        Self {
            ring: [None; 256],
            tw_to_audio_seq: [None; 256],
            last_mic_seq: None,
        }
    }

    pub fn record_downlink_frame(
        &mut self,
        audio_seq: u32,
        send_ts_us: u64,
        rms_energy_q15: u16,
        frame_duration_us: u32,
    ) {
        self.record_downlink_frame_with_tw_seq(
            audio_seq,
            audio_seq,
            send_ts_us,
            rms_energy_q15,
            frame_duration_us,
        );
    }

    pub fn record_downlink_frame_with_tw_seq(
        &mut self,
        audio_seq: u32,
        wire_tw_seq: u32,
        send_ts_us: u64,
        rms_energy_q15: u16,
        frame_duration_us: u32,
    ) {
        let slot = (audio_seq as usize) & 0xFF;
        self.ring[slot] = Some(DownlinkRefEntry {
            audio_seq,
            send_ts_us,
            rms_energy_q15,
            frame_duration_us: frame_duration_us.max(2_500),
        });
        let tw_slot = (wire_tw_seq as usize) & 0xFF;
        self.tw_to_audio_seq[tw_slot] = Some((wire_tw_seq, audio_seq));
    }

    /// Returns `true` iff `mic_seq` is monotonic-newer in RFC 1982 16-bit serial space.
    pub fn accept_mic_sequence(&mut self, mic_seq: u16) -> bool {
        if let Some(prev) = self.last_mic_seq
            && !seq_gt_u16(mic_seq, prev)
        {
            return false;
        }
        self.last_mic_seq = Some(mic_seq);
        true
    }

    pub fn align_uplink_mic(
        &self,
        hdr: AudioUplinkMicHeader,
        opus_payload: &[u8],
    ) -> AlignedUplinkMicPacket {
        if hdr.client_hw_aec_active() {
            return AlignedUplinkMicPacket {
                header: hdr,
                opus_payload: opus_payload.to_vec(),
                bypass_host_software_aec: true,
                matched_downlink_ref_seq: None,
                matched_downlink_rms_q15: 0,
                effective_filter_tail_us: 0,
            };
        }
        let direct_slot = (hdr.render_ref_audio_seq as usize) & 0xFF;
        let resolved_audio_seq = if self.ring[direct_slot]
            .is_some_and(|e| e.audio_seq == hdr.render_ref_audio_seq)
        {
            Some(hdr.render_ref_audio_seq)
        } else {
            let tw_slot = (hdr.render_ref_audio_seq as usize) & 0xFF;
            self.tw_to_audio_seq[tw_slot]
                .filter(|&(tw, _)| tw == hdr.render_ref_audio_seq)
                .map(|(_, aseq)| aseq)
        };
        let matched = resolved_audio_seq.and_then(|aseq| {
            self.ring[(aseq as usize) & 0xFF].filter(|e| e.audio_seq == aseq)
        });
        match matched {
            Some(entry) => {
                let step_back_frames = hdr.acoustic_echo_delay_us / entry.frame_duration_us;
                // RFC 1982 wraparound-safe step-back (`wrapping_sub` across `0`, never clamping at 0).
                let delayed_seq = seq_step_back_u32(entry.audio_seq, step_back_frames);
                let delayed_entry = self.ring[(delayed_seq as usize) & 0xFF]
                    .filter(|e| e.audio_seq == delayed_seq)
                    .unwrap_or(entry);
                let residual_tail_us = hdr.acoustic_echo_delay_us % entry.frame_duration_us;
                let _ = delayed_entry.send_ts_us;
                AlignedUplinkMicPacket {
                    header: hdr,
                    opus_payload: opus_payload.to_vec(),
                    bypass_host_software_aec: false,
                    matched_downlink_ref_seq: Some(delayed_entry.audio_seq),
                    matched_downlink_rms_q15: delayed_entry.rms_energy_q15,
                    effective_filter_tail_us: residual_tail_us,
                }
            }
            None => AlignedUplinkMicPacket {
                header: hdr,
                opus_payload: opus_payload.to_vec(),
                bypass_host_software_aec: false,
                matched_downlink_ref_seq: None,
                matched_downlink_rms_q15: 0,
                effective_filter_tail_us: hdr.acoustic_echo_delay_us,
            },
        }
    }
}
