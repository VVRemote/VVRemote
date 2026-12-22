//! Binary datagram wire codec for orthogonal multi-track `DGRAM_TRANSPORT_FEEDBACK (0x04)`:
//! - **Wire Layout (`12 + 22 * N + 12 * T` bytes)**:
//!   `[12 B Connection Header][N * 22 B PacketArrivalSample][T * 12 B TrackDecodeFeedbackBlock]`.
//! - **Joint `(N, T, max_dgram)` Budget (`VspMtuPolicy::compute_feedback_sample_cap`)**:
//!   Clamps `T` to `1..=16` unique track blocks first, then caps `N <= min(48, (min(max_dgram, 1144) - (12 + 12*T)) / 22)`
//!   (preferring the `N` newest arrival samples) so multi-display feedback never exceeds the
//!   `1,200 B` QUIC MTU floor even during unvalidated path migration.
//! - **Dual-Slot Hardware LTR Sync & Saturating Decode Telemetry**:
//!   Packs `LTR_CTRL_AUTHORITATIVE_STATE (0x10)` + `bits[3:2]` `valid_slots_low2` and saturates
//!   `u32` decode microseconds at `u16::MAX (65,535 µs)` to prevent `> 65.5 ms` stalls from wrapping.

use bytes::{Buf, BufMut, Bytes, BytesMut};

use crate::net_policy::VspMtuPolicy;
use crate::protocol::DGRAM_TRANSPORT_FEEDBACK;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PacketArrivalSample {
    pub tw_seq: u32,
    pub send_ts_us: u64,
    pub recv_ts_us: u64,
    pub wire_bytes: u16,
}

/// 12-byte per-display-track hardware decoder & DPB LTR feedback block.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TrackDecodeFeedbackBlock {
    pub track_id: u8,
    pub ltr_control_byte: u8,
    pub avg_decode_time_us: u16,
    pub last_acked_ltr_frame_id: u32,
    pub last_decoded_frame_id: u32,
}

impl TrackDecodeFeedbackBlock {
    pub const WIRE_LEN: usize = VspMtuPolicy::FEEDBACK_TRACK_BLOCK_BYTES;

    /// Saturating `u32 -> u16` microsecond conversion (`65,535 µs` ceiling) so `> 65.5 ms` hardware
    /// decode stalls never wrap modulo `65536` to a tiny number and mislead `VibeGCC`.
    #[inline]
    pub const fn saturating_decode_time_u16(decode_time_us: u32) -> u16 {
        if decode_time_us > u16::MAX as u32 {
            u16::MAX
        } else {
            decode_time_us as u16
        }
    }

    #[inline]
    pub const fn requests_ltr_repair(&self) -> bool {
        (self.ltr_control_byte & TransportFeedbackPacket::LTR_CTRL_REQUEST_REPAIR) != 0
    }

    #[inline]
    pub const fn has_decoded_frame(&self) -> bool {
        (self.ltr_control_byte & TransportFeedbackPacket::LTR_CTRL_HAS_DECODED_FRAME) != 0
    }

    #[inline]
    pub const fn is_authoritative_ltr_state(&self) -> bool {
        (self.ltr_control_byte & TransportFeedbackPacket::LTR_CTRL_AUTHORITATIVE_STATE) != 0
    }

    #[inline]
    pub const fn has_explicit_acked_ltr_flag(&self) -> bool {
        (self.ltr_control_byte & TransportFeedbackPacket::LTR_CTRL_HAS_ACKED_LTR) != 0
    }

    #[inline]
    pub const fn has_acked_ltr(&self) -> bool {
        if self.is_authoritative_ltr_state() {
            self.has_explicit_acked_ltr_flag()
        } else {
            self.has_explicit_acked_ltr_flag() || self.last_acked_ltr_frame_id > 0
        }
    }

    #[inline]
    pub const fn acked_ltr_slot(&self) -> u8 {
        self.ltr_control_byte & TransportFeedbackPacket::LTR_CTRL_SLOT_MASK
    }

    #[inline]
    pub const fn valid_ltr_slots_low2(&self) -> u8 {
        (self.ltr_control_byte & TransportFeedbackPacket::LTR_CTRL_VALID_SLOTS_MASK)
            >> TransportFeedbackPacket::LTR_CTRL_VALID_SLOTS_SHIFT
    }
}

/// Orthogonal Multi-Track Transport Feedback Datagram (`DGRAM_TRANSPORT_FEEDBACK = 0x04`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TransportFeedbackPacket {
    pub feedback_seq: u32,
    pub received_packets_window: u16,
    pub lost_packets_window: u16,
    pub decoder_pending_frames: u8,
    pub track_id: u8,
    pub ltr_control_byte: u8,
    pub avg_decode_time_us: u16,
    pub last_acked_ltr_frame_id: u32,
    pub last_decoded_frame_id: u32,
    pub samples: Vec<PacketArrivalSample>,
    pub extra_track_blocks: Vec<TrackDecodeFeedbackBlock>,
}

impl TransportFeedbackPacket {
    pub const CONN_HEADER_LEN: usize = VspMtuPolicy::FEEDBACK_CONN_HEADER_BYTES;
    pub const TRACK_BLOCK_LEN: usize = TrackDecodeFeedbackBlock::WIRE_LEN;
    pub const HEADER_LEN: usize = Self::CONN_HEADER_LEN + Self::TRACK_BLOCK_LEN;
    pub const SAMPLE_LEN: usize = VspMtuPolicy::FEEDBACK_SAMPLE_BYTES;
    pub const MAX_SAMPLES_PER_PACKET: usize = VspMtuPolicy::MAX_FEEDBACK_SAMPLES;
    pub const MAX_TRACK_BLOCKS: usize = VspMtuPolicy::MAX_FEEDBACK_TRACK_BLOCKS;
    /// Safe QUIC `1,200 B` MTU floor datagram payload budget (`12 + 22*N + 12*T <= 1,144`).
    pub const MAX_SAFE_FEEDBACK_BYTES: usize = VspMtuPolicy::CONSERVATIVE_BASE_MAX_DGRAM_BYTES;
    const MULTITRACK_LAYOUT_MARKER: u8 = 0x80;

    pub const LTR_CTRL_REQUEST_REPAIR: u8 = 0x80;
    pub const LTR_CTRL_HAS_DECODED_FRAME: u8 = 0x40;
    pub const LTR_CTRL_HAS_ACKED_LTR: u8 = 0x20;
    pub const LTR_CTRL_AUTHORITATIVE_STATE: u8 = 0x10;
    pub const LTR_CTRL_VALID_SLOTS_SHIFT: u8 = 2;
    pub const LTR_CTRL_VALID_SLOTS_MASK: u8 = 0x0C;
    pub const LTR_CTRL_SLOT_MASK: u8 = 0x03;

    #[inline]
    pub const fn saturating_decode_time_u16(decode_time_us: u32) -> u16 {
        TrackDecodeFeedbackBlock::saturating_decode_time_u16(decode_time_us)
    }

    #[inline]
    pub const fn pack_ltr_control_v12(
        request_repair: bool,
        has_decoded_frame: bool,
        has_acked_ltr: bool,
        acked_slot: u8,
    ) -> u8 {
        (if request_repair {
            Self::LTR_CTRL_REQUEST_REPAIR
        } else {
            0
        }) | (if has_decoded_frame {
            Self::LTR_CTRL_HAS_DECODED_FRAME
        } else {
            0
        }) | (if has_acked_ltr {
            Self::LTR_CTRL_HAS_ACKED_LTR
        } else {
            0
        }) | (acked_slot & Self::LTR_CTRL_SLOT_MASK)
    }

    #[inline]
    pub const fn pack_ltr_control_v12_auth(
        request_repair: bool,
        has_decoded_frame: bool,
        has_acked_ltr: bool,
        acked_slot: u8,
    ) -> u8 {
        let implied_mask = if has_acked_ltr && (acked_slot & Self::LTR_CTRL_SLOT_MASK) < 2 {
            1u8 << (acked_slot & Self::LTR_CTRL_SLOT_MASK)
        } else {
            0
        };
        Self::pack_ltr_control_v12_auth_with_mask(
            request_repair,
            has_decoded_frame,
            has_acked_ltr,
            acked_slot,
            implied_mask,
        )
    }

    #[inline]
    pub const fn pack_ltr_control_v12_auth_with_mask(
        request_repair: bool,
        has_decoded_frame: bool,
        has_acked_ltr: bool,
        acked_slot: u8,
        valid_slots_low2: u8,
    ) -> u8 {
        let implied = if has_acked_ltr && (acked_slot & Self::LTR_CTRL_SLOT_MASK) < 2 {
            1u8 << (acked_slot & Self::LTR_CTRL_SLOT_MASK)
        } else {
            0
        };
        let mask_bits = ((valid_slots_low2 | implied) & 0x03) << Self::LTR_CTRL_VALID_SLOTS_SHIFT;
        Self::pack_ltr_control_v12(request_repair, has_decoded_frame, has_acked_ltr, acked_slot)
            | Self::LTR_CTRL_AUTHORITATIVE_STATE
            | mask_bits
    }

    #[inline]
    pub const fn primary_track_block(&self) -> TrackDecodeFeedbackBlock {
        TrackDecodeFeedbackBlock {
            track_id: self.track_id,
            ltr_control_byte: self.ltr_control_byte,
            avg_decode_time_us: self.avg_decode_time_us,
            last_acked_ltr_frame_id: self.last_acked_ltr_frame_id,
            last_decoded_frame_id: self.last_decoded_frame_id,
        }
    }

    #[inline]
    fn collect_unique_blocks_stack(
        &self,
        out: &mut [TrackDecodeFeedbackBlock; Self::MAX_TRACK_BLOCKS],
    ) -> usize {
        let mut seen = [0u64; 4];
        let primary = self.primary_track_block();
        seen[(primary.track_id >> 6) as usize] |= 1u64 << (primary.track_id & 63);
        out[0] = primary;
        let mut count = 1usize;
        for blk in &self.extra_track_blocks {
            if count >= Self::MAX_TRACK_BLOCKS {
                break;
            }
            let word = (blk.track_id >> 6) as usize;
            let bit = 1u64 << (blk.track_id & 63);
            if (seen[word] & bit) == 0 {
                seen[word] |= bit;
                out[count] = *blk;
                count += 1;
            }
        }
        count
    }

    #[inline]
    pub fn for_each_track_block(&self, mut f: impl FnMut(TrackDecodeFeedbackBlock)) {
        let mut stack_blocks = [TrackDecodeFeedbackBlock::default(); Self::MAX_TRACK_BLOCKS];
        let count = self.collect_unique_blocks_stack(&mut stack_blocks);
        for blk in &stack_blocks[..count] {
            f(*blk);
        }
    }

    pub fn track_blocks(&self) -> Vec<TrackDecodeFeedbackBlock> {
        let mut stack_blocks = [TrackDecodeFeedbackBlock::default(); Self::MAX_TRACK_BLOCKS];
        let count = self.collect_unique_blocks_stack(&mut stack_blocks);
        stack_blocks[..count].to_vec()
    }

    #[inline]
    pub const fn requests_ltr_repair(&self) -> bool {
        (self.ltr_control_byte & Self::LTR_CTRL_REQUEST_REPAIR) != 0
    }

    #[inline]
    pub const fn has_decoded_frame(&self) -> bool {
        (self.ltr_control_byte & Self::LTR_CTRL_HAS_DECODED_FRAME) != 0
    }

    #[inline]
    pub const fn is_authoritative_ltr_state(&self) -> bool {
        (self.ltr_control_byte & Self::LTR_CTRL_AUTHORITATIVE_STATE) != 0
    }

    #[inline]
    pub const fn has_explicit_acked_ltr_flag(&self) -> bool {
        (self.ltr_control_byte & Self::LTR_CTRL_HAS_ACKED_LTR) != 0
    }

    #[inline]
    pub const fn has_acked_ltr(&self) -> bool {
        if self.is_authoritative_ltr_state() {
            self.has_explicit_acked_ltr_flag()
        } else {
            self.has_explicit_acked_ltr_flag() || self.last_acked_ltr_frame_id > 0
        }
    }

    #[inline]
    pub const fn acked_ltr_slot(&self) -> u8 {
        self.ltr_control_byte & Self::LTR_CTRL_SLOT_MASK
    }

    #[inline]
    pub const fn valid_ltr_slots_low2(&self) -> u8 {
        (self.ltr_control_byte & Self::LTR_CTRL_VALID_SLOTS_MASK)
            >> Self::LTR_CTRL_VALID_SLOTS_SHIFT
    }

    /// Joint `(N, T, max_dgram_payload)` bounded encoder delegating sample cap calculation to
    /// `VspMtuPolicy::compute_feedback_sample_cap` so `12 + 22 * N + 12 * T <= min(max_dgram, 1,144)`.
    pub fn encode_bounded(&self, max_dgram_payload: usize) -> Bytes {
        let mut stack_blocks = [TrackDecodeFeedbackBlock::default(); Self::MAX_TRACK_BLOCKS];
        let track_count = self
            .collect_unique_blocks_stack(&mut stack_blocks)
            .clamp(1, Self::MAX_TRACK_BLOCKS);
        let fixed_bytes = Self::CONN_HEADER_LEN + track_count * Self::TRACK_BLOCK_LEN;
        let max_samples = VspMtuPolicy::compute_feedback_sample_cap(track_count, max_dgram_payload);
        let sample_count = self.samples.len().min(max_samples);
        let sample_start = self.samples.len().saturating_sub(sample_count);

        let mut buf = BytesMut::with_capacity(fixed_bytes + sample_count * Self::SAMPLE_LEN);
        buf.put_u8(DGRAM_TRANSPORT_FEEDBACK);
        buf.put_u8(Self::MULTITRACK_LAYOUT_MARKER | (track_count as u8));
        buf.put_u32_le(self.feedback_seq);
        buf.put_u16_le(self.received_packets_window);
        buf.put_u16_le(self.lost_packets_window);
        buf.put_u8(sample_count as u8);
        buf.put_u8(self.decoder_pending_frames);

        for s in &self.samples[sample_start..] {
            buf.put_u32_le(s.tw_seq);
            buf.put_u64_le(s.send_ts_us);
            buf.put_u64_le(s.recv_ts_us);
            buf.put_u16_le(s.wire_bytes);
        }
        for blk in &stack_blocks[..track_count] {
            buf.put_u8(blk.track_id);
            buf.put_u8(blk.ltr_control_byte);
            buf.put_u16_le(blk.avg_decode_time_us);
            buf.put_u32_le(blk.last_acked_ltr_frame_id);
            buf.put_u32_le(blk.last_decoded_frame_id);
        }
        buf.freeze()
    }

    #[inline]
    pub fn encode(&self) -> Bytes {
        self.encode_bounded(Self::MAX_SAFE_FEEDBACK_BYTES)
    }

    pub fn decode(mut raw: Bytes) -> Option<Self> {
        if raw.len() < Self::HEADER_LEN || raw[0] != DGRAM_TRANSPORT_FEEDBACK {
            return None;
        }
        let _tag = raw.get_u8();
        let second = raw.get_u8();
        if (second & Self::MULTITRACK_LAYOUT_MARKER) == 0 {
            return None;
        }
        let track_count = (second & 0x7F) as usize;
        if track_count == 0 || track_count > Self::MAX_TRACK_BLOCKS || raw.len() < 10 {
            return None;
        }
        let feedback_seq = raw.get_u32_le();
        let received_packets_window = raw.get_u16_le();
        let lost_packets_window = raw.get_u16_le();
        let sample_count = raw.get_u8() as usize;
        let decoder_pending_frames = raw.get_u8();
        if sample_count > Self::MAX_SAMPLES_PER_PACKET {
            return None;
        }

        let needed = sample_count
            .checked_mul(Self::SAMPLE_LEN)?
            .checked_add(track_count.checked_mul(Self::TRACK_BLOCK_LEN)?)?;
        if raw.len() < needed {
            return None;
        }
        let mut samples = Vec::with_capacity(sample_count);
        for _ in 0..sample_count {
            samples.push(PacketArrivalSample {
                tw_seq: raw.get_u32_le(),
                send_ts_us: raw.get_u64_le(),
                recv_ts_us: raw.get_u64_le(),
                wire_bytes: raw.get_u16_le(),
            });
        }
        let primary = TrackDecodeFeedbackBlock {
            track_id: raw.get_u8(),
            ltr_control_byte: raw.get_u8(),
            avg_decode_time_us: raw.get_u16_le(),
            last_acked_ltr_frame_id: raw.get_u32_le(),
            last_decoded_frame_id: raw.get_u32_le(),
        };
        let mut extra_track_blocks = Vec::with_capacity(track_count.saturating_sub(1));
        for _ in 1..track_count {
            extra_track_blocks.push(TrackDecodeFeedbackBlock {
                track_id: raw.get_u8(),
                ltr_control_byte: raw.get_u8(),
                avg_decode_time_us: raw.get_u16_le(),
                last_acked_ltr_frame_id: raw.get_u32_le(),
                last_decoded_frame_id: raw.get_u32_le(),
            });
        }
        Some(Self {
            feedback_seq,
            received_packets_window,
            lost_packets_window,
            decoder_pending_frames,
            track_id: primary.track_id,
            ltr_control_byte: primary.ltr_control_byte,
            avg_decode_time_us: primary.avg_decode_time_us,
            last_acked_ltr_frame_id: primary.last_acked_ltr_frame_id,
            last_decoded_frame_id: primary.last_decoded_frame_id,
            samples,
            extra_track_blocks,
        })
    }
}
