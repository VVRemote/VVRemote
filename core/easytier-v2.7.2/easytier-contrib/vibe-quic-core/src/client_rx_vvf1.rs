//! Bounded Track-A `VVF1` unidirectional stream receiver.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::{Bytes, BytesMut};
use quinn::VarInt;

use crate::client_rx::{RecentFrameSpans, UNI_HEADER_READ_TIMEOUT, record_frame_span};
use crate::dgram_video::{
    ERR_VIDEO_STREAM_OVERSIZED, ERR_VIDEO_STREAM_STALE_EPOCH, MAX_STREAM_SIDEBAND_BYTES,
    MAX_STREAM_VIDEO_FRAME_BYTES, VideoStreamFrameHeader,
};
use crate::media_caps::{VideoSidebandTlv, decode_video_sideband_block};
use crate::packetizer::VideoFrameReassembler;
use crate::protocol::VIDEO_FLAG_HAS_SIDEBAND_EXT;
use crate::seq_arith::{epoch4_is_newer, seq_gt_u32};

const UNI_BODY_READ_TIMEOUT: Duration = Duration::from_millis(1200);
const UNI_READ_CHUNK_BYTES: usize = 32 * 1024;

// Bound bytes independently of reader count. Reserve one maximum access unit
// for a recovery IDR even if every normal reader is waiting for its last chunk.
pub(crate) const MAX_READERS: usize = 16;
pub(crate) struct ReadBudget {
    shared: Arc<tokio::sync::Semaphore>,
    anchor: Arc<tokio::sync::Semaphore>,
}

impl Default for ReadBudget {
    fn default() -> Self {
        let max = MAX_STREAM_VIDEO_FRAME_BYTES as usize;
        Self {
            shared: Arc::new(tokio::sync::Semaphore::new(3 * max)),
            anchor: Arc::new(tokio::sync::Semaphore::new(max)),
        }
    }
}

impl ReadBudget {
    async fn reserve(&self, size: u32, key: bool) -> Option<tokio::sync::OwnedSemaphorePermit> {
        if key && let Ok(p) = self.anchor.clone().try_acquire_many_owned(size) {
            return Some(p);
        }
        self.shared.clone().acquire_many_owned(size).await.ok()
    }
}

pub(crate) struct AssembledUniVideoFrame {
    pub hdr: VideoStreamFrameHeader,
    pub sideband_tlvs: Vec<VideoSidebandTlv>,
    pub payload: Bytes,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

pub(crate) fn superseded(hdr: &VideoStreamFrameHeader, anchor: Option<(u8, u8, u32)>) -> bool {
    let Some((tid, ep, fid)) = anchor else {
        return false;
    };
    let my_ep = hdr.media_epoch_low4();
    tid == hdr.track_id
        && (epoch4_is_newer(ep, my_ep) || (ep == my_ep && seq_gt_u32(fid, hdr.frame_id)))
}

struct UniStreamInflightGuard {
    reasm: Option<Arc<Mutex<VideoFrameReassembler>>>,
    wakeup_notify: Arc<tokio::sync::Notify>,
    track_id: u8,
    frame_id: u32,
}

impl UniStreamInflightGuard {
    fn disarm(&mut self) {
        self.reasm = None;
    }
}

impl Drop for UniStreamInflightGuard {
    fn drop(&mut self) {
        if let Some(ref reasm_arc) = self.reasm {
            if let Ok(mut reasm) = reasm_arc.lock() {
                reasm.notify_stream_frame_aborted(self.track_id, self.frame_id);
            }
            self.wakeup_notify.notify_one();
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn handle_incoming_vvf1_stream(
    mut recv: quinn::RecvStream,
    boot_mono: Instant,
    reasm_shared: Arc<Mutex<VideoFrameReassembler>>,
    spans_q: Arc<Mutex<RecentFrameSpans>>,
    wakeup_notify: Arc<tokio::sync::Notify>,
    anchor_tx: Arc<tokio::sync::watch::Sender<Option<(u8, u8, u32)>>>,
    assembled_tx: tokio::sync::mpsc::Sender<AssembledUniVideoFrame>,
    priority: &std::sync::atomic::AtomicBool,
    budget: &ReadBudget,
) {
    let mut rest_20 = [0u8; 20];
    let Ok(Ok(())) = tokio::time::timeout(UNI_HEADER_READ_TIMEOUT, async {
        recv.read_exact(&mut rest_20).await.map(|_| ())
    })
    .await
    else {
        return;
    };
    let first_recv_us = boot_mono.elapsed().as_micros() as u64;
    let hdr = VideoStreamFrameHeader::decode_after_magic(&rest_20);
    priority.store(hdr.flags & crate::protocol::VIDEO_FLAG_KEYFRAME != 0,
        std::sync::atomic::Ordering::Release);
    if hdr.payload_len > MAX_STREAM_VIDEO_FRAME_BYTES {
        let _ = recv.stop(VarInt::from_u32(ERR_VIDEO_STREAM_OVERSIZED));
        return;
    }

    {
        let mut reasm = reasm_shared.lock().unwrap();
        if let Err(stop_code) = reasm.notify_stream_frame_started(
            hdr.track_id,
            hdr.frame_id,
            hdr.flags,
            hdr.media_epoch_low4(),
            Instant::now(),
        ) {
            let _ = recv.stop(VarInt::from_u32(stop_code));
            return;
        }
    }
    wakeup_notify.notify_one();
    let mut inflight_guard = UniStreamInflightGuard {
        reasm: Some(reasm_shared),
        wakeup_notify,
        track_id: hdr.track_id,
        frame_id: hdr.frame_id,
    };

    let mut anchor_rx = anchor_tx.subscribe();
    let is_superseded = |cur| superseded(&hdr, cur);
    if is_superseded(*anchor_rx.borrow_and_update()) {
        let _ = recv.stop(VarInt::from_u32(ERR_VIDEO_STREAM_STALE_EPOCH));
        return;
    }

    let body_deadline = tokio::time::Instant::from_std(Instant::now() + UNI_BODY_READ_TIMEOUT);

    let sideband_tlvs: Vec<VideoSidebandTlv> = if (hdr.flags & VIDEO_FLAG_HAS_SIDEBAND_EXT) != 0 {
        let mut sb_head = [0u8; 4];
        // read_exact is not cancel-safe. A different track's anchor must
        // neither restart a partly read header nor extend the absolute limit.
        let head_ok = {
            let read = recv.read_exact(&mut sb_head);
            tokio::pin!(read);
            loop {
                tokio::select! {
                    biased;
                    changed = anchor_rx.changed() => {
                        if changed.is_err() || is_superseded(*anchor_rx.borrow_and_update()) {
                            break false;
                        }
                    }
                    _ = tokio::time::sleep_until(body_deadline) => break false,
                    res = &mut read => break res.is_ok(),
                }
            }
        };
        if !head_ok {
            let _ = recv.stop(VarInt::from_u32(ERR_VIDEO_STREAM_STALE_EPOCH));
            return;
        }
        let total_sb_bytes = u16::from_le_bytes([sb_head[0], sb_head[1]]) as usize;
        if !(4..=MAX_STREAM_SIDEBAND_BYTES).contains(&total_sb_bytes) || (total_sb_bytes & 3) != 0 {
            let _ = recv.stop(VarInt::from_u32(ERR_VIDEO_STREAM_OVERSIZED));
            return;
        }
        let mut sb_buf = BytesMut::with_capacity(total_sb_bytes);
        sb_buf.extend_from_slice(&sb_head);
        sb_buf.resize(total_sb_bytes, 0);
        if total_sb_bytes > 4
            && tokio::time::timeout_at(body_deadline, recv.read_exact(&mut sb_buf[4..]))
                .await
                .ok()
                .and_then(Result::ok)
                .is_none()
        {
            let _ = recv.stop(VarInt::from_u32(ERR_VIDEO_STREAM_STALE_EPOCH));
            return;
        }
        let Some((parsed, _)) = decode_video_sideband_block(sb_buf.freeze()) else {
            let _ = recv.stop(VarInt::from_u32(ERR_VIDEO_STREAM_OVERSIZED));
            return;
        };
        parsed
    } else {
        Vec::new()
    };

    let want_len = hdr.payload_len as usize;
    let Ok(Some(permit)) = tokio::time::timeout_at(body_deadline, budget.reserve(
        hdr.payload_len, hdr.flags & crate::protocol::VIDEO_FLAG_KEYFRAME != 0,
    )).await else { return };
    if is_superseded(*anchor_rx.borrow_and_update()) { return; }
    let mut payload_buf = BytesMut::with_capacity(want_len);
    while payload_buf.len() < want_len {
        let rem = (want_len - payload_buf.len()).min(UNI_READ_CHUNK_BYTES);
        tokio::select! {
            biased;
            changed = anchor_rx.changed() => {
                if changed.is_ok() && is_superseded(*anchor_rx.borrow_and_update()) {
                    let _ = recv.stop(VarInt::from_u32(ERR_VIDEO_STREAM_STALE_EPOCH));
                    return;
                }
            }
            _ = tokio::time::sleep_until(body_deadline) => {
                let _ = recv.stop(VarInt::from_u32(ERR_VIDEO_STREAM_STALE_EPOCH));
                return;
            }
            read_res = recv.read_chunk(rem, true) => {
                match read_res {
                    Ok(Some(chunk)) if !chunk.bytes.is_empty() => {
                        payload_buf.extend_from_slice(&chunk.bytes);
                    }
                    _ => return,
                }
            }
        }
    }

    let last_recv_us = boot_mono.elapsed().as_micros() as u64;
    record_frame_span(
        &spans_q,
        hdr.track_id,
        hdr.frame_id,
        hdr.media_epoch_low4(),
        first_recv_us,
        last_recv_us,
    );
    if assembled_tx
        .send(AssembledUniVideoFrame {
            hdr,
            sideband_tlvs,
            payload: payload_buf.freeze(),
            _permit: permit,
        })
        .await.is_ok() {
        inflight_guard.disarm();
    }
}
