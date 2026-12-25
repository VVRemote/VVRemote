//! Static Single-Block (`1 <= k <= 64`, `0 <= m <= 16`) `DatagramFrameBucket` & `FrameBucketTable`
//! (`VSP/1 v1.2` Dual-Track QUIC Framing Simplification).
//!
//! Replaces nested `HashMap<u8, SliceBucket>`, `u128` multi-slice masks, `Vec::resize`, and
//! `supersede_geometry` with fixed `u64` data + `u16` parity bitmasks and strict post-FEC
//! `pad_len < stripe_len` envelope validation.

use std::collections::HashMap;

use bytes::{Bytes, BytesMut};

use crate::dgram_video::{MAX_DGRAM_DATA_SHARDS, MAX_DGRAM_PARITY_SHARDS, VideoShardHeader};
use crate::media_caps::{VideoSidebandTlv, decode_video_sideband_block};
use crate::protocol::{
    VIDEO_FLAG_END_OF_FRAME, VIDEO_FLAG_HAS_SIDEBAND_EXT, VIDEO_FLAG_KEYFRAME,
    VIDEO_FLAG_PARITY_SHARD,
};
use crate::reasm_order_gate::TrackDecodeOrderGate;
use crate::reassembler::{EARLY_SOFT_RESET_KEYFRAME_MIN_BACK, ReassembledVideoFrame};
use crate::rs_fec::reconstruct_systematic_bytes;
use crate::seq_arith::{epoch4_is_newer, seq_gt_u32};

pub(crate) const MAX_REASM_INFLIGHT_FRAMES: usize = 16;

pub(crate) struct DatagramFrameBucket {
    pub media_epoch_low4: u8,
    pub accum_flags: u8,
    pub mark_slot: u8,
    pub ref_slot: u8,
    pub k: u8,
    pub m: u8,
    pub stripe_len: usize,
    pub has_sideband: bool,
    pub data_mask: u64,
    pub parity_mask: u16,
    pub data_slots: [Option<Bytes>; MAX_DGRAM_DATA_SHARDS],
    pub parity_slots: [Option<Bytes>; MAX_DGRAM_PARITY_SHARDS],
}

impl DatagramFrameBucket {
    pub fn new(hdr: &VideoShardHeader, stripe_len: usize) -> Self {
        Self {
            media_epoch_low4: hdr.media_epoch_low4(),
            accum_flags: (hdr.flags & !VIDEO_FLAG_PARITY_SHARD) | VIDEO_FLAG_END_OF_FRAME,
            mark_slot: hdr.mark_slot(),
            ref_slot: hdr.ref_slot(),
            k: hdr.data_shards,
            m: hdr.parity_shards.min(MAX_DGRAM_PARITY_SHARDS as u8),
            stripe_len,
            has_sideband: (hdr.flags & VIDEO_FLAG_HAS_SIDEBAND_EXT) != 0,
            data_mask: 0,
            parity_mask: 0,
            data_slots: std::array::from_fn(|_| None),
            parity_slots: std::array::from_fn(|_| None),
        }
    }

    pub fn insert_and_try_recover(
        &mut self,
        hdr: &VideoShardHeader,
        stripe: Bytes,
    ) -> Option<(Vec<VideoSidebandTlv>, Bytes)> {
        let pkt_has_sideband = (hdr.flags & VIDEO_FLAG_HAS_SIDEBAND_EXT) != 0;
        if hdr.parity_shards as usize > MAX_DGRAM_PARITY_SHARDS {
            return None;
        }
        if hdr.data_shards != self.k
            || stripe.len() != self.stripe_len
            || hdr.media_epoch_low4() != self.media_epoch_low4
            || hdr.parity_shards != self.m
            || hdr.mark_slot() != self.mark_slot
            || hdr.ref_slot() != self.ref_slot
            || pkt_has_sideband != self.has_sideband
        {
            return None;
        }
        self.accum_flags |= (hdr.flags & !VIDEO_FLAG_PARITY_SHARD) | VIDEO_FLAG_END_OF_FRAME;

        let k = self.k as usize;
        let idx = hdr.shard_idx as usize;
        let is_parity_flagged = (hdr.flags & VIDEO_FLAG_PARITY_SHARD) != 0;
        if idx < k {
            if is_parity_flagged {
                return None;
            }
            let bit = 1u64 << idx;
            if (self.data_mask & bit) != 0 {
                return None;
            }
            self.data_mask |= bit;
            self.data_slots[idx] = Some(stripe);
        } else {
            let p_idx = idx - k;
            if !is_parity_flagged || p_idx >= (self.m as usize) || p_idx >= MAX_DGRAM_PARITY_SHARDS
            {
                return None;
            }
            let bit = 1u16 << p_idx;
            if (self.parity_mask & bit) != 0 {
                return None;
            }
            self.parity_mask |= bit;
            self.parity_slots[p_idx] = Some(stripe);
        }

        let full_k_mask = u64::MAX >> (64 - k);
        let mut cursor = if self.data_mask == full_k_mask {
            if k == 1 {
                self.data_slots[0].take()?
            } else {
                let mut full = BytesMut::with_capacity(k * self.stripe_len);
                for slot in &self.data_slots[..k] {
                    full.extend_from_slice(slot.as_ref()?);
                }
                full.freeze()
            }
        } else {
            // A plain frame only needs the data mask. No recovery work is
            // possible until at least one valid parity shard has arrived.
            if self.parity_mask == 0
                || self.parity_mask.count_ones() < (full_k_mask ^ self.data_mask).count_ones()
            {
                return None;
            }
            let eff_m = self.m as usize;
            let total_n = k + eff_m;
            let mut combined: Vec<Option<Bytes>> = Vec::with_capacity(total_n);
            for slot in &mut self.data_slots[..k] {
                combined.push(slot.take());
            }
            for slot in &mut self.parity_slots[..eff_m] {
                combined.push(slot.take());
            }
            if reconstruct_systematic_bytes(&mut combined, k).is_err() {
                return None;
            }
            let mut full = BytesMut::with_capacity(k * self.stripe_len);
            for slot in &combined[..k] {
                full.extend_from_slice(slot.as_ref()?);
            }
            full.freeze()
        };

        let tlvs = if self.has_sideband {
            let (parsed_tlvs, rest) = decode_video_sideband_block(cursor)?;
            cursor = rest;
            parsed_tlvs
        } else {
            Vec::new()
        };
        if cursor.len() < 4 {
            return None;
        }
        let exact_len = u32::from_le_bytes([cursor[0], cursor[1], cursor[2], cursor[3]]) as usize;
        let avail_after_len = cursor.len() - 4;
        if exact_len > avail_after_len {
            return None;
        }
        let pad_len = avail_after_len - exact_len;
        if pad_len >= self.stripe_len {
            return None;
        }
        Some((tlvs, cursor.slice(4..4 + exact_len)))
    }
}

pub(crate) struct FrameBucketTable {
    frames: HashMap<(u8, u32), DatagramFrameBucket>,
    insertion_order: Vec<(u8, u32)>,
}

impl FrameBucketTable {
    pub fn new() -> Self {
        Self {
            frames: HashMap::with_capacity(MAX_REASM_INFLIGHT_FRAMES),
            insertion_order: Vec::with_capacity(MAX_REASM_INFLIGHT_FRAMES),
        }
    }

    pub fn remove_frame(&mut self, track_id: u8, frame_id: u32) {
        let key = (track_id, frame_id);
        if self.frames.remove(&key).is_some() {
            self.insertion_order.retain(|k| *k != key);
        }
    }

    pub fn evict_before(&mut self, track_id: u8, cutoff_fid: u32) {
        self.frames
            .retain(|&(tid, fid), _| tid != track_id || !seq_gt_u32(cutoff_fid, fid));
        self.insertion_order
            .retain(|&(tid, fid)| tid != track_id || !seq_gt_u32(cutoff_fid, fid));
    }

    pub fn purge_track_except_epoch(&mut self, track_id: u8, active_ep: u8) {
        self.frames
            .retain(|&(tid, _), fb| tid != track_id || fb.media_epoch_low4 == active_ep);
        self.insertion_order.retain(|k| self.frames.contains_key(k));
    }

    pub fn purge_all_for_track(&mut self, track_id: u8) {
        self.frames.retain(|&(tid, _), _| tid != track_id);
        self.insertion_order.retain(|&(tid, _)| tid != track_id);
    }

    pub fn reassemble_single_frame_raw(
        &mut self,
        track_gates: &HashMap<u8, TrackDecodeOrderGate>,
        hdr: VideoShardHeader,
        stripe: Bytes,
    ) -> Option<ReassembledVideoFrame> {
        let k = hdr.data_shards as usize;
        let m = hdr.parity_shards as usize;
        let is_parity_flagged = (hdr.flags & VIDEO_FLAG_PARITY_SHARD) != 0;
        if k == 0
            || k > MAX_DGRAM_DATA_SHARDS
            || m > MAX_DGRAM_PARITY_SHARDS
            || (hdr.shard_idx as usize) >= k + m
            || ((hdr.shard_idx as usize) < k) == is_parity_flagged
            || stripe.is_empty()
        {
            return None;
        }

        let pkt_epoch = hdr.media_epoch_low4();
        let key = (hdr.track_id, hdr.frame_id);
        if let Some(gate) = track_gates.get(&hdr.track_id)
            && let Some(cur_ep) = gate.last_media_epoch_low4
        {
            if pkt_epoch == cur_ep {
                if let Some(exp) = gate.expected_decode_frame_id {
                    let recent_back = exp.wrapping_sub(1).wrapping_sub(hdr.frame_id);
                    let early_keyframe_exempt = (hdr.flags & VIDEO_FLAG_KEYFRAME) != 0
                        && recent_back >= EARLY_SOFT_RESET_KEYFRAME_MIN_BACK
                        && ((hdr.flags & VIDEO_FLAG_PARITY_SHARD) == 0
                            || self.frames.contains_key(&key));
                    if gate.was_recently_delivered(hdr.frame_id) && !early_keyframe_exempt {
                        return None;
                    }
                    if (hdr.flags & VIDEO_FLAG_KEYFRAME) == 0 && seq_gt_u32(exp, hdr.frame_id) {
                        return None;
                    }
                }
            } else if !epoch4_is_newer(pkt_epoch, cur_ep) {
                return None;
            }
        }

        if let Some(existing) = self.frames.get(&key)
            && existing.media_epoch_low4 != pkt_epoch
        {
            if epoch4_is_newer(pkt_epoch, existing.media_epoch_low4) {
                self.frames.remove(&key);
                self.insertion_order.retain(|k_it| *k_it != key);
            } else {
                return None;
            }
        }

        if !self.frames.contains_key(&key) {
            if self.insertion_order.len() >= MAX_REASM_INFLIGHT_FRAMES {
                let evicted = self.insertion_order.remove(0);
                self.frames.remove(&evicted);
            }
            self.insertion_order.push(key);
            self.frames
                .insert(key, DatagramFrameBucket::new(&hdr, stripe.len()));
        }

        let bucket = self.frames.get_mut(&key)?;
        let (sideband_tlvs, payload) = bucket.insert_and_try_recover(&hdr, stripe)?;
        let finished = self.frames.remove(&key)?;
        self.insertion_order.retain(|k_it| *k_it != key);

        Some(ReassembledVideoFrame {
            queued_at: None,
            track_id: hdr.track_id,
            frame_id: hdr.frame_id,
            media_epoch_low4: finished.media_epoch_low4,
            flags: finished.accum_flags,
            mark_slot: finished.mark_slot,
            ref_slot: finished.ref_slot,
            slice_count: 1,
            sideband_tlvs,
            payload,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_frame_waits_for_all_data_even_with_duplicates_and_reordering() {
        let mut header = VideoShardHeader {
            flags: 0,
            epoch_and_ltr: 0,
            track_id: 0,
            tw_seq: 1,
            send_ts_us: 0,
            frame_id: 1,
            shard_idx: 1,
            data_shards: 2,
            parity_shards: 0,
            reserved: 0,
        };
        let mut frame = DatagramFrameBucket::new(&header, 4);
        let data = Bytes::from_static(b"test");
        assert!(
            frame
                .insert_and_try_recover(&header, data.clone())
                .is_none()
        );
        assert!(
            frame
                .insert_and_try_recover(&header, data.clone())
                .is_none()
        );
        header.shard_idx = 2;
        header.flags = VIDEO_FLAG_PARITY_SHARD;
        assert!(
            frame
                .insert_and_try_recover(&header, data.clone())
                .is_none()
        );
        header.shard_idx = 0;
        header.flags = 0;
        let (_, payload) = frame
            .insert_and_try_recover(&header, Bytes::from_static(&[4, 0, 0, 0]))
            .unwrap();
        assert_eq!(payload, data);
    }
}
