//! Dual-Track Video Frame Packetizer (`VSP/1 v1.2` QUIC Framing Architecture):
//! - **Track A (`VVF1` Unidirectional QUIC Stream)**: Routes `VIDEO_FLAG_KEYFRAME` (IDR / CSD)
//!   and oversized frames (`k > 64` or sudden mid-frame `SendDatagramError::TooLarge` promotion)
//!   into a single contiguous 24B-prefixed `VVF1` buffer over `quinn` unidirectional streams.
//! - **Track B (`k <= 64` Bounded Datagram)**: Single-Allocation Scatter-Arena with dynamic
//!   RFC 8899 DPLPMTUD stripes (`VspMtuPolicy::compute_track_b_stripe_cap`: `512..=1,384 B`,
//!   clamped to `1,120 B` during unvalidated path migration) and in-place SIMD RS-FEC (`0 <= m <= 16`).
//! - **Post-Pacer / Post-RS-FEC Emission Ordering Invariant**:
//!   `tw_seq` (shared monotonically across `0x01` video shards and `0x02` audio frames) and
//!   `send_ts_us` are stamped per shard immediately prior to `chan.send_datagram(wire)` — never
//!   before RS-FEC parity generation or stream queueing — eliminating false one-way delay gradients
//!   in `TrendlineDelayDetector` and `E2eBottleneckAnalyzer`.

use std::sync::Mutex;

use bytes::{BufMut, Bytes, BytesMut};
use quinn::SendDatagramError;

use crate::dgram_video::{
    MAX_DGRAM_DATA_SHARDS, MAX_DGRAM_PARITY_SHARDS, MAX_STREAM_VIDEO_FRAME_BYTES,
    SAFE_DGRAM_STRIPE_CAP, VideoShardHeader, VideoStreamFrameHeader,
    compute_dynamic_dgram_stripe_cap,
};
use crate::media_caps::{
    VideoSidebandTlv, encode_video_sideband_block, encoded_video_sideband_block_len,
};
use crate::net_policy::VspMtuPolicy;
use crate::observability::{ObservabilityProbePacket, VideoE2eTimingExt};
use crate::protocol::{
    VIDEO_FLAG_END_OF_FRAME, VIDEO_FLAG_HAS_SIDEBAND_EXT, VIDEO_FLAG_KEYFRAME,
    VIDEO_FLAG_PARITY_SHARD,
};
pub use crate::reassembler::{
    DEFAULT_REORDER_HOLD_TIMEOUT, EARLY_SOFT_RESET_KEYFRAME_MIN_BACK, MAX_REORDER_HOLD_FRAMES,
    MAX_REPAIR_FEEDBACK_RETRIES, RECENT_DELIVERED_DEDUP_WINDOW, REPAIR_FEEDBACK_RETRY_INTERVAL,
    REPAIR_QUIESCENT_WAKEUP_GAP, REPAIR_STEADY_STATE_COOLDOWN, ReassembledVideoFrame,
    VideoFrameReassembler,
};
use crate::rs_fec::encode_systematic_parity_in_place_arena;

pub const DEFAULT_FALLBACK_MAX_DGRAM: usize = VspMtuPolicy::CONSERVATIVE_BASE_MAX_DGRAM_BYTES;
pub const UNI_VIDEO_STREAM_PRIORITY: i32 = 100;
pub(crate) const MIN_SAFE_STRIPE_BYTES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UniVideoStreamMeta {
    pub track_id: u8,
    pub media_epoch_low4: u8,
    pub frame_id: u32,
    pub flags: u8,
}

pub trait DatagramChannel {
    fn input_echo(&self) -> crate::input_timing::InputEcho { Default::default() }
    fn max_datagram_size(&self) -> Option<usize>;
    fn send_datagram(&self, data: Bytes) -> Result<(), SendDatagramError>;
    // Snapshot only. Audio and input can enqueue concurrently.
    fn datagram_space(&self) -> usize { usize::MAX }

    /// Returns `true` while an unvalidated path-migration clamp is active (restricting Track-B
    /// stripes to `<= VspMtuPolicy::SAFE_DGRAM_STRIPE_CAP = 1,120 B`).
    #[inline]
    fn is_migration_clamped(&self) -> bool {
        false
    }

    /// Transmits a reliable frame (anchor, large payload or datagram pressure),
    /// returning `Ok(true)` when queued/transmitted or `Ok(false)` when dropped by anti-livelock guard.
    fn send_uni_video_stream(
        &self,
        vvf1_frame: Bytes,
        _meta: UniVideoStreamMeta,
        probe: Option<ObservabilityProbePacket>,
    ) -> Result<bool, String> {
        self.send_datagram(vvf1_frame)
            .map_err(|e| format!("send_uni_video_stream fallback failed: {}", e))?;
        if let Some(p) = probe {
            let _ = self.send_datagram(p.encode());
        }
        Ok(true)
    }
}

impl DatagramChannel for quinn::Connection {
    #[inline]
    fn datagram_space(&self) -> usize { self.datagram_send_buffer_space() }

    fn max_datagram_size(&self) -> Option<usize> {
        quinn::Connection::max_datagram_size(self)
    }

    #[inline]
    fn send_datagram(&self, data: Bytes) -> Result<(), SendDatagramError> {
        quinn::Connection::send_datagram(self, data)
    }

    fn send_uni_video_stream(
        &self,
        vvf1_frame: Bytes,
        _meta: UniVideoStreamMeta,
        probe: Option<ObservabilityProbePacket>,
    ) -> Result<bool, String> {
        let conn = self.clone();
        let fut = async move {
            if let Ok(mut send) = conn.open_uni().await {
                let _ = send.set_priority(UNI_VIDEO_STREAM_PRIORITY);
                if send.write_all(&vvf1_frame).await.is_ok() {
                    let _ = send.finish();
                    if let Some(p) = probe {
                        let _ = conn.send_datagram(p.encode());
                    }
                }
            }
        };
        if let Ok(h) = tokio::runtime::Handle::try_current() {
            h.spawn(fut);
        } else {
            crate::vibe_runtime().spawn(fut);
        }
        Ok(true)
    }
}

struct MultiSliceScatterCursor<'a> {
    sideband: &'a [u8],
    len_4b: [u8; 4],
    raw_slices: &'a [&'a [u8]],
    stage: u8,
    slice_idx: usize,
    off: usize,
}

impl<'a> MultiSliceScatterCursor<'a> {
    #[inline]
    fn new(sideband: &'a [u8], raw_len: u32, raw_slices: &'a [&'a [u8]]) -> Self {
        Self {
            sideband,
            len_4b: raw_len.to_le_bytes(),
            raw_slices,
            stage: 0,
            slice_idx: 0,
            off: 0,
        }
    }

    #[inline]
    fn put_stripe_into(&mut self, arena: &mut BytesMut, s_stripe: usize) {
        let mut rem = s_stripe;
        while rem > 0 {
            match self.stage {
                0 => {
                    if self.off >= self.sideband.len() {
                        self.stage = 1;
                        self.off = 0;
                        continue;
                    }
                    let take = (self.sideband.len() - self.off).min(rem);
                    arena.extend_from_slice(&self.sideband[self.off..self.off + take]);
                    self.off += take;
                    rem -= take;
                }
                1 => {
                    if self.off >= 4 {
                        self.stage = 2;
                        self.off = 0;
                        continue;
                    }
                    let take = (4 - self.off).min(rem);
                    arena.extend_from_slice(&self.len_4b[self.off..self.off + take]);
                    self.off += take;
                    rem -= take;
                }
                _ => {
                    if self.slice_idx >= self.raw_slices.len() {
                        break;
                    }
                    let seg = self.raw_slices[self.slice_idx];
                    if self.off >= seg.len() {
                        self.slice_idx += 1;
                        self.off = 0;
                        continue;
                    }
                    let take = (seg.len() - self.off).min(rem);
                    arena.extend_from_slice(&seg[self.off..self.off + take]);
                    self.off += take;
                    rem -= take;
                }
            }
        }
        if rem > 0 {
            arena.put_bytes(0, rem);
        }
    }
}

#[inline]
pub(crate) fn compute_dgram_parity_count(k: usize, fec_pct: u8, min_parity: usize) -> usize {
    debug_assert!((1..=MAX_DGRAM_DATA_SHARDS).contains(&k));
    let from_pct = if fec_pct == 0 {
        0
    } else {
        (k * (fec_pct as usize)).div_ceil(100).max(1)
    };
    from_pct.max(min_parity).min(MAX_DGRAM_PARITY_SHARDS)
}

#[derive(Debug, Clone)]
pub struct PacketizeFrameInput<'a> {
    pub track_id: u8,
    pub media_epoch: u32,
    pub frame_id: u32,
    pub base_flags: u8,
    pub mark_slot: u8,
    pub ref_slot: u8,
    pub fec_pct: u8,
    pub min_parity_shards: usize,
    pub sideband_tlvs: &'a [VideoSidebandTlv],
    pub raw_slices: &'a [&'a [u8]],
    pub host_timing_probe: Option<VideoE2eTimingExt>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PacketizeFrameStats {
    pub used_uni_stream: bool,
    pub total_data_shards: usize,
    pub total_parity_shards: usize,
    pub total_wire_bytes: usize,
    pub timing_probe_emitted: bool,
}

/// One writer at the connection's actual admission point. No lock is held
/// during packetization, FEC, AEC bookkeeping, congestion control or awaits.
/// A rejected send does not create a phantom gap in the loss estimator.
pub struct MediaSequence(Mutex<u32>);

impl MediaSequence {
    pub const fn new(first: u32) -> Self {
        Self(Mutex::new(first))
    }

    #[inline]
    pub(crate) fn enqueue<T, E>(&self, send: impl FnOnce(u32) -> Result<T, E>) -> Result<T, E> {
        let mut next = self.0.lock().unwrap();
        let result = send(*next)?;
        *next = next.wrapping_add(1);
        Ok(result)
    }
}

#[cfg(test)]
mod media_sequence_tests {
    use super::MediaSequence;
    use std::sync::Mutex;
    #[test]
    fn concurrent_writers_commit_in_order_and_failures_leave_no_gaps() {
        let first = u32::MAX - 900;
        let seq = MediaSequence::new(first);
        let results = Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for i in 0..500 {
                        if i % 5 == 0 {
                            let _: Result<(), ()> = seq.enqueue(|_| Err(()));
                        }
                        seq.enqueue(|n| {
                            std::thread::yield_now();
                            results.lock().unwrap().push(n);
                            Ok::<(), ()>(())
                        }).unwrap();
                    }
                });
            }
        });
        let got = results.into_inner().unwrap();
        assert_eq!(got.len(), 2000);
        for (idx, n) in got.into_iter().enumerate() {
            assert_eq!(n, first.wrapping_add(idx as u32));
        }
    }
}

pub struct VideoPacketizer;

impl VideoPacketizer {
    fn emit_via_uni_stream<C: DatagramChannel>(
        chan: &C,
        send_ts_us: u64,
        epoch_and_ltr: u8,
        clean_base: u8,
        input: &PacketizeFrameInput<'_>,
    ) -> Result<PacketizeFrameStats, String> {
        let stream_hdr = VideoStreamFrameHeader {
            flags: clean_base | VIDEO_FLAG_END_OF_FRAME,
            track_id: input.track_id,
            epoch_and_ltr,
            reserved: 0,
            frame_id: input.frame_id,
            payload_len: 0,
            send_ts_us,
        };
        let vvf1_bytes = stream_hdr.encode_frame_slices(input.sideband_tlvs, input.raw_slices)?;
        let wire_len = vvf1_bytes.len();
        let probe = input.host_timing_probe.map(|timing| ObservabilityProbePacket {
            track_id: input.track_id,
            flags: u16::from(clean_base | VIDEO_FLAG_END_OF_FRAME) | ((input.media_epoch as u16 & 15) << 8),
            input: chan.input_echo(),
            frame_id: input.frame_id,
            server_eof_send_ts_us: send_ts_us,
            timing,
        });
        let probe_len = probe.as_ref().map_or(0, ObservabilityProbePacket::wire_len);
        let meta = UniVideoStreamMeta {
            track_id: input.track_id,
            media_epoch_low4: (input.media_epoch & 0x0F) as u8,
            frame_id: input.frame_id,
            flags: clean_base | VIDEO_FLAG_END_OF_FRAME,
        };
        let sent = chan.send_uni_video_stream(vvf1_bytes, meta, probe)?;
        Ok(PacketizeFrameStats {
            used_uni_stream: true,
            total_data_shards: wire_len.div_ceil(SAFE_DGRAM_STRIPE_CAP).max(1),
            total_parity_shards: 0,
            total_wire_bytes: if sent { wire_len + probe_len } else { 0 },
            timing_probe_emitted: sent && input.host_timing_probe.is_some(),
        })
    }

    pub fn send_frame<C: DatagramChannel>(
        chan: &C,
        tw_seq_counter: &MediaSequence,
        now_us_fn: impl Fn() -> u64,
        input: &PacketizeFrameInput<'_>,
    ) -> Result<PacketizeFrameStats, String> {
        let raw_len: usize = input.raw_slices.iter().map(|s| s.len()).sum();
        if raw_len > MAX_STREAM_VIDEO_FRAME_BYTES as usize {
            return Err(format!(
                "frame size {} bytes exceeds MAX_STREAM_VIDEO_FRAME_BYTES ({})",
                raw_len, MAX_STREAM_VIDEO_FRAME_BYTES
            ));
        }

        let epoch_and_ltr =
            VideoShardHeader::pack_epoch_ltr(input.media_epoch, input.mark_slot, input.ref_slot);
        let clean_base = input.base_flags
            & !(VIDEO_FLAG_END_OF_FRAME | VIDEO_FLAG_PARITY_SHARD | VIDEO_FLAG_HAS_SIDEBAND_EXT);
        let sideband_bytes = encoded_video_sideband_block_len(input.sideband_tlvs);

        let raw_max_dgram = chan
            .max_datagram_size()
            .unwrap_or(DEFAULT_FALLBACK_MAX_DGRAM);
        let s_max = if raw_max_dgram < VideoShardHeader::WIRE_LEN + VspMtuPolicy::MIN_DGRAM_STRIPE_CAP
        {
            (raw_max_dgram.saturating_sub(VideoShardHeader::WIRE_LEN) & !3)
                .max(MIN_SAFE_STRIPE_BYTES)
        } else {
            compute_dynamic_dgram_stripe_cap(raw_max_dgram, chan.is_migration_clamped())
        };
        let l_fec = sideband_bytes + 4 + raw_len;
        let k = l_fec.div_ceil(s_max).max(1);

        // Track A routing: ALL keyframes (IDR / CSD) or oversized (`k > 64`) frames use `VVF1` uni-stream.
        if (clean_base & VIDEO_FLAG_KEYFRAME) != 0 || k > MAX_DGRAM_DATA_SHARDS {
            return Self::emit_via_uni_stream(
                chan,
                now_us_fn(),
                epoch_and_ltr,
                clean_base,
                input,
            );
        }

        // Track B routing: Single-block (`1 <= k <= 64`, `0 <= m <= 16`) Scatter-Arena Datagram.
        let m = compute_dgram_parity_count(k, input.fec_pct, input.min_parity_shards);
        let s_stripe = l_fec.div_ceil(k).max(1);
        let wire_stride = VideoShardHeader::WIRE_LEN + s_stripe;
        let total_shards = k + m;
        // Check the entire train, including parity, before allocating the
        // scatter arena or spending a sequence number. Enqueuing a prefix
        // into a full Quinn buffer could evict an earlier reference.
        // Quinn reports capacity for one datagram. The remaining queue
        // entries each store another Bytes handle (quinn-proto 0.11).
        let train_bytes = total_shards * wire_stride
            + (total_shards - 1) * std::mem::size_of::<Bytes>();
        if train_bytes > chan.datagram_space() {
            return Self::emit_via_uni_stream(chan, now_us_fn(), epoch_and_ltr, clean_base, input);
        }

        let mut encoded_sb = BytesMut::new();
        if sideband_bytes > 0 {
            encoded_sb.reserve(sideband_bytes);
            encode_video_sideband_block(input.sideband_tlvs, &mut encoded_sb);
        }

        let mut arena = BytesMut::with_capacity(total_shards * wire_stride);
        let mut cursor = MultiSliceScatterCursor::new(&encoded_sb, raw_len as u32, input.raw_slices);
        for _ in 0..k {
            arena.put_bytes(0, VideoShardHeader::WIRE_LEN);
            cursor.put_stripe_into(&mut arena, s_stripe);
        }
        if m > 0 {
            arena.put_bytes(0, m * wire_stride);
            encode_systematic_parity_in_place_arena(
                &mut arena,
                k,
                m,
                wire_stride,
                VideoShardHeader::WIRE_LEN,
                s_stripe,
            );
        }

        let mut dgram_flags = clean_base | VIDEO_FLAG_END_OF_FRAME;
        if sideband_bytes > 0 {
            dgram_flags |= VIDEO_FLAG_HAS_SIDEBAND_EXT;
        }
        let mut last_send_ts_us = now_us_fn();
        let mut total_wire_bytes = 0usize;
        let mut sent_parity = 0usize;

        for shard_pos in 0..total_shards {
            let is_parity = shard_pos >= k;
            let mut wire = arena.split_to(wire_stride);
            let flags = if is_parity { dgram_flags | VIDEO_FLAG_PARITY_SHARD } else { dgram_flags };
            let result = tw_seq_counter.enqueue(|tw_seq| {
                last_send_ts_us = now_us_fn();
                VideoShardHeader {
                    flags,
                    epoch_and_ltr,
                    track_id: input.track_id,
                    tw_seq,
                    send_ts_us: last_send_ts_us,
                    frame_id: input.frame_id,
                    shard_idx: shard_pos as u8,
                    data_shards: k as u8,
                    parity_shards: m as u8,
                    reserved: 0,
                }.write_into_slice(&mut wire[..VideoShardHeader::WIRE_LEN]);
                chan.send_datagram(wire.freeze())
            });
            match result {
                Ok(()) => {
                    total_wire_bytes += wire_stride;
                    if is_parity {
                        sent_parity += 1;
                    }
                }
                Err(SendDatagramError::TooLarge) if is_parity => {
                    break;
                }
                Err(SendDatagramError::TooLarge) => {
                    return Self::emit_via_uni_stream(
                        chan,
                        now_us_fn(),
                        epoch_and_ltr,
                        clean_base,
                        input,
                    );
                }
                Err(e) => {
                    return Err(format!("VideoPacketizer send_datagram failed: {}", e));
                }
            }
        }

        let mut timing_probe_emitted = false;
        if let Some(timing) = input.host_timing_probe {
            let probe = ObservabilityProbePacket {
                track_id: input.track_id,
                flags: u16::from(clean_base | VIDEO_FLAG_END_OF_FRAME) | ((input.media_epoch as u16 & 15) << 8),
                input: chan.input_echo(),
                frame_id: input.frame_id,
                server_eof_send_ts_us: last_send_ts_us,
                timing,
            };
            let encoded = probe.encode();
            let probe_len = encoded.len();
            if chan.send_datagram(encoded).is_ok() {
                total_wire_bytes += probe_len;
                timing_probe_emitted = true;
            }
        }

        Ok(PacketizeFrameStats {
            used_uni_stream: false,
            total_data_shards: k,
            total_parity_shards: sent_parity,
            total_wire_bytes,
            timing_probe_emitted,
        })
    }
}
