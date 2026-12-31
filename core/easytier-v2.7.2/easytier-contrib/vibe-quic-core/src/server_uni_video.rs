//! Track-A `VVF1` Unidirectional Video Stream Dispatcher:
//! - Decoupled from `server_media.rs` to keep every production module `< 600` lines;
//! - Implements `DatagramChannel::is_migration_clamped` (clamping Track-B stripes to `1120 B`
//!   during unvalidated migration);
//! - Feeds `q_stats.path.congestion_events` (including L4S ECN-CE) into `VibeGccController::observe_quic_path_stats`
//!   and syncs `SCReAMv2` `pacing_burst_slack_x100` onto `SharedGccPacingHandle`.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use bytes::Bytes;
use quinn::{SendDatagramError, VarInt};

use crate::dgram_video::{
    ERR_VIDEO_STREAM_DEADLINE_EXPIRED, ERR_VIDEO_STREAM_SUPERSEDED, VideoStreamFrameHeader,
};
use crate::observability::ObservabilityProbePacket;
use crate::packetizer::{DatagramChannel, UNI_VIDEO_STREAM_PRIORITY, UniVideoStreamMeta};
use crate::protocol::{VIDEO_FLAG_KEYFRAME, VIDEO_FLAG_LTR_REPAIR};
use crate::server::{QueuedUniVideoJob, TrackUniVideoDispatcher, VibeServerState};
use crate::server_video_tail::await_ack;

#[cfg(test)]
mod tests;

const UNI_STREAM_PACE_CHUNK_BYTES: usize = 32 * 1024;
// One short burst (about 21 ms at 144 Hz), not a second jitter buffer.
// Larger single frames remain legal up to the existing per-frame cap.
const MAX_QUEUED_DELTAS: usize = 3;
const DELTA_BURST_BYTES: usize = 1024 * 1024;

fn anchor_write_grace(rtt: Duration) -> Duration {
    (rtt * 2).clamp(Duration::from_millis(25), Duration::from_millis(400))
}

pub(crate) struct ServerQuicVideoChannel<'a> {
    pub input: crate::input_timing::InputEcho,
    pub client: &'a crate::server::ServerClient,
    pub state: &'a Arc<VibeServerState>,
    pub session_id: u64,
    pub epoch: u32,
    pub mark_slot: u8,
    pub active_slots: u8,
}

// Estimate only the queued part of the writer backlog. A new burst gets
// one frame of slack even if the current pacing estimate is very low.
// Waiting two periods by itself is pressure, including on a stalled path.
fn prediction_wait_exceeded(age: Duration, bytes: usize, fps_x100: u32, paced_kbps: u64) -> bool {
    let period_us = 100_000_000 / u64::from(fps_x100.clamp(1500, 24000));
    let waited = age.as_micros().min(u128::from(u64::MAX)) as u64;
    if waited < period_us {
        return false;
    }
    let limit = (2 * period_us).min(85_000);
    let drain = (bytes as u64).saturating_mul(8_000)
        .checked_div(paced_kbps).unwrap_or(0);
    waited.saturating_add(drain) >= limit
}

// Datagram and reliable video share the same transport. Check unsent
// datagrams too, not just jobs waiting for the reliable writer. Allow at
// least one full FEC train and two paced frame periods before deferring.
const TRAIN_SLACK: usize = 128 * 1024;

fn datagram_pressure(queued: usize, fps_x100: u32, paced_kbps: u64) -> bool {
    let bytes = paced_kbps.saturating_mul(25_000) / u64::from(fps_x100.clamp(1500, 24000));
    queued as u64 >= bytes.clamp(TRAIN_SLACK as u64, DELTA_BURST_BYTES as u64)
}

// Inspect the writer BEFORE the next predicted picture is encoded.
// Rejecting an already encoded reference otherwise forces a large IDR.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_prediction_backed_up(handle: u64, session: u64) -> i32 {
    crate::ffi_catch!(0, || {
        let Some(server) = crate::get_server(handle) else {
            return 0;
        };
        let Some(client) = server.state.streaming_client() else {
            return 0;
        };
        if client.media_session_id.load(Ordering::Acquire) != session {
            return 0;
        }
        let unsent = crate::congestion::DATAGRAM_TX_BYTES
            .saturating_sub(std::mem::size_of::<Bytes>())
            .saturating_sub(client.conn.datagram_send_buffer_space());
        if unsent >= TRAIN_SLACK {
            let fps = server.state.bootstrap.read().unwrap().active_fps_x100;
            if datagram_pressure(unsent, fps, server.state.pacing_handle.effective_paced_ceiling_kbps()) {
                return 1;
            }
        }
        let Some(track) = client.uni_video.get(&0) else {
            return 0;
        };
        // Reserve the last of three slots for the frame being encoded.
        let (at, bytes) = {
            let queue = track.queue.lock().unwrap();
            if queue.is_empty() {
                return 0;
            }
            let epoch = server.state.media_epoch.load(Ordering::Acquire);
            let mut pending = queue.iter().filter(|f| {
                !f.is_keyframe && f.session_id == session && f.media_epoch == epoch
            });
            let Some(first) = pending.next() else { return 0 };
            let bytes = first.vvf1_frame.len();
            if bytes >= DELTA_BURST_BYTES / 2 || pending.next().is_some() {
                return 1;
            }
            (first.queued_at, bytes)
        };
        drop(track);
        let age = at.elapsed();
        // Never acquire the bootstrap lock for an empty or just-fed writer.
        if age < Duration::from_micros(4_166) {
            return 0;
        }
        let fps = server.state.bootstrap.read().unwrap().active_fps_x100;
        let rate = server.state.pacing_handle.effective_paced_ceiling_kbps();
        i32::from(prediction_wait_exceeded(age, bytes, fps, rate))
    })
}

impl DatagramChannel for ServerQuicVideoChannel<'_> {
    fn input_echo(&self) -> crate::input_timing::InputEcho {
        self.input
    }
    #[inline]
    fn max_datagram_size(&self) -> Option<usize> {
        self.client.conn.max_datagram_size()
    }

    #[inline]
    fn datagram_space(&self) -> usize {
        self.client.conn.datagram_send_buffer_space()
    }

    #[inline]
    fn is_migration_clamped(&self) -> bool {
        self.state.pacing_handle.is_migration_clamp_active()
    }

    #[inline]
    fn send_datagram(&self, data: Bytes) -> Result<(), SendDatagramError> {
        self.client.conn.send_datagram(data)
    }

    fn send_uni_video_stream(
        &self,
        vvf1_frame: Bytes,
        meta: UniVideoStreamMeta,
        probe: Option<ObservabilityProbePacket>,
    ) -> Result<bool, String> {
        let new_is_keyframe = (meta.flags & VIDEO_FLAG_KEYFRAME) != 0;
        let is_repair = (meta.flags & VIDEO_FLAG_LTR_REPAIR) != 0;
        if self.state.wire_observability_enabled.load(Ordering::Relaxed) {
            self.state
                .network_debug
                .note_frame(vvf1_frame.len(), new_is_keyframe);
        }
        let now_inst = Instant::now();
        let disp = self
            .client
            .uni_video
            .entry(meta.track_id)
            .or_insert_with(TrackUniVideoDispatcher::new)
            .value()
            .clone();

        {
            // A StartSession or takeover may have completed while the
            // packetizer assembled the frame. Never clear its repair state.
            let active = self.state.active_connection.read().unwrap();
            if !active
                .as_ref()
                .is_some_and(|c| std::ptr::eq(c.as_ref(), self.client))
            {
                return Ok(false);
            }
            let mut q = disp.queue.lock().unwrap();
            let active_guard = disp.active_meta.lock().unwrap();
            if self.session_id == 0
                || self.session_id != self.client.media_session_id.load(Ordering::Acquire)
                || self.epoch != self.state.media_epoch.load(Ordering::Acquire)
                || (self.epoch & 15) as u8 != meta.media_epoch_low4
            {
                return Ok(false);
            }
            if q.back().is_some_and(|j| {
                j.session_id == self.session_id
                    && j.media_epoch == self.epoch
                    && crate::seq_arith::seq_gt_u32(j.frame_id, meta.frame_id)
            }) {
                self.state.network_debug.rejected.fetch_add(1, Ordering::Relaxed);
                return Ok(false);
            }
            let before_len = q.len();
            // Keep the protected in-progress anchor, but only the newest
            // queued IDR. A replacement makes every queued prediction obsolete.
            q.retain(|j| {
                !new_is_keyframe && j.session_id == self.session_id && j.media_epoch == self.epoch
            });
            let evicted = (before_len - q.len()) as u32;
            if evicted > 0 {
                self.state
                    .uni_video_preempt_resets
                    .fetch_add(evicted, Ordering::Relaxed);
            }

            // A large P-frame is not independently decodable. Replacing an
            // unsent P with a newer P loses the reference even on localhost.
            // Keep the accepted prefix in FIFO order. Refuse the new input
            // synchronously on overload so the encoder can anchor the next one.
            if !new_is_keyframe {
                // A repair referencing the old long-term slot must not race
                // the IDR that replaces the reference set. Ordinary P frames
                // instead follow that new IDR and remain eligible for FIFO.
                if is_repair
                    && (q.iter().any(|j| j.is_keyframe)
                        || active_guard.as_ref().is_some_and(|a| a.2)
                        || disp.keyframe_tails.pending())
                {
                    self.state.network_debug.rejected.fetch_add(1, Ordering::Relaxed);
                    return Ok(false);
                }
                let mut count = 0;
                let mut bytes = 0;
                for queued in q.iter().filter(|j| !j.is_keyframe) {
                    count += 1;
                    bytes += queued.vvf1_frame.len();
                }
                if count >= MAX_QUEUED_DELTAS || (count > 0 && bytes + vvf1_frame.len() > DELTA_BURST_BYTES)
                {
                    self.state.network_debug.rejected.fetch_add(1, Ordering::Relaxed);
                    return Ok(false);
                }
            }
            if let Some((_, ep, active_key, _, ref cancel)) = *active_guard
                && (ep != meta.media_epoch_low4 || (new_is_keyframe && !active_key))
            {
                cancel.notify_one();
            }
            if new_is_keyframe {
                disp.keyframe_tails.supersede_predictions();
            } else {
                disp.keyframe_tails
                    .supersede_predictions_for_epoch(self.epoch);
            }
            q.push_back(QueuedUniVideoJob {
                queued_at: now_inst,
                vvf1_frame,
                frame_id: meta.frame_id,
                session_id: self.session_id,
                media_epoch: self.epoch,
                is_keyframe: new_is_keyframe,
                is_repair,
                probe,
            });
            self.admitted(meta.track_id, meta.frame_id, meta.flags);
        }
        disp.wake_notify.notify_one();

        if !disp.worker_running.swap(true, Ordering::AcqRel) {
            let fut = Writer {
                conn: self.client.conn.clone(),
                state: self.state.clone(),
                disp,
                track: meta.track_id,
            }
            .run();

            if let Ok(h) = tokio::runtime::Handle::try_current() {
                h.spawn(fut);
            } else {
                crate::vibe_runtime().spawn(fut);
            }
        }
        Ok(true)
    }
}

struct Writer {
    conn: quinn::Connection,
    state: Arc<VibeServerState>,
    disp: Arc<TrackUniVideoDispatcher>,
    track: u8,
}

enum Failure {
    Superseded,
    Expired,
    Transport,
}

impl Writer {
    async fn run(self) {
        loop {
            let (job, started, cancel) = {
                let mut queue = self.disp.queue.lock().unwrap();
                let Some(job) = queue.pop_front() else {
                    // Publish quiescence while admission is excluded. A new
                    // producer will either find this worker or start its own.
                    self.disp.worker_running.store(false, Ordering::Release);
                    return;
                };
                let started = Instant::now();
                let cancel = Arc::new(tokio::sync::Notify::new());
                *self.disp.active_meta.lock().unwrap() = Some((
                    job.frame_id,
                    (job.media_epoch & 15) as u8,
                    job.is_keyframe,
                    started,
                    cancel.clone(),
                ));
                (job, started, cancel)
            };
            if let Err(reason) = self.dispatch(&job, started, cancel).await {
                self.failed(&job, reason);
            }
            *self.disp.active_meta.lock().unwrap() = None;
        }
    }

    fn current(&self, job: &QueuedUniVideoJob) -> bool {
        self.state.media_epoch.load(Ordering::Acquire) == job.media_epoch
            && self.state.streaming_client().is_some_and(|client| {
                client.conn.stable_id() == self.conn.stable_id()
                    && client.media_session_id.load(Ordering::Acquire) == job.session_id
            })
    }

    fn failed(&self, job: &QueuedUniVideoJob, reason: Failure) {
        if matches!(reason, Failure::Superseded) {
            self.state
                .uni_video_preempt_resets
                .fetch_add(1, Ordering::Relaxed);
            return;
        }
        if matches!(reason, Failure::Expired) {
            self.state.network_debug.expired.fetch_add(1, Ordering::Relaxed);
        }
        let active = self.state.active_connection.read().unwrap();
        let Some(client) = active
            .as_ref()
            .filter(|c| c.conn.stable_id() == self.conn.stable_id())
        else {
            return;
        };
        let mut q = self.disp.queue.lock().unwrap();
        if self.state.media_epoch.load(Ordering::Acquire) != job.media_epoch
            || client.media_session_id.load(Ordering::Acquire) != job.session_id
            || self.conn.close_reason().is_some()
        {
            return;
        }
        // The failed reference makes only the dependent prefix unusable.
        // A newer anchor and everything following it must survive intact.
        let n = q.iter().take_while(|f| !f.is_keyframe && !f.is_repair).count();
        q.drain(..n);
        self.state
            .uni_video_preempt_resets
            .fetch_add(n as u32, Ordering::Relaxed);
        if !q.is_empty() {
            return;
        }
        if job.is_keyframe || job.is_repair {
            // An admitted but unsent IDR cannot suppress recovery of a still
            // desktop. No LTR preceding this failed reset is safe to reuse.
            let repair = crate::gcc::LossRecoveryAction::ColdStartIdrFallback;
            if self.track == 0 {
                self.state
                    .primary_anchor_failed(client, job.session_id, job.frame_id, repair);
            } else if let Some(entry) = self.state.track_states.get(&self.track) {
                let mut state = entry.lock().unwrap();
                state.pending_repair_requested = true;
                state.latest_recovery_action = repair;
            }
        } else {
            self.state.mark_local_uni_non_idr_drop_recovery(self.track);
        }
    }

    // An IDR can arrive before the active anchor's grace period ends. Wake
    // at the end of grace even if no more frames arrive on the desktop.
    async fn replacement(&self, job: &QueuedUniVideoJob, grace_end: Instant) {
        loop {
            self.disp.wake_notify.notified().await;
            let protected = {
                let q = self.disp.queue.lock().unwrap();
                let Some(next) = q.front() else { continue };
                if next.session_id != job.session_id || next.media_epoch != job.media_epoch {
                    return;
                }
                if !next.is_keyframe {
                    continue;
                }
                job.is_keyframe
            };
            if protected {
                tokio::time::sleep_until(grace_end.into()).await;
            }
            return;
        }
    }

    async fn dispatch(
        &self,
        job: &QueuedUniVideoJob,
        started: Instant,
        cancel: Arc<tokio::sync::Notify>,
    ) -> Result<(), Failure> {
        let rtt = self.conn.rtt();
        let ms = (rtt.as_millis() as u64).max(10);
        let ttl = if job.is_keyframe {
            (ms * 4).clamp(120, 500)
        } else {
            (ms * 3).clamp(85, 200)
        };
        let deadline = job.queued_at + Duration::from_millis(ttl);
        let grace_end = started + anchor_write_grace(rtt);
        if !self.current(job) {
            return Err(Failure::Superseded);
        }
        if Instant::now() >= deadline {
            return Err(Failure::Expired);
        }

        let pacing = &self.state.pacing_handle;
        let cwnd = pacing.enter_video_write(job.vvf1_frame.len());
        let mut stream = None;
        let mut hold_us = 0;
        let result = tokio::select! {
            biased;
            _ = cancel.notified() => Err(Failure::Superseded),
            _ = self.replacement(job, grace_end) => Err(Failure::Superseded),
            _ = tokio::time::sleep_until(deadline.into()) => Err(Failure::Expired),
            res = async {
                let send = stream.insert(self.conn.open_uni().await.map_err(|_| Failure::Transport)?);
                hold_us = job.queued_at.elapsed().as_micros().min(u128::from(u32::MAX)) as u32;
                if !self.current(job) { return Err(Failure::Superseded); }
                if Instant::now() >= deadline { return Err(Failure::Expired); }
                let _ = send.set_priority(UNI_VIDEO_STREAM_PRIORITY);
                let mut hdr = [0u8; VideoStreamFrameHeader::WIRE_LEN];
                hdr.copy_from_slice(&job.vvf1_frame[..VideoStreamFrameHeader::WIRE_LEN]);
                let emit_us = self.state.boot_mono.elapsed().as_micros() as u64;
                hdr[16..24].copy_from_slice(&emit_us.to_le_bytes());
                send.write_all(&hdr).await.map_err(|_| Failure::Transport)?;
                pacing.record_video_bytes_sent(hdr.len());
                let mut offset = hdr.len();
                let mut last_sample = Instant::now();
                while offset < job.vvf1_frame.len() {
                    if Instant::now() >= deadline { return Err(Failure::Expired); }
                    let end = (offset + UNI_STREAM_PACE_CHUNK_BYTES).min(job.vvf1_frame.len());
                    send.write_chunk(job.vvf1_frame.slice(offset..end)).await.map_err(|_| Failure::Transport)?;
                    pacing.record_video_bytes_sent(end - offset);
                    offset = end;
                    if last_sample.elapsed() >= Duration::from_millis(25) {
                        self.state.sample_video_path(&self.conn, None);
                        last_sample = Instant::now();
                    }
                }
                // Ready writes may run through an entire frame in one poll,
                // before select gets another chance to process a deadline.
                if !self.current(job) { return Err(Failure::Superseded); }
                let q = self.disp.queue.lock().unwrap();
                // Admission may have advanced the epoch while this writer
                // waited for the queue. Never publish an old ACK tail into
                // the replacement epoch, even across low-four-bit wrap.
                if self.state.media_epoch.load(Ordering::Acquire) != job.media_epoch {
                    return Err(Failure::Superseded);
                }
                if q.front().is_some_and(|f| f.is_keyframe)
                    && (!job.is_keyframe || Instant::now() >= grace_end) {
                    return Err(Failure::Superseded);
                }
                if Instant::now() >= deadline { return Err(Failure::Expired); }
                send.finish().map_err(|_| Failure::Transport)?;
                let tail = if job.is_keyframe {
                    let token = Arc::new(tokio::sync::Notify::new());
                    self.disp.keyframe_tails.track(&token);
                    token.notified_owned()
                } else {
                    self.disp.keyframe_tails.prediction(job.media_epoch)
                };
                Ok(tail)
            } => res,
        };
        let tail = match result {
            Ok(tail) => tail,
            Err(reason) => {
                if let Some(mut send) = stream {
                    let code = if matches!(reason, Failure::Superseded) {
                        ERR_VIDEO_STREAM_SUPERSEDED
                    } else {
                        ERR_VIDEO_STREAM_DEADLINE_EXPIRED
                    };
                    let _ = send.reset(VarInt::from_u32(code));
                }
                return Err(reason);
            }
        };
        let tail_guard = cwnd.finished();
        let now_us = self.state.sample_video_path(&self.conn, None);
        if let Some(mut probe) = job.probe {
            if probe.timing.host_pacer_hold_us == 0 {
                probe.timing.host_pacer_hold_us = hold_us;
            }
            probe.server_eof_send_ts_us = now_us;
            let _ = self.conn.send_datagram(probe.encode());
        }
        let deadline = deadline.max(Instant::now() + Duration::from_millis(60));
        tokio::spawn(await_ack(
            stream.expect("finished stream"),
            tail_guard,
            deadline.into(),
            tail,
            self.state.uni_video_preempt_resets.clone(),
        ));
        Ok(())
    }
}
