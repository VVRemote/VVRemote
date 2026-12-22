//! Dual-Track Video Wire Codecs (`VSP/1 v1.2` Framing Architecture):
//! - **Track A (`VVF1` Unidirectional QUIC Stream)**: 24-byte naturally aligned `VideoStreamFrameHeader`
//!   for `KEYFRAME` / CSD and oversized (`k > 64`) repair or burst frames, delegating PMTU slicing,
//!   byte-offset reassembly, SACK retransmission, and `RESET_STREAM` / `STOP_SENDING` preemption to `quinn`.
//! - **Track B (`DGRAM_VIDEO_SHARD = 0x01`)**: 24-byte naturally aligned `VideoShardHeader` for bounded
//!   low-latency P-frames (`1 <= k <= 64`, `0 <= m <= 16`) whose stripe payload budget (`512..=1,384 B`,
//!   clamped to `1,120 B` during unvalidated path migration) is governed by `net_policy::VspMtuPolicy`.

use bytes::{Buf, BufMut, Bytes, BytesMut};

use crate::media_caps::{
    VideoSidebandTlv, decode_video_sideband_block, encode_video_sideband_block,
    encoded_video_sideband_block_len,
};
use crate::net_policy::VspMtuPolicy;
use crate::protocol::{DGRAM_VIDEO_SHARD, VIDEO_FLAG_HAS_SIDEBAND_EXT};

pub const VSP_UNI_VIDEO_MAGIC: [u8; 4] = *b"VVF1";
pub const MAX_STREAM_VIDEO_FRAME_BYTES: u32 = 4 * 1024 * 1024;
pub const MAX_STREAM_SIDEBAND_BYTES: usize = 65_532;

pub const MIN_DGRAM_STRIPE_CAP: usize = VspMtuPolicy::MIN_DGRAM_STRIPE_CAP;
pub const SAFE_DGRAM_STRIPE_CAP: usize = VspMtuPolicy::SAFE_DGRAM_STRIPE_CAP;
pub const MAX_DPLPMTUD_DGRAM_STRIPE_CAP: usize = VspMtuPolicy::MAX_DPLPMTUD_DGRAM_STRIPE_CAP;
pub const MAX_DGRAM_DATA_SHARDS: usize = 64;
pub const MAX_DGRAM_PARITY_SHARDS: usize = 16;
/// Baseline RS-FEC protected systematic byte envelope at `1,200 B` QUIC MTU floor (`64 * 1120 = 71,680 B`).
pub const MAX_DGRAM_FEC_ENVELOPE_BYTES: usize = MAX_DGRAM_DATA_SHARDS * SAFE_DGRAM_STRIPE_CAP;
/// Baseline raw video payload in Track B at `1,200 B` MTU floor (`71,680 - 4 = 71,676 B`).
pub const MAX_DGRAM_RAW_PAYLOAD_NO_SIDEBAND: usize = MAX_DGRAM_FEC_ENVELOPE_BYTES - 4;
/// Expanded RS-FEC envelope when RFC 8899 DPLPMTUD validates `1,452 B` MTU (`64 * 1384 = 88,576 B`).
pub const MAX_DPLPMTUD_DGRAM_FEC_ENVELOPE_BYTES: usize =
    MAX_DGRAM_DATA_SHARDS * MAX_DPLPMTUD_DGRAM_STRIPE_CAP;

pub const ERR_VIDEO_STREAM_SUPERSEDED: u32 = 0x5653_0101;
pub const ERR_VIDEO_STREAM_DEADLINE_EXPIRED: u32 = 0x5653_0102;
pub const ERR_VIDEO_STREAM_STALE_EPOCH: u32 = 0x5653_0103;
pub const ERR_VIDEO_STREAM_OVERSIZED: u32 = 0x5653_0104;

/// Delegates Track-B stripe capacity selection (`512..=1,384 B`, `1,120 B` migration clamp) directly
/// to `VspMtuPolicy::compute_track_b_stripe_cap`.
#[inline]
pub const fn compute_dynamic_dgram_stripe_cap(
    max_dgram_payload: usize,
    migration_clamped: bool,
) -> usize {
    VspMtuPolicy::compute_track_b_stripe_cap(max_dgram_payload, migration_clamped)
}

/// 24-byte naturally aligned Unidirectional Stream Video Frame Header (`*b"VVF1"`).
/// Wire layout: `[4B "VVF1"][u8 flags][u8 epoch_and_ltr][u8 track_id][u8 reserved]`
///              `[u32_le frame_id][u32_le payload_len][u64_le send_ts_us]`
///              `[Optional 4B-aligned Sideband TLV Block][payload_len NALU Bytes][FIN]`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoStreamFrameHeader {
    pub flags: u8,
    pub epoch_and_ltr: u8,
    pub track_id: u8,
    pub reserved: u8,
    pub frame_id: u32,
    pub payload_len: u32,
    pub send_ts_us: u64,
}

impl VideoStreamFrameHeader {
    pub const WIRE_LEN: usize = VspMtuPolicy::VIDEO_WIRE_HEADER_BYTES;

    #[inline]
    pub const fn media_epoch_low4(&self) -> u8 {
        (self.epoch_and_ltr >> 4) & 0x0F
    }

    #[inline]
    pub const fn mark_slot(&self) -> u8 {
        (self.epoch_and_ltr >> 2) & 0x03
    }

    #[inline]
    pub const fn ref_slot(&self) -> u8 {
        self.epoch_and_ltr & 0x03
    }

    #[inline]
    pub fn write_into_slice(&self, dst: &mut [u8]) {
        debug_assert!(dst.len() >= Self::WIRE_LEN);
        dst[0..4].copy_from_slice(&VSP_UNI_VIDEO_MAGIC);
        dst[4] = self.flags;
        dst[5] = self.epoch_and_ltr;
        dst[6] = self.track_id;
        dst[7] = self.reserved;
        dst[8..12].copy_from_slice(&self.frame_id.to_le_bytes());
        dst[12..16].copy_from_slice(&self.payload_len.to_le_bytes());
        dst[16..24].copy_from_slice(&self.send_ts_us.to_le_bytes());
    }

    #[inline]
    pub fn decode_after_magic(rest: &[u8; 20]) -> Self {
        Self {
            flags: rest[0],
            epoch_and_ltr: rest[1],
            track_id: rest[2],
            reserved: rest[3],
            frame_id: u32::from_le_bytes([rest[4], rest[5], rest[6], rest[7]]),
            payload_len: u32::from_le_bytes([rest[8], rest[9], rest[10], rest[11]]),
            send_ts_us: u64::from_le_bytes([
                rest[12], rest[13], rest[14], rest[15], rest[16], rest[17], rest[18], rest[19],
            ]),
        }
    }

    pub fn encode_frame_slices(
        &self,
        sideband_tlvs: &[VideoSidebandTlv],
        raw_slices: &[&[u8]],
    ) -> Result<Bytes, String> {
        let raw_len: usize = raw_slices.iter().map(|s| s.len()).sum();
        if raw_len > MAX_STREAM_VIDEO_FRAME_BYTES as usize {
            return Err(format!(
                "stream video frame {} bytes exceeds MAX_STREAM_VIDEO_FRAME_BYTES ({})",
                raw_len, MAX_STREAM_VIDEO_FRAME_BYTES
            ));
        }
        let sb_len = encoded_video_sideband_block_len(sideband_tlvs);
        let mut hdr = *self;
        hdr.payload_len = raw_len as u32;
        if sb_len > 0 {
            hdr.flags |= VIDEO_FLAG_HAS_SIDEBAND_EXT;
        } else {
            hdr.flags &= !VIDEO_FLAG_HAS_SIDEBAND_EXT;
        }
        let mut buf = BytesMut::with_capacity(Self::WIRE_LEN + sb_len + raw_len);
        buf.put_bytes(0, Self::WIRE_LEN);
        hdr.write_into_slice(&mut buf[..Self::WIRE_LEN]);
        if sb_len > 0 {
            encode_video_sideband_block(sideband_tlvs, &mut buf);
        }
        for seg in raw_slices {
            buf.extend_from_slice(seg);
        }
        Ok(buf.freeze())
    }

    pub fn decode_full_wire(mut raw: Bytes) -> Option<(Self, Vec<VideoSidebandTlv>, Bytes)> {
        if raw.len() < Self::WIRE_LEN || raw[0..4] != VSP_UNI_VIDEO_MAGIC {
            return None;
        }
        let mut rest_20 = [0u8; 20];
        rest_20.copy_from_slice(&raw[4..24]);
        let hdr = Self::decode_after_magic(&rest_20);
        if hdr.payload_len > MAX_STREAM_VIDEO_FRAME_BYTES {
            return None;
        }
        raw.advance(Self::WIRE_LEN);
        let tlvs = if (hdr.flags & VIDEO_FLAG_HAS_SIDEBAND_EXT) != 0 {
            let (parsed, tail) = decode_video_sideband_block(raw)?;
            raw = tail;
            parsed
        } else {
            Vec::new()
        };
        if raw.len() != hdr.payload_len as usize {
            return None;
        }
        Some((hdr, tlvs, raw))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedVideoShard {
    pub header: VideoShardHeader,
    pub sideband_tlvs: Vec<VideoSidebandTlv>,
    pub payload: Bytes,
}

/// 24-byte fixed bounded-datagram video shard header (`DGRAM_VIDEO_SHARD = 0x01`, `1 <= k <= 64`).
/// `epoch_and_ltr` layout:
/// - `bits[7:4]`: `media_epoch & 0x0F`
/// - `bits[3:2]`: `mark_slot & 0x03` (DPB LTR slot written when `VIDEO_FLAG_LTR_MARK` is set)
/// - `bits[1:0]`: `ref_slot & 0x03` (DPB LTR slot referenced when `VIDEO_FLAG_LTR_REPAIR` is set)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoShardHeader {
    pub flags: u8,
    pub epoch_and_ltr: u8,
    pub track_id: u8,
    pub tw_seq: u32,
    pub send_ts_us: u64,
    pub frame_id: u32,
    pub shard_idx: u8,
    pub data_shards: u8,
    pub parity_shards: u8,
    pub reserved: u8,
}

impl VideoShardHeader {
    pub const WIRE_LEN: usize = VspMtuPolicy::VIDEO_WIRE_HEADER_BYTES;

    #[inline]
    pub const fn pack_epoch_ltr(media_epoch: u32, mark_slot: u8, ref_slot: u8) -> u8 {
        (((media_epoch & 0x0F) as u8) << 4) | ((mark_slot & 0x03) << 2) | (ref_slot & 0x03)
    }

    #[inline]
    pub const fn media_epoch_low4(&self) -> u8 {
        (self.epoch_and_ltr >> 4) & 0x0F
    }

    #[inline]
    pub const fn mark_slot(&self) -> u8 {
        (self.epoch_and_ltr >> 2) & 0x03
    }

    #[inline]
    pub const fn ref_slot(&self) -> u8 {
        self.epoch_and_ltr & 0x03
    }

    #[inline]
    pub fn peek_track_and_frame(dgram: &[u8]) -> Option<(u8, u32)> {
        if dgram.len() < Self::WIRE_LEN || dgram[0] != DGRAM_VIDEO_SHARD {
            return None;
        }
        let tid = dgram[3];
        let fid = u32::from_le_bytes([dgram[16], dgram[17], dgram[18], dgram[19]]);
        Some((tid, fid))
    }

    #[inline]
    pub fn peek_tw_seq_and_send_ts(dgram: &[u8]) -> Option<(u32, u64)> {
        if dgram.len() < Self::WIRE_LEN || dgram[0] != DGRAM_VIDEO_SHARD {
            return None;
        }
        let tw = u32::from_le_bytes([dgram[4], dgram[5], dgram[6], dgram[7]]);
        let ts = u64::from_le_bytes([
            dgram[8], dgram[9], dgram[10], dgram[11], dgram[12], dgram[13], dgram[14], dgram[15],
        ]);
        Some((tw, ts))
    }

    /// Stamps the 24-byte naturally aligned wire header directly into a Scatter-Arena slot.
    #[inline]
    pub fn write_into_slice(&self, dst: &mut [u8]) {
        debug_assert!(dst.len() >= Self::WIRE_LEN);
        dst[0] = DGRAM_VIDEO_SHARD;
        dst[1] = self.flags;
        dst[2] = self.epoch_and_ltr;
        dst[3] = self.track_id;
        dst[4..8].copy_from_slice(&self.tw_seq.to_le_bytes());
        dst[8..16].copy_from_slice(&self.send_ts_us.to_le_bytes());
        dst[16..20].copy_from_slice(&self.frame_id.to_le_bytes());
        dst[20] = self.shard_idx;
        dst[21] = self.data_shards;
        dst[22] = self.parity_shards;
        dst[23] = self.reserved;
    }

    pub fn encode_raw(&self, stripe_bytes: &[u8]) -> Bytes {
        let mut buf = BytesMut::with_capacity(Self::WIRE_LEN + stripe_bytes.len());
        buf.put_bytes(0, Self::WIRE_LEN);
        self.write_into_slice(&mut buf[..Self::WIRE_LEN]);
        buf.extend_from_slice(stripe_bytes);
        buf.freeze()
    }

    pub fn decode_raw(mut raw: Bytes) -> Option<(Self, Bytes)> {
        if raw.len() < Self::WIRE_LEN || raw[0] != DGRAM_VIDEO_SHARD {
            return None;
        }
        let _tag = raw.get_u8();
        let hdr = Self {
            flags: raw.get_u8(),
            epoch_and_ltr: raw.get_u8(),
            track_id: raw.get_u8(),
            tw_seq: raw.get_u32_le(),
            send_ts_us: raw.get_u64_le(),
            frame_id: raw.get_u32_le(),
            shard_idx: raw.get_u8(),
            data_shards: raw.get_u8(),
            parity_shards: raw.get_u8(),
            reserved: raw.get_u8(),
        };
        if raw.is_empty()
            || hdr.data_shards == 0
            || (hdr.data_shards as usize) > MAX_DGRAM_DATA_SHARDS
            || (hdr.parity_shards as usize) > MAX_DGRAM_PARITY_SHARDS
            || (hdr.shard_idx as usize) >= (hdr.data_shards as usize) + (hdr.parity_shards as usize)
        {
            return None;
        }
        Some((hdr, raw))
    }

    pub fn decode_with_extensions(raw: Bytes) -> Option<DecodedVideoShard> {
        let (hdr, mut rest) = Self::decode_raw(raw)?;
        let sideband_tlvs =
            if (hdr.flags & VIDEO_FLAG_HAS_SIDEBAND_EXT) != 0 && hdr.shard_idx == 0 {
                if let Some((tlvs, tail)) = decode_video_sideband_block(rest.clone()) {
                    rest = tail;
                    tlvs
                } else {
                    Vec::new()
                }
            } else {
                Vec::new()
            };
        Some(DecodedVideoShard {
            header: hdr,
            sideband_tlvs,
            payload: rest,
        })
    }

    pub fn decode(raw: Bytes) -> Option<(Self, Bytes)> {
        let dec = Self::decode_with_extensions(raw)?;
        Some((dec.header, dec.payload))
    }
}
