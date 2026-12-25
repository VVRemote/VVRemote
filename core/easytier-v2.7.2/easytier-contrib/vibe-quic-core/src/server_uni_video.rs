//! Track-A `VVF1` Unidirectional Video Stream Dispatcher (`ServerQuicVideoChannel`, `< 315` lines):
//! - Decoupled from `server_media.rs` to keep every production module `< 600` lines;
//! - Implements `DatagramChannel::is_migration_clamped` (clamping Track-B stripes to `1120 B`
//!   during unvalidated migration);
//! - Feeds `q_stats.path.congestion_events` (including L4S ECN-CE) into `VibeGccController::observe_quic_path_stats`
//!   and syncs `SCReAMv2` `pacing_burst_slack_x100` onto `SharedGccPacingHandle`.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use quinn::{SendDatagramError, VarInt};

use crate::congestion::SharedGccPacingHandle;
use crate::dgram_video::{
    ERR_VIDEO_STREAM_DEADLINE_EXPIRED, ERR_VIDEO_STREAM_SUPERSEDED, VideoStreamFrameHeader,
};
use crate::observability::ObservabilityProbePacket;
use crate::packetizer::{DatagramChannel, UNI_VIDEO_STREAM_PRIORITY, UniVideoStreamMeta};
use crate::protocol::{VIDEO_FLAG_KEYFRAME, VIDEO_FLAG_LTR_REPAIR};
use crate::seq_arith::epoch4_is_newer;
use crate::server_video_tail::{MAX_KEYFRAMES, await_ack};
use crate::server::{QueuedUniVideoJob, TrackUniVideoDispatcher, VibeServerState};

const UNI_STREAM_PACE_CHUNK_BYTES: usize = 32 * 1024;
const STALLED_KEYFRAME_PREEMPT_AGE: Duration = Duration::from_millis(25);
// One short burst (about 21 ms at 144 Hz), not a second jitter buffer.
// Larger single frames remain legal up to the existing per-frame cap.
const MAX_QUEUED_DELTAS: usize = 3;
const DELTA_BURST_BYTES: usize = 1024 * 1024;

pub(crate) struct ServerQuicVideoChannel<'a> {
    pub input: crate::input_timing::InputEcho,
    pub client: &'a crate::server::ServerClient,
    pub state: &'a Arc<VibeServerState>,
}

// Inspect the writer BEFORE the next predicted picture is encoded.
// Rejecting an already encoded reference otherwise forces a large IDR.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_prediction_backed_up(handle: u64, session: u64) -> i32 {
    crate::ffi_catch!(0, || {
        let Some(server) = crate::get_server(handle) else { return 0; };
        let Some(client) = server.state.streaming_client() else { return 0; };
        if client.media_session_id.load(Ordering::Acquire) != session { return 0; }
        let Some(track) = client.uni_video.get(&0) else { return 0; };
        let queue = track.queue.lock().unwrap();
        let mut pending = 0;
        let mut bytes = 0;
        for f in queue.iter().filter(|f| !f.is_keyframe) {
            pending += 1;
            bytes += f.vvf1_frame.len();
        }
        i32::from(pending >= MAX_QUEUED_DELTAS - 1 || bytes >= DELTA_BURST_BYTES / 2)
    })
}

impl DatagramChannel for ServerQuicVideoChannel<'_> {
    fn input_echo(&self) -> crate::input_timing::InputEcho { self.input }
    #[inline]
    fn max_datagram_size(&self) -> Option<usize> {
        self.client.conn.max_datagram_size()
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
        if self.state.wire_observability_enabled.load(Ordering::Relaxed) {
            self.state.network_debug.note_frame(vvf1_frame.len(), new_is_keyframe);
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
            let mut q = disp.queue.lock().unwrap();
            let active_guard = disp.active_meta.lock().unwrap();

            // A large P-frame is not independently decodable. Replacing an
            // unsent P with a newer P loses the reference even on localhost.
            // Keep the accepted prefix in FIFO order. Refuse the new input
            // synchronously on overload so the encoder can anchor the next one.
            if !new_is_keyframe {
                // A repair referencing the old long-term slot must not race
                // the IDR that replaces the reference set. Ordinary P frames
                // instead follow that new IDR and remain eligible for FIFO.
                if meta.flags & VIDEO_FLAG_LTR_REPAIR != 0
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
                if count >= MAX_QUEUED_DELTAS
                    || (count > 0 && bytes + vvf1_frame.len() > DELTA_BURST_BYTES)
                {
                    self.state.network_debug.rejected.fetch_add(1, Ordering::Relaxed);
                    return Ok(false);
                }
            }
            if let Some((_, act_ep, act_kf, started, ref cancel)) = *active_guard {
                let epoch_newer = epoch4_is_newer(meta.media_epoch_low4, act_ep);
                let elapsed = now_inst.saturating_duration_since(started);
                if epoch_newer
                    || (new_is_keyframe && (!act_kf || elapsed >= STALLED_KEYFRAME_PREEMPT_AGE))
                {
                    cancel.notify_one();
                }
            }
            let before_len = q.len();
            q.retain(|j| {
                !epoch4_is_newer(meta.media_epoch_low4, j.media_epoch_low4)
                    && (!new_is_keyframe || j.is_keyframe)
            });
            if new_is_keyframe {
                while q.len() >= MAX_KEYFRAMES {
                    q.pop_front();
                }
            }
            let evicted = (before_len - q.len()) as u32;
            if evicted > 0 {
                self.state
                    .uni_video_preempt_resets
                    .fetch_add(evicted, Ordering::Relaxed);
                if new_is_keyframe
                    && let Some((_, _, _, _, ref cancel)) = *active_guard
                {
                    cancel.notify_one();
                }
            }

            q.push_back(QueuedUniVideoJob {
                queued_at: now_inst,
                vvf1_frame,
                frame_id: meta.frame_id,
                media_epoch_low4: meta.media_epoch_low4,
                is_keyframe: new_is_keyframe,
                probe,
            });
        }
        disp.wake_notify.notify_one();

        if !disp.worker_running.swap(true, Ordering::AcqRel) {
            let conn = self.client.conn.clone();
            let st_for_gcc = self.state.clone();
            let pacing: Arc<SharedGccPacingHandle> = self.state.pacing_handle.clone();
            let boot_mono = self.state.boot_mono;
            let preempt_cnt: Arc<AtomicU32> = self.state.uni_video_preempt_resets.clone();
            let disp_worker = disp.clone();
            let worker_track_id = meta.track_id;

            let fut = async move {
                loop {
                    // Publish the queued -> active transition under the same
                    // lock used for admission. A concurrent repair must see one
                    // or the other, never an empty gap between the two.
                    let next_job = {
                        let mut queue = disp_worker.queue.lock().unwrap();
                        queue.pop_front().map(|job| {
                            let cancel = Arc::new(tokio::sync::Notify::new());
                            *disp_worker.active_meta.lock().unwrap() = Some((
                                job.frame_id, job.media_epoch_low4, job.is_keyframe,
                                Instant::now(), cancel.clone(),
                            ));
                            (job, cancel)
                        })
                    };
                    let Some((job, cancel_notify)) = next_job else {
                        disp_worker.worker_running.store(false, Ordering::Release);
                        if disp_worker.queue.lock().unwrap().is_empty() {
                            break;
                        }
                        if disp_worker.worker_running.swap(true, Ordering::AcqRel) {
                            break;
                        }
                        continue;
                    };

                    let cwnd_guard = pacing.enter_video_uni_stream();
                    pacing.arm_video_uni_serialization_lease(job.vvf1_frame.len());
                    if job.is_keyframe {
                        disp_worker.keyframe_tails.track(&cancel_notify);
                    }

                    let srtt_ms = (conn.rtt().as_millis() as u64).max(10);
                    let deadline = Duration::from_millis(if job.is_keyframe {
                        (srtt_ms * 4).clamp(120, 500)
                    } else {
                        (srtt_ms * 3).clamp(85, 200)
                    });
                    // Time already spent in the dispatch queue counts against the
                    // transport limit. Never give queued frames a fresh deadline.
                    let deadline_at = tokio::time::Instant::from_std(job.queued_at + deadline);

                    let sample_stream_gcc =
                        |st: &Arc<VibeServerState>, c: &quinn::Connection| -> u64 {
                            let q_stats = c.stats();
                            let rtt_us = c.rtt().as_micros() as u64;
                            let now_us = boot_mono.elapsed().as_micros() as u64;
                            let dec = st.gcc.lock().unwrap().observe_quic_path_stats(
                                rtt_us,
                                q_stats.path.sent_packets,
                                q_stats.path.lost_packets,
                                q_stats.path.congestion_events,
                                now_us,
                            );
                            st.pacing_handle
                                .update_recommended_kbps(dec.recommended_encoder_bitrate_kbps);
                            st.pacing_handle
                                .set_pacing_burst_slack_x100(dec.pacing_burst_slack_x100);
                            st.publish_media_sample(dec);
                            now_us
                        };

                    let open_res = tokio::select! {
                        biased;
                        _ = cancel_notify.notified() => {
                            pacing.clear_video_uni_serialization_lease();
                            preempt_cnt.fetch_add(1, Ordering::Relaxed);
                            // Superseded by a new anchor or epoch. Do not arm a second IDR.
                            None
                        }
                        _ = tokio::time::sleep_until(deadline_at) => {
                            st_for_gcc.network_debug.expired.fetch_add(1, Ordering::Relaxed);
                            pacing.clear_video_uni_serialization_lease();
                            if !job.is_keyframe {
                                st_for_gcc.mark_local_uni_non_idr_drop_recovery(worker_track_id);
                            }
                            None
                        }
                        res = conn.open_uni() => res.ok(),
                    };

                    if let Some(mut send) = open_res {
                        let dispatch_us = job.queued_at.elapsed().as_micros().min(u128::from(u32::MAX)) as u32;
                        let _ = send.set_priority(UNI_VIDEO_STREAM_PRIORITY);
                        let write_fut = async {
                            let mut offset = 0usize;
                            if job.vvf1_frame.len() >= VideoStreamFrameHeader::WIRE_LEN {
                                let mut hdr_buf = [0u8; VideoStreamFrameHeader::WIRE_LEN];
                                hdr_buf.copy_from_slice(
                                    &job.vvf1_frame[..VideoStreamFrameHeader::WIRE_LEN],
                                );
                                let emit_ts_us = boot_mono.elapsed().as_micros() as u64;
                                hdr_buf[16..24].copy_from_slice(&emit_ts_us.to_le_bytes());
                                send.write_all(&hdr_buf).await?;
                                pacing.record_video_bytes_sent(VideoStreamFrameHeader::WIRE_LEN);
                                offset = VideoStreamFrameHeader::WIRE_LEN;
                            }
                            let mut last_sample = Instant::now();
                            while offset < job.vvf1_frame.len() {
                                let end =
                                    (offset + UNI_STREAM_PACE_CHUNK_BYTES).min(job.vvf1_frame.len());
                                send.write_chunk(job.vvf1_frame.slice(offset..end)).await?;
                                pacing.record_video_bytes_sent(end - offset);
                                offset = end;
                                if last_sample.elapsed() >= Duration::from_millis(25) {
                                    let _ = sample_stream_gcc(&st_for_gcc, &conn);
                                    last_sample = Instant::now();
                                }
                            }
                            Ok::<(), std::io::Error>(())
                        };
                        tokio::select! {
                            biased;
                            _ = cancel_notify.notified() => {
                                pacing.clear_video_uni_serialization_lease();
                                let _ = send.reset(VarInt::from_u32(ERR_VIDEO_STREAM_SUPERSEDED));
                                preempt_cnt.fetch_add(1, Ordering::Relaxed);
                                // Superseded by a new anchor or epoch. Do not arm a second IDR.
                            }
                            _ = tokio::time::sleep_until(deadline_at) => {
                            st_for_gcc.network_debug.expired.fetch_add(1, Ordering::Relaxed);
                                pacing.clear_video_uni_serialization_lease();
                                let _ = send.reset(VarInt::from_u32(ERR_VIDEO_STREAM_DEADLINE_EXPIRED));
                                if !job.is_keyframe {
                                    st_for_gcc.mark_local_uni_non_idr_drop_recovery(worker_track_id);
                                }
                            }
                            res = write_fut => {
                                if res.is_ok() {
                                    let _ = send.finish();
                                    let tail_guard = pacing.enter_video_uni_tail_ack();
                                    drop(cwnd_guard);
                                    let now_us = sample_stream_gcc(&st_for_gcc, &conn);
                                    if let Some(mut p) = job.probe {
                                        if p.timing.host_pacer_hold_us == 0 {
                                            p.timing.host_pacer_hold_us = dispatch_us;
                                        }
                                        p.server_eof_send_ts_us = now_us;
                                        let _ = conn.send_datagram(p.encode());
                                    }
                                    let tail_deadline = deadline_at.max(
                                        tokio::time::Instant::now() + Duration::from_millis(60),
                                    );
                                    tokio::spawn(await_ack(
                                        send, tail_guard, tail_deadline,
                                        job.is_keyframe.then(|| cancel_notify.clone()), preempt_cnt.clone(),
                                    ));
                                } else {
                                    pacing.clear_video_uni_serialization_lease();
                                    let _ = send.reset(VarInt::from_u32(ERR_VIDEO_STREAM_DEADLINE_EXPIRED));
                                    if !job.is_keyframe {
                                        st_for_gcc.mark_local_uni_non_idr_drop_recovery(worker_track_id);
                                    }
                                }
                            }
                        }
                    }

                    *disp_worker.active_meta.lock().unwrap() = None;
                }
            };

            if let Ok(h) = tokio::runtime::Handle::try_current() {
                h.spawn(fut);
            } else {
                crate::vibe_runtime().spawn(fut);
            }
        }
        Ok(true)
    }
}
