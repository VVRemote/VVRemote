use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use prost::Message;
use quinn::Connection;

use crate::audio_duplex::decode_audio_frame_with_spatial;
use crate::channels::{
    CHANNEL_CLIPBOARD, CHANNEL_CURSOR, ClipboardMessage, CursorShapeMessage, EXT_FRAME_CLIPBOARD,
    EXT_FRAME_CURSOR, VCH_MAGIC, read_channel_open_header_after_magic, recv_extension_message_raw,
};
use crate::client::{ReassembledAuxPacket, SpatialAudioPacket};
use crate::client_rx_vvf1::{AssembledUniVideoFrame, MAX_READERS, ReadBudget, handle_incoming_vvf1_stream};
use crate::dgram_video::{VSP_UNI_VIDEO_MAGIC, VideoShardHeader};
use crate::media_caps::{VideoAuxReassembler, VideoAuxShardHeader};
use crate::observability::{E2eBottleneckAnalyzer, ObservabilityProbePacket};
use crate::packetizer::{ReassembledVideoFrame, VideoFrameReassembler};
use crate::protocol::{
    AudioFrameHeader, DGRAM_AUDIO_FRAME, DGRAM_TIMING_PROBE, DGRAM_VIDEO_AUX_SHARD,
    DGRAM_VIDEO_SHARD, DecodedVideoShard, FRAME_SESSION_CONTROL, NOTICE_HOST_FILE_OFFER,
    NOTICE_PATH_MIGRATED, PathMigratedNoticePayload, SessionControlNotice, TransportFeedbackPacket,
    VIDEO_FLAG_KEYFRAME, VIDEO_FLAG_LTR_REPAIR, read_control_frame_raw,
};
use crate::transport::VibeHybridUdpSocket;
use crate::tw_arrival_tracker::TwSeqArrivalTracker;

pub(crate) const UNI_HEADER_READ_TIMEOUT: Duration = Duration::from_millis(500);

pub(crate) const RECENT_FRAME_SPANS_CAP: usize = 64;

#[derive(Debug, Clone, Copy)]
pub(crate) struct FrameRecvSpan {
    pub epoch: u8,
    pub track_id: u8,
    pub frame_id: u32,
    pub first_recv_us: u64,
    pub last_recv_us: u64,
}

pub(crate) struct RecentFrameSpans {
    ring: [Option<FrameRecvSpan>; RECENT_FRAME_SPANS_CAP],
    index: HashMap<(u8, u8, u32), usize>,
    next_slot: usize,
    last_slot: Option<usize>,
}

impl RecentFrameSpans {
    pub(crate) fn new() -> Self {
        Self {
            ring: [None; RECENT_FRAME_SPANS_CAP],
            index: HashMap::with_capacity(RECENT_FRAME_SPANS_CAP * 2),
            next_slot: 0,
            last_slot: None,
        }
    }

    #[inline]
    pub(crate) fn record(
        &mut self,
        track_id: u8,
        frame_id: u32,
        epoch: u8,
        first_us: u64,
        last_us: u64,
    ) {
        if let Some(slot_idx) = self.last_slot
            && let Some(ref mut existing) = self.ring[slot_idx]
            && existing.frame_id == frame_id
            && existing.track_id == track_id
            && existing.epoch == epoch
        {
            existing.first_recv_us = existing.first_recv_us.min(first_us);
            existing.last_recv_us = existing.last_recv_us.max(last_us);
            return;
        }
        let key = (epoch, track_id, frame_id);
        if let Some(&slot_idx) = self.index.get(&key)
            && let Some(ref mut existing) = self.ring[slot_idx]
        {
            existing.first_recv_us = existing.first_recv_us.min(first_us);
            existing.last_recv_us = existing.last_recv_us.max(last_us);
            self.last_slot = Some(slot_idx);
            return;
        }
        let slot_idx = self.next_slot;
        if let Some(evicted) = self.ring[slot_idx].take() {
            let evicted_key = (evicted.epoch, evicted.track_id, evicted.frame_id);
            if self.index.get(&evicted_key).copied() == Some(slot_idx) {
                self.index.remove(&evicted_key);
            }
        }
        self.ring[slot_idx] = Some(FrameRecvSpan {
            epoch,
            track_id,
            frame_id,
            first_recv_us: first_us,
            last_recv_us: last_us,
        });
        self.index.insert(key, slot_idx);
        self.last_slot = Some(slot_idx);
        self.next_slot = (slot_idx + 1) % RECENT_FRAME_SPANS_CAP;
    }

    #[inline]
    pub(crate) fn get(&self, epoch: u8, track_id: u8, frame_id: u32) -> Option<FrameRecvSpan> {
        let &slot_idx = self.index.get(&(epoch, track_id, frame_id))?;
        self.ring[slot_idx]
    }

    pub(crate) fn find_latest_by_track_and_frame(
        &self,
        track_id: u8,
        frame_id: u32,
    ) -> Option<FrameRecvSpan> {
        for offset in 1..=RECENT_FRAME_SPANS_CAP {
            let idx = (self.next_slot + RECENT_FRAME_SPANS_CAP - offset) % RECENT_FRAME_SPANS_CAP;
            let Some(span) = self.ring[idx] else {
                break;
            };
            if span.frame_id == frame_id && span.track_id == track_id {
                return Some(span);
            }
        }
        None
    }

    pub(crate) fn clear(&mut self) {
        self.ring = [None; RECENT_FRAME_SPANS_CAP];
        self.index.clear();
        self.next_slot = 0;
        self.last_slot = None;
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.index.len()
    }
}

pub(crate) struct ClientRxContext {
    pub gamepads: Arc<Mutex<crate::gamepad::ClientPads>>,
    pub microphone: Arc<crate::server_mic::ClientMic>,
    pub privacy: Arc<crate::privacy_state::ClientPrivacy>,
    pub network_debug: Arc<crate::network_debug::ClientDebug>,
    pub desktop_patches: Arc<crate::desktop_patch::PatchInbox>,
    pub video_ready: Arc<crate::video_signal::VideoSignal>,
    pub audio_ready: Arc<crate::video_signal::VideoSignal>,
    pub connection: Connection,
    pub hybrid_socket: Arc<VibeHybridUdpSocket>,
    pub boot_mono: Instant,
    pub enable_raw_shard_tap: Arc<AtomicBool>,
    pub reassembler: Arc<Mutex<VideoFrameReassembler>>,
    pub tw_arrival_tracker: Arc<Mutex<TwSeqArrivalTracker>>,
    pub video_limits: Arc<crate::video_queue::QueueLimits>,
    pub rx_wakeup_notify: Arc<tokio::sync::Notify>,
    pub recent_frame_spans: Arc<Mutex<RecentFrameSpans>>,
    pub video_q: Arc<Mutex<VecDeque<(VideoShardHeader, Bytes)>>>,
    pub decoded_video_q: Arc<Mutex<VecDeque<(DecodedVideoShard, u64)>>>,
    pub reassembled_q: Arc<Mutex<VecDeque<ReassembledVideoFrame>>>,
    pub timing_probe_q: Arc<Mutex<VecDeque<(ObservabilityProbePacket, u64)>>>,
    pub video_aux_q: Arc<Mutex<VecDeque<(VideoAuxShardHeader, Bytes)>>>,
    pub reassembled_aux_q: Arc<Mutex<VecDeque<ReassembledAuxPacket>>>,
    pub audio_q: Arc<Mutex<VecDeque<(AudioFrameHeader, Bytes)>>>,
    pub spatial_audio_q: Arc<Mutex<VecDeque<SpatialAudioPacket>>>,
    pub cursor_q: Arc<Mutex<VecDeque<CursorShapeMessage>>>,
    pub cursor_ready: Arc<tokio::sync::Notify>,
    pub clipboard_q: Arc<Mutex<VecDeque<ClipboardMessage>>>,
    pub notice_q: Arc<Mutex<VecDeque<SessionControlNotice>>>,
    pub host_file_offers_q: Arc<Mutex<VecDeque<String>>>,
    pub e2e_analyzer: Arc<Mutex<E2eBottleneckAnalyzer>>,
    pub last_path_generation: Arc<AtomicU64>,
    pub path_reset_count: Arc<AtomicU64>,
    pub confirmed_tunnel_epoch: Arc<AtomicU8>,
    pub feedback_seq_counter: Arc<AtomicU32>,
}

#[inline]
pub(crate) fn record_frame_span(
    spans_q: &Mutex<RecentFrameSpans>,
    track_id: u8,
    frame_id: u32,
    epoch: u8,
    first_us: u64,
    last_us: u64,
) {
    spans_q
        .lock()
        .unwrap()
        .record(track_id, frame_id, epoch, first_us, last_us);
}

fn enqueue_ready_and_broadcast_anchor(
    reasm: &mut VideoFrameReassembler,
    ready_frames: Vec<ReassembledVideoFrame>,
    limits: &crate::video_queue::QueueLimits,
    rq: &Mutex<VecDeque<ReassembledVideoFrame>>,
    signal: &crate::video_signal::VideoSignal,
    anchor_tx: &tokio::sync::watch::Sender<Option<(u8, u8, u32)>>,
) {
    if ready_frames.is_empty() {
        return;
    }
    let mut rg = rq.lock().unwrap();
    let now = Instant::now();
    limits.received.fetch_add(ready_frames.len() as u64, Ordering::Relaxed);
    // The dependency gate releases a single track's contiguous run.
    let track = ready_frames[0].track_id;
    debug_assert!(ready_frames.iter().all(|frame| frame.track_id == track));
    limits.note_release(track, &rg, ready_frames.len());
    for mut frame in ready_frames {
        frame.queued_at = Some(now);
        if (frame.flags & (VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_LTR_REPAIR)) != 0 {
            // Keep the last anchor even if no body reader is subscribed yet.
            anchor_tx.send_replace(Some((
                frame.track_id,
                frame.media_epoch_low4,
                frame.frame_id,
            )));
        }
        reasm.notify_frame_enqueued(&frame);
        rg.push_back(frame);
    }
    limits.enforce(&mut rg, reasm, now);
    drop(rg);
    signal.notify();
}

#[cfg(test)]
#[path = "tests_queue_recovery.rs"]
mod tests_queue_recovery;

pub(crate) fn spawn_client_rx_tasks(ctx: ClientRxContext) {
    let (anchor_tx_raw, _) = tokio::sync::watch::channel::<Option<(u8, u8, u32)>>(None);
    let anchor_tx = Arc::new(anchor_tx_raw);
    let (assembled_vvf1_tx, mut assembled_vvf1_rx) =
        tokio::sync::mpsc::channel::<AssembledUniVideoFrame>(2);

    let rx_conn = ctx.connection.clone();
    let tap_flag = ctx.enable_raw_shard_tap;
    let reasm_shared = ctx.reassembler.clone();
    let tw_tracker_rx = ctx.tw_arrival_tracker.clone();
    let tw_tracker_bi = ctx.tw_arrival_tracker;
    let reasm_bi = ctx.reassembler.clone();
    let fb_seq_bi = ctx.feedback_seq_counter.clone();
    let limits = ctx.video_limits;
    let wakeup_notify = ctx.rx_wakeup_notify.clone();
    let uni_wakeup_notify = ctx.rx_wakeup_notify;
    let spans_q = ctx.recent_frame_spans.clone();
    let vq = ctx.video_q;
    let dvq = ctx.decoded_video_q;
    let rq = ctx.reassembled_q.clone();
    let tpq = ctx.timing_probe_q;
    let vaq = ctx.video_aux_q;
    let raq = ctx.reassembled_aux_q;
    let aq = ctx.audio_q;
    let saq = ctx.spatial_audio_q;
    let fb_seq_rx = ctx.feedback_seq_counter.clone();
    let rx_boot = ctx.boot_mono;
    let anchor_tx_dgram = anchor_tx.clone();
    let video_ready = ctx.video_ready.clone();
    let vr_close = ctx.video_ready.clone();
    let ar_close = ctx.audio_ready.clone();
    let audio_ready = ctx.audio_ready;
    let gamepads = ctx.gamepads.clone();

    tokio::spawn(async move {
        let mut aux_reasm = VideoAuxReassembler::new();
        // The dependency gate serializes these sends with output feedback.
        let send_repair = |reasm: &mut VideoFrameReassembler, now: Instant, mtu: usize| {
            if let Some(fb) = reasm.take_repair_with_arrivals_at(
                || fb_seq_rx.fetch_add(1, Ordering::AcqRel), now, &tw_tracker_rx, mtu,
            ) {
                let _ = rx_conn.send_datagram(fb.encode_bounded(mtu));
            }
        };
        let mut maybe_expiry = reasm_shared.lock().unwrap().next_hold_expiry();
        loop {
            let max_fb_dgram = rx_conn
                .max_datagram_size()
                .unwrap_or(TransportFeedbackPacket::MAX_SAFE_FEEDBACK_BYTES);
            tokio::select! {
                // Fair selection prevents a busy video datagram lane from starving IDRs.
                dgram_res = rx_conn.read_datagram() => {
                    let Ok(dgram) = dgram_res else {
                        break;
                    };
                    if dgram.is_empty() {
                        continue;
                    }
                    let recv_us = rx_boot.elapsed().as_micros() as u64;
                    match dgram[0] {
                        crate::protocol::DGRAM_GAMEPAD_RUMBLE => {
                            if gamepads.lock().unwrap().receive_rumble(&dgram) {
                                video_ready.notify_feedback();
                            }
                        }
                        DGRAM_VIDEO_SHARD => {
                            if let Some((tw_seq, send_us)) =
                                VideoShardHeader::peek_tw_seq_and_send_ts(&dgram)
                            {
                                tw_tracker_rx.lock().unwrap().record_arrival(
                                    tw_seq,
                                    send_us,
                                    recv_us,
                                    dgram.len(),
                                );
                            }
                            if let Some((tid, fid)) = VideoShardHeader::peek_track_and_frame(&dgram) {
                                record_frame_span(&spans_q, tid, fid, dgram[2] >> 4, recv_us, recv_us);
                            }
                            let tap_copy = tap_flag.load(Ordering::Relaxed).then(|| dgram.clone());
                            {
                                let mut reasm = reasm_shared.lock().unwrap();
                                let now = Instant::now();
                                let ready_frames =
                                    reasm.push_wire_datagram_ordered_at(dgram, now);
                                enqueue_ready_and_broadcast_anchor(
                                    &mut reasm,
                                    ready_frames,
                                    &limits,
                                    &rq,
                                    &video_ready,
                                    &anchor_tx_dgram,
                                );
                                send_repair(&mut reasm, now, max_fb_dgram);
                                maybe_expiry = reasm.next_hold_expiry();
                            }
                            if let Some(raw_tap) = tap_copy
                                && let Some(decoded) =
                                    VideoShardHeader::decode_with_extensions(raw_tap)
                            {
                                {
                                    let mut g = vq.lock().unwrap();
                                    if g.len() >= 512 {
                                        g.pop_front();
                                    }
                                    g.push_back((decoded.header, decoded.payload.clone()));
                                }
                                {
                                    let mut dg = dvq.lock().unwrap();
                                    if dg.len() >= 512 {
                                        dg.pop_front();
                                    }
                                    dg.push_back((decoded, recv_us));
                                }
                            }
                        }
                        DGRAM_TIMING_PROBE => {
                            if let Some(probe) = ObservabilityProbePacket::decode(dgram) {
                                let mut g = tpq.lock().unwrap();
                                if g.len() >= 256 {
                                    g.pop_front();
                                }
                                g.push_back((probe, recv_us));
                            }
                        }
                        DGRAM_VIDEO_AUX_SHARD => {
                            if let Some((aux_hdr, aux_body)) =
                                VideoAuxShardHeader::decode(DGRAM_VIDEO_AUX_SHARD, dgram)
                            {
                                {
                                    let mut g = vaq.lock().unwrap();
                                    if g.len() >= 256 {
                                        g.pop_front();
                                    }
                                    g.push_back((aux_hdr, aux_body.clone()));
                                }
                                if let Some(full_aux) = aux_reasm.push_shard(aux_hdr, aux_body) {
                                    let mut rg = raq.lock().unwrap();
                                    if rg.len() >= 32 {
                                        rg.pop_front();
                                    }
                                    rg.push_back((
                                        aux_hdr.track_id,
                                        aux_hdr.aux_kind,
                                        aux_hdr.frame_id,
                                        full_aux,
                                    ));
                                }
                            }
                        }
                        DGRAM_AUDIO_FRAME => {
                            let dgram_len = dgram.len();
                            if let Some((hdr, bed, objs, opus)) =
                                decode_audio_frame_with_spatial(dgram)
                            {
                                tw_tracker_rx.lock().unwrap().record_arrival(
                                    hdr.tw_seq,
                                    hdr.send_ts_us,
                                    recv_us,
                                    dgram_len,
                                );
                                {
                                    let mut g = aq.lock().unwrap();
                                    if g.len() >= 256 {
                                        g.pop_front();
                                    }
                                    g.push_back((hdr, opus.clone()));
                                }
                                {
                                    let mut sg = saq.lock().unwrap();
                                    if sg.len() >= 256 {
                                        sg.pop_front();
                                    }
                                    sg.push_back((hdr, bed, objs, opus));
                                }
                                audio_ready.notify();
                            }
                        }
                        _ => {}
                    }
                }
                Some(assembled) = assembled_vvf1_rx.recv() => {
                    // A newer anchor may have finished while this reader was
                    // blocked on the bounded handoff. Do not soft reset to an
                    // older IDR from the same epoch.
                    if crate::client_rx_vvf1::superseded(&assembled.hdr, *anchor_tx_dgram.borrow()) {
                        let mut reasm = reasm_shared.lock().unwrap();
                        reasm.notify_stream_frame_aborted(
                            assembled.hdr.track_id, assembled.hdr.frame_id,
                        );
                        maybe_expiry = reasm.next_hold_expiry();
                        continue;
                    }
                    let mut reasm = reasm_shared.lock().unwrap();
                    let now = Instant::now();
                    let ready_frames = reasm.ingest_assembled_stream_frame_at(
                        assembled.hdr,
                        assembled.sideband_tlvs,
                        assembled.payload,
                        now,
                    );
                    enqueue_ready_and_broadcast_anchor(
                        &mut reasm,
                        ready_frames,
                        &limits,
                        &rq,
                        &video_ready,
                        &anchor_tx_dgram,
                    );
                    send_repair(&mut reasm, now, max_fb_dgram);
                    maybe_expiry = reasm.next_hold_expiry();
                }
                _ = wakeup_notify.notified() => {
                    maybe_expiry = reasm_shared.lock().unwrap().next_hold_expiry();
                }
                _ = async {
                    match maybe_expiry {
                        Some(deadline) => {
                            tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)).await;
                        }
                        None => std::future::pending::<()>().await,
                    }
                } => {
                    let now = Instant::now();
                    let mut reasm = reasm_shared.lock().unwrap();
                    reasm.flush_expired_holds_at(now);
                    send_repair(&mut reasm, now, max_fb_dgram);
                    maybe_expiry = reasm.next_hold_expiry();
                }
            }
        }
        gamepads.lock().unwrap().begin(0);
    });

    let uni_conn = ctx.connection.clone();
    let patch_inbox = ctx.desktop_patches;
    let pad_ready = ctx.video_ready.clone();
    let patch_ready = ctx.video_ready;
    let patch_slots = Arc::new(tokio::sync::Semaphore::new(2));
    let cq = ctx.cursor_q;
    let cursor_ready = ctx.cursor_ready;
    let clip_q = ctx.clipboard_q;
    let uni_reasm = ctx.reassembler;
    let uni_spans = ctx.recent_frame_spans;
    let uni_boot = ctx.boot_mono;

    // Process ready streams in accept order. Spawning every stream at once
    // lets a later IDR overtake a completely readable predecessor. If the
    // current read actually stalls, keep polling that same future in the
    // background; a missing prefix or body must not block a recovery IDR.
    // Aggregate storage stays at 16 MiB. Concurrent short reads are cheap.
    tokio::spawn(async move {
        let budget = Arc::new(ReadBudget::default());
        let mut readers = tokio::task::JoinSet::new();
        let mut stalled = VecDeque::<(tokio::task::AbortHandle, Arc<AtomicBool>, Instant)>::new();
        while let Ok(mut recv) = uni_conn.accept_uni().await {
            while readers.try_join_next().is_some() {}
            if readers.len() >= MAX_READERS {
                stalled.retain(|(task,_,_)| !task.is_finished());
                let i = stalled.iter().position(|(_, k, _)| !k.load(Ordering::Acquire)).unwrap_or(0);
                if let Some((task, key, since)) = stalled.remove(i) {
                    let grace = if key.load(Ordering::Acquire) {
                        crate::reasm_order_gate::INFLIGHT_UNI_ANCHOR_HOLD_TIMEOUT
                    } else {
                        crate::reasm_order_gate::INFLIGHT_UNI_STREAM_HOLD_TIMEOUT
                    };
                    if tokio::time::timeout(grace.saturating_sub(since.elapsed()), readers.join_next()).await.is_err() {
                        task.abort();
                        readers.join_next().await;
                    } else if !task.is_finished() {
                        stalled.insert(i, (task, key, since));
                    }
                } else {
                    readers.join_next().await;
                }
            }
            let budget = budget.clone();
            let priority = Arc::new(AtomicBool::new(false));
            let key = priority.clone();
            let reasm = uni_reasm.clone();
            let spans = uni_spans.clone();
            let uni_wakeup = uni_wakeup_notify.clone();
            let anchor = anchor_tx.clone();
            let assembled = assembled_vvf1_tx.clone();
            let patch_slots = patch_slots.clone();
            let inbox = patch_inbox.clone();
            let signal = patch_ready.clone();
            let cq_inner = cq.clone();
            let cursor_ready = cursor_ready.clone();
            let clip_inner = clip_q.clone();
            let mut read = Box::pin(async move {
                let mut magic = [0u8; 4];
                let Ok(Ok(_)) = tokio::time::timeout(
                    UNI_HEADER_READ_TIMEOUT, recv.read_exact(&mut magic)
                ).await else { return };
                if magic == crate::desktop_patch::MAGIC {
                    if let Ok(slot) = patch_slots.try_acquire_owned() {
                        tokio::spawn(async move {
                            let _slot = slot;
                            inbox.receive(recv).await;
                            signal.notify();
                        });
                    }
                } else if magic == VSP_UNI_VIDEO_MAGIC {
                    handle_incoming_vvf1_stream(
                        recv, uni_boot, reasm, spans, uni_wakeup, anchor, assembled, &key, &budget,
                    ).await;
                } else {
                    tokio::spawn(async move {
                        if &magic == VCH_MAGIC
                            && let Ok((ch_name, _)) = read_channel_open_header_after_magic(&mut recv).await
                        {
                            if ch_name == CHANNEL_CURSOR {
                                while let Ok((ft, raw)) = recv_extension_message_raw(&mut recv).await {
                                    if ft == EXT_FRAME_CURSOR
                                        && let Ok(msg) = CursorShapeMessage::decode(raw)
                                    {
                                        crate::ffi_cursor::enqueue(&cq_inner, &cursor_ready, msg);
                                    }
                                }
                            } else if ch_name == CHANNEL_CLIPBOARD {
                                while let Ok((ft, raw)) = recv_extension_message_raw(&mut recv).await {
                                    if ft == EXT_FRAME_CLIPBOARD
                                        && let Ok(msg) = ClipboardMessage::decode(raw)
                                    {
                                        let mut g = clip_inner.lock().unwrap();
                                        if g.len() >= 32 {
                                            g.pop_front();
                                        }
                                        g.push_back(msg);
                                    }
                                }
                            }
                        }
                    });
                }
            });
            // Keep ready frames in accept order, but don't let an incomplete
            // prefix or body block accept_uni for an extra timer tick.
            let pending = std::future::poll_fn(|cx| {
                std::task::Poll::Ready(std::future::Future::poll(read.as_mut(), cx).is_pending())
            }).await;
            if pending {
                stalled.retain(|(task,_,_)| !task.is_finished());
                stalled.push_back((readers.spawn(read), priority, Instant::now()));
            }
        }
    });

    let bi_conn = ctx.connection;
    let bi_sock = ctx.hybrid_socket;
    let nq = ctx.notice_q;
    let hfq = ctx.host_file_offers_q;
    let e2e_ref = ctx.e2e_analyzer;
    let gen_ref = ctx.last_path_generation;
    let reset_cnt_ref = ctx.path_reset_count;
    let confirmed_ep_ref = ctx.confirmed_tunnel_epoch;
    tokio::spawn(async move {
        while let Ok((send, mut recv)) = bi_conn.accept_bi().await {
            let microphone = ctx.microphone.clone();
            let gamepads = ctx.gamepads.clone();
            let pad_ready = pad_ready.clone();
            let privacy = ctx.privacy.clone();
            let debug = ctx.network_debug.clone();
            let (
                nq_inner,
                hfq_inner,
                e2e_inner,
                gen_inner,
                cnt_inner,
                c_for_rtt,
                sock_ref,
                ep_ref,
                tw_bi_in,
                reasm_bi_in,
                fb_seq_in,
            ) = (
                nq.clone(),
                hfq.clone(),
                e2e_ref.clone(),
                gen_ref.clone(),
                reset_cnt_ref.clone(),
                bi_conn.clone(),
                bi_sock.clone(),
                confirmed_ep_ref.clone(),
                tw_tracker_bi.clone(),
                reasm_bi.clone(),
                fb_seq_bi.clone(),
            );
            tokio::spawn(async move {
                let Ok((ft, raw)) = read_control_frame_raw(&mut recv).await else { return };
                if ft == crate::protocol::FRAME_NETWORK_SAMPLE {
                    debug.answer(&raw, send).await;
                    return;
                }
                if ft == FRAME_SESSION_CONTROL
                    && let Ok(notice) = SessionControlNotice::decode(raw)
                {
                    if notice.kind == crate::protocol::NOTICE_HOST_GAMEPAD_CAPABILITIES {
                        if gamepads.lock().unwrap().receive_grant(&notice.extra_payload) {
                            pad_ready.notify_feedback();
                        }
                        return;
                    }
                    if notice.kind == crate::protocol::NOTICE_HOST_MIC_STOPPED {
                        microphone.receive_stop(&notice.extra_payload);
                        return;
                    }
                    if notice.kind == crate::protocol::NOTICE_HOST_DISPLAY_MISMATCH {
                        privacy.receive_display_mismatch(&notice.extra_payload, Instant::now());
                        return;
                    }
                    if notice.kind == crate::protocol::NOTICE_HOST_DISPLAY_WAIT {
                        // A static desktop may not produce another decoder callback.
                        // Repeat the last real receipt on renewal without requesting
                        // another keyframe or consuming the network sample window.
                        if privacy.receive_display_wait(&notice.extra_payload, Instant::now()) {
                            let reasm = reasm_bi_in.lock().unwrap();
                            if !reasm.is_auto_confirm_ltr() && !reasm.needs_ltr_repair(0)
                                && reasm.track_gates.get(&0).is_some_and(|g| g.last_decoded_frame_id.is_some())
                            {
                                let fb = progress_feedback(&reasm, || fb_seq_in.fetch_add(1, Ordering::AcqRel));
                                let mtu = c_for_rtt.max_datagram_size()
                                    .unwrap_or(TransportFeedbackPacket::MAX_SAFE_FEEDBACK_BYTES);
                                let _ = c_for_rtt.send_datagram(fb.encode_bounded(mtu));
                            }
                        }
                        return;
                    }
                    if notice.kind == crate::protocol::NOTICE_HOST_PRIVACY_STATE {
                        privacy.receive(&notice.extra_payload);
                        return;
                    }
                    if notice.kind == NOTICE_HOST_FILE_OFFER {
                        if let Ok(js) = String::from_utf8(notice.extra_payload) {
                            let mut q = hfq_inner.lock().unwrap();
                            if q.len() >= 16 {
                                q.pop_front();
                            }
                            q.push_back(js);
                        }
                        return;
                    }
                    if notice.kind == NOTICE_PATH_MIGRATED
                        && let Ok(pm) = serde_json::from_slice::<PathMigratedNoticePayload>(
                            &notice.extra_payload,
                        )
                    {
                        let mut advanced = false;
                        loop {
                            let prev = gen_inner.load(Ordering::Acquire);
                            if pm.generation <= prev {
                                break;
                            }
                            if gen_inner
                                .compare_exchange(
                                    prev,
                                    pm.generation,
                                    Ordering::AcqRel,
                                    Ordering::Acquire,
                                )
                                .is_ok()
                            {
                                advanced = true;
                                break;
                            }
                        }
                        if advanced {
                            ep_ref.store(sock_ref.current_tunnel_epoch(), Ordering::Release);
                            let hint_us = if pm.rtt_hint_us > 0 {
                                pm.rtt_hint_us
                            } else {
                                c_for_rtt.rtt().as_micros() as u32
                            };
                            e2e_inner.lock().unwrap().on_path_changed(hint_us);
                            cnt_inner.fetch_add(1, Ordering::Relaxed);
                            // [P1-2]: Passive watch-only stream immediate 0x04 post-migration confirmation!
                            let max_fb = c_for_rtt
                                .max_datagram_size()
                                .unwrap_or(TransportFeedbackPacket::MAX_SAFE_FEEDBACK_BYTES);
                            let maybe_fb = {
                                let reasm = reasm_bi_in.lock().unwrap();
                                let mut tw = tw_bi_in.lock().unwrap();
                                take_post_migration_confirmation_feedback(
                                    &reasm,
                                    &mut tw,
                                    || fb_seq_in.fetch_add(1, Ordering::AcqRel),
                                )
                            };
                            if let Some(fb) = maybe_fb {
                                let _ = c_for_rtt.send_datagram(fb.encode_bounded(max_fb));
                            }
                        }
                    }
                    let mut g = nq_inner.lock().unwrap();
                    if g.len() >= 16 {
                        g.pop_front();
                    }
                    g.push_back(notice);
                }
            });
        }
        vr_close.notify();
        ar_close.notify();
    });
}

/// Resets arrival tracker state on path migration and builds a zero-window `0x04`
/// confirmation feedback packet when media had been observed on the previous path.
pub(crate) fn take_post_migration_confirmation_feedback(
    reasm: &VideoFrameReassembler,
    tw: &mut TwSeqArrivalTracker,
    alloc_seq: impl FnOnce() -> u32,
) -> Option<TransportFeedbackPacket> {
    let had_media = tw.has_observed_media();
    tw.reset();
    if !had_media {
        return None;
    }
    Some(progress_feedback(reasm, alloc_seq))
}

fn progress_feedback(
    reasm: &VideoFrameReassembler,
    alloc_seq: impl FnOnce() -> u32,
) -> TransportFeedbackPacket {
    let (pending, decode_us) = reasm.pressure(Instant::now());
    let mut fb = reasm.build_periodic_feedback_with_seq(alloc_seq, 0, 0, pending, Vec::new());
    fb.avg_decode_time_us = decode_us;
    if reasm.needs_ltr_repair(0) {
        fb.ltr_control_byte |= TransportFeedbackPacket::LTR_CTRL_REQUEST_REPAIR;
    }
    fb
}
