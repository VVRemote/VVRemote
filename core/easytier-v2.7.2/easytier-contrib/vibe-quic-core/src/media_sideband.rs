//! Video sideband TLV block codecs (`HDR10+ ST.2094-40`, `Dolby Vision RPU`, `NPU MV`),
//! strict bounds-checked `VideoAuxShardHeader (0x06)`, and bounded `VideoAuxReassembler`.

use std::collections::{HashMap, VecDeque};

use bytes::{Buf, BufMut, Bytes, BytesMut};

/// Hard `256 KiB` ceiling on `VideoAuxShardHeader::uncompressed_len` preventing OOM attacks on `0x06`.
pub const MAX_VIDEO_AUX_UNCOMPRESSED_BYTES: u32 = 262_144;
/// Maximum shards per `DGRAM_VIDEO_AUX_SHARD (0x06)` frame (`1 <= aux_total <= 256`).
pub const MAX_VIDEO_AUX_SHARDS_PER_FRAME: u16 = 256;
/// Maximum concurrently buffered incomplete `(track_id, aux_kind, frame_id)` aux frames.
pub const MAX_INFLIGHT_VIDEO_AUX_FRAMES: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoSidebandTlv {
    pub tlv_type: u8,
    pub flags: u8,
    pub value: Bytes,
}

/// Computes exact wire byte length of `encode_video_sideband_block(entries)` (`0` when `entries.is_empty()`).
pub fn encoded_video_sideband_block_len(entries: &[VideoSidebandTlv]) -> usize {
    if entries.is_empty() {
        return 0;
    }
    let mut body_len = 4usize;
    for e in entries.iter().take(255) {
        let padded_val = (e.value.len() + 3) & !3;
        if e.value.len() > u16::MAX as usize || body_len + 4 + padded_val > (u16::MAX as usize & !3)
        {
            break;
        }
        body_len += 4 + padded_val;
    }
    body_len
}

pub fn encode_video_sideband_block(entries: &[VideoSidebandTlv], out: &mut BytesMut) {
    let mut valid_count = 0u8;
    let mut body_len = 4usize;
    for e in entries.iter().take(255) {
        let padded_val = (e.value.len() + 3) & !3;
        if e.value.len() > u16::MAX as usize || body_len + 4 + padded_val > (u16::MAX as usize & !3)
        {
            break;
        }
        body_len += 4 + padded_val;
        valid_count += 1;
    }
    out.put_u16_le(body_len as u16);
    out.put_u8(valid_count);
    out.put_u8(0);
    for e in entries.iter().take(valid_count as usize) {
        let vlen = e.value.len();
        out.put_u8(e.tlv_type);
        out.put_u8(e.flags);
        out.put_u16_le(vlen as u16);
        out.extend_from_slice(&e.value);
        let pad = (4 - (vlen & 3)) & 3;
        for _ in 0..pad {
            out.put_u8(0);
        }
    }
}

pub fn decode_video_sideband_block(mut buf: Bytes) -> Option<(Vec<VideoSidebandTlv>, Bytes)> {
    if buf.len() < 4 {
        return None;
    }
    let total_block_bytes = u16::from_le_bytes([buf[0], buf[1]]) as usize;
    let count = buf[2] as usize;
    if total_block_bytes < 4 || (total_block_bytes & 3) != 0 || buf.len() < total_block_bytes {
        return None;
    }
    let mut block = buf.split_to(total_block_bytes);
    block.advance(4);
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        if block.len() < 4 {
            return None;
        }
        let tlv_type = block.get_u8();
        let flags = block.get_u8();
        let vlen = block.get_u16_le() as usize;
        let padded = (vlen + 3) & !3;
        if block.len() < padded {
            return None;
        }
        let val = block.split_to(padded).slice(0..vlen);
        entries.push(VideoSidebandTlv {
            tlv_type,
            flags,
            value: val,
        });
    }
    Some((entries, buf))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoAuxShardHeader {
    pub aux_kind: u8,
    pub track_id: u8,
    pub epoch_low8: u8,
    pub frame_id: u32,
    pub aux_idx: u16,
    pub aux_total: u16,
    pub uncompressed_len: u32,
}

impl VideoAuxShardHeader {
    pub const WIRE_LEN: usize = 16;

    #[inline]
    pub const fn is_valid_bounds(&self) -> bool {
        self.aux_total >= 1
            && self.aux_total <= MAX_VIDEO_AUX_SHARDS_PER_FRAME
            && self.aux_idx < self.aux_total
            && self.uncompressed_len <= MAX_VIDEO_AUX_UNCOMPRESSED_BYTES
    }

    pub fn encode(&self, tag_byte: u8, payload: &[u8]) -> Bytes {
        let mut buf = BytesMut::with_capacity(Self::WIRE_LEN + payload.len());
        buf.put_u8(tag_byte);
        buf.put_u8(self.aux_kind);
        buf.put_u8(self.track_id);
        buf.put_u8(self.epoch_low8);
        buf.put_u32_le(self.frame_id);
        buf.put_u16_le(self.aux_idx);
        buf.put_u16_le(self.aux_total);
        buf.put_u32_le(self.uncompressed_len);
        buf.extend_from_slice(payload);
        buf.freeze()
    }

    pub fn decode(expected_tag: u8, mut raw: Bytes) -> Option<(Self, Bytes)> {
        if raw.len() < Self::WIRE_LEN || raw[0] != expected_tag {
            return None;
        }
        let _tag = raw.get_u8();
        let hdr = Self {
            aux_kind: raw.get_u8(),
            track_id: raw.get_u8(),
            epoch_low8: raw.get_u8(),
            frame_id: raw.get_u32_le(),
            aux_idx: raw.get_u16_le(),
            aux_total: raw.get_u16_le(),
            uncompressed_len: raw.get_u32_le(),
        };
        if !hdr.is_valid_bounds() || raw.len() > MAX_VIDEO_AUX_UNCOMPRESSED_BYTES as usize {
            return None;
        }
        Some((hdr, raw))
    }
}

struct VideoAuxBucket {
    epoch_low8: u8,
    aux_total: u16,
    uncompressed_len: u32,
    received_count: u16,
    accum_bytes: usize,
    shards: Vec<Option<Bytes>>,
}

/// Bounded (`<= 8` inflight frames, `<= 256` shards/frame, `<= 256 KiB`/frame) reassembler for `0x06`.
#[derive(Default)]
pub struct VideoAuxReassembler {
    buckets: HashMap<(u8, u8, u32), VideoAuxBucket>,
    order: VecDeque<(u8, u8, u32)>,
}

impl VideoAuxReassembler {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_shard(&mut self, hdr: VideoAuxShardHeader, payload: Bytes) -> Option<Bytes> {
        if !hdr.is_valid_bounds() || payload.len() > MAX_VIDEO_AUX_UNCOMPRESSED_BYTES as usize {
            return None;
        }
        if hdr.aux_total == 1 {
            return Some(payload);
        }
        let key = (hdr.track_id, hdr.aux_kind, hdr.frame_id);
        if !self.buckets.contains_key(&key) {
            while self.order.len() >= MAX_INFLIGHT_VIDEO_AUX_FRAMES {
                if let Some(evicted) = self.order.pop_front() {
                    self.buckets.remove(&evicted);
                }
            }
            self.order.push_back(key);
            self.buckets.insert(
                key,
                VideoAuxBucket {
                    epoch_low8: hdr.epoch_low8,
                    aux_total: hdr.aux_total,
                    uncompressed_len: hdr.uncompressed_len,
                    received_count: 0,
                    accum_bytes: 0,
                    shards: vec![None; hdr.aux_total as usize],
                },
            );
        }
        let b = self.buckets.get_mut(&key)?;
        if b.epoch_low8 != hdr.epoch_low8
            || b.aux_total != hdr.aux_total
            || b.uncompressed_len != hdr.uncompressed_len
        {
            return None;
        }
        let idx = hdr.aux_idx as usize;
        if b.shards[idx].is_some() {
            return None;
        }
        let next_bytes = b.accum_bytes.checked_add(payload.len())?;
        if next_bytes > MAX_VIDEO_AUX_UNCOMPRESSED_BYTES as usize {
            self.buckets.remove(&key);
            self.order.retain(|k| *k != key);
            return None;
        }
        b.accum_bytes = next_bytes;
        b.shards[idx] = Some(payload);
        b.received_count += 1;
        if b.received_count < b.aux_total {
            return None;
        }
        let finished = self.buckets.remove(&key)?;
        self.order.retain(|k| *k != key);
        let mut out = BytesMut::with_capacity(finished.accum_bytes);
        for part in finished.shards {
            out.extend_from_slice(&part?);
        }
        Some(out.freeze())
    }
}
