//! Binary datagram wire codec for `DGRAM_AUDIO_FRAME (0x02)`.

use bytes::{Buf, BufMut, Bytes, BytesMut};

use crate::protocol::DGRAM_AUDIO_FRAME;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioFrameHeader {
    pub flags: u8,
    pub channels_mask: u16,
    pub tw_seq: u32,
    pub send_ts_us: u64,
}

impl AudioFrameHeader {
    pub const WIRE_LEN: usize = 16;

    /// Single source of truth for the 16-byte `DGRAM_AUDIO_FRAME (0x02)` wire header prefix,
    /// shared by both plain stereo/multichannel bed frames and spatial TLV sideband frames.
    #[inline]
    pub fn put_header_into(&self, buf: &mut BytesMut) {
        buf.put_u8(DGRAM_AUDIO_FRAME);
        buf.put_u8(self.flags);
        buf.put_u16_le(self.channels_mask);
        buf.put_u32_le(self.tw_seq);
        buf.put_u64_le(self.send_ts_us);
    }

    pub fn encode(&self, opus_payload: &[u8]) -> Bytes {
        let mut buf = BytesMut::with_capacity(Self::WIRE_LEN + opus_payload.len());
        self.put_header_into(&mut buf);
        buf.extend_from_slice(opus_payload);
        buf.freeze()
    }

    pub fn decode(mut raw: Bytes) -> Option<(Self, Bytes)> {
        if raw.len() < Self::WIRE_LEN || raw[0] != DGRAM_AUDIO_FRAME {
            return None;
        }
        let _tag = raw.get_u8();
        let hdr = Self {
            flags: raw.get_u8(),
            channels_mask: raw.get_u16_le(),
            tw_seq: raw.get_u32_le(),
            send_ts_us: raw.get_u64_le(),
        };
        Some((hdr, raw))
    }
}
