//! Recovery is driven by decode progress, not by the bitrate sample cadence.
use crate::client::VibeQuicClient;
use crate::gcc::{LossRecoveryAction, VibeAbrDecision};
use crate::protocol::VIDEO_FLAG_KEYFRAME;
use crate::reasm_order_gate::REPAIR_STEADY_STATE_COOLDOWN;
use crate::reassembler::MAX_REPAIR_FEEDBACK_RETRIES;
use crate::seq_arith::{seq_ge_u32, seq_gt_u32};
use crate::server::{ServerClient, VibeServerState};
use std::sync::atomic::Ordering::{Acquire, Relaxed};
use std::time::Duration;

impl VibeServerState {
    // A run of small frames can last seconds without a single stream write.
    // Reuse the same path counters, sampling at most once per 50 ms between writes.
    pub(crate) fn sample_video_path(
        &self,
        conn: &quinn::Connection,
        datagram: Option<&ServerClient>,
    ) -> u64 {
        let now = self.boot_mono.elapsed().as_micros() as u64;
        if datagram.is_some_and(|c| now.saturating_sub(c.last_video_path_us.load(Relaxed)) < 50_000)
        {
            return now;
        }
        let owner = self.active_connection.read().unwrap();
        let Some(client) = owner.as_ref().filter(|c| {
            c.conn.stable_id() == conn.stable_id() && c.media_session_id.load(Acquire) != 0
        }) else {
            return now;
        };
        client.last_video_path_us.fetch_max(now, Relaxed);
        drop(owner);
        let mut gcc = self.gcc.lock().unwrap();
        let path = conn.stats().path;
        let dec = gcc.observe_video_path(
            conn.rtt().as_micros() as u64,
            path.sent_packets,
            path.lost_packets,
            path.congestion_events,
            now,
            self.pacing_handle.effective_video_kbps(),
        );
        drop(gcc);
        self.pacing_handle
            .update_recommended_kbps(dec.recommended_encoder_bitrate_kbps);
        self.pacing_handle
            .set_pacing_burst_slack_x100(dec.pacing_burst_slack_x100);
        self.publish_media_sample(dec);
        now
    }

    pub(crate) fn video_fec(
        &self,
        primary_prediction: bool,
        requested: Option<u8>,
        minimum: usize,
        slices: &[&[u8]],
    ) -> (u8, usize) {
        let (pct, minimum) = match requested {
            Some(pct @ 0..=3) => (pct, minimum),
            _ => {
                let abr = self.latest_abr.read().unwrap();
                let pct = requested.unwrap_or(abr.recommended_fec_pct);
                let extra = if primary_prediction && pct >= 4 {
                    recovery_parity(
                        pct,
                        abr.target_max_bitrate_kbps,
                        abr.recommended_encoder_bitrate_kbps,
                        slices.iter().map(|s| s.len()).sum(),
                    )
                } else {
                    0
                };
                (pct, minimum.max(extra))
            }
        };
        // Keep the sparse-loss rule for tiny updates. Explicit minima win.
        if pct == 1 && minimum == 0 && slices.iter().map(|s| s.len()).sum::<usize>() < 16 * 1024 {
            (0, 0)
        } else {
            (pct, minimum)
        }
    }
}

// Small predictive frames often have just one parity shard. Protect against
// a second loss when rate control has already freed space for redundancy.
pub(crate) fn recovery_parity(fec: u8, target: u32, rate: u32, bytes: usize) -> usize {
    if fec < 4 || rate >= target / 2 || bytes < 1_400 {
        return 0;
    }
    let cap = if bytes < 4_000 { 2 } else { 4 };
    usize::from(fec.saturating_add(1) / 3).clamp(2, cap)
}

/// Loss reports and reliable-stream statistics use the same host clock. A
/// clean packet between two bursts is not a reason to reset the encoder.
#[derive(Default)]
pub(crate) struct RecoveryWindow {
    hold_until: u64,
    limited_until: u64,
    parity: u8,
    last_overflow: Option<u64>,
    retry_after: u64,
    retry_rate: f64,
}

impl RecoveryWindow {
    // A second queue overflow while probing the same link identifies a
    // repeatable bottleneck. Keep the first rate of the burst, not the
    // progressively reduced rates of its subsequent loss notifications.
    pub fn note_overflow(&mut self, now: u64, rate: f64) {
        if let Some(previous) = self.last_overflow {
            let gap = now.saturating_sub(previous);
            if (800_000..6_000_000).contains(&gap) {
                self.retry_after = now.saturating_add(4_000_000);
                self.retry_rate = rate * 0.70;
            }
        }
        self.last_overflow = Some(now);
    }

    pub fn observe(&mut self, now: u64, loss: f64, queued: bool) {
        if loss < 0.002 && !queued {
            return;
        }
        if queued || loss > 0.08 {
            self.limited_until = now.saturating_add(2_000_000);
        }
        self.hold_until = now.saturating_add(if queued { 600_000 } else { 350_000 });
        // A queue without loss should drain, not carry extra parity.
        self.parity = if loss < 0.002 {
            0
        } else {
            (4.0 + (loss * 165.0).ceil()).clamp(5.0, 14.0) as u8
        };
    }

    pub fn protection(&self, now: u64) -> u8 {
        if now < self.hold_until {
            self.parity
        } else {
            0
        }
    }

    pub fn can_probe(&self, now: u64, elapsed: u64) -> bool {
        now >= self.hold_until
            && elapsed
                >= if now < self.limited_until {
                    180_000
                } else {
                    40_000
                }
    }

    // After a real bottleneck the fixed additive probe is large relative to
    // a 1–4 Mbps stream. Bound growth by time, including across feedback paths.
    pub fn probe_target(&self, now: u64, elapsed: u64, rate: f64, candidate: f64) -> f64 {
        let candidate = if now < self.retry_after {
            candidate.min(self.retry_rate.max(rate))
        } else {
            candidate
        };
        if self.limited_until == 0 || now >= self.limited_until.saturating_add(4_000_000) {
            return candidate;
        }
        candidate.min(rate * (1.0 + elapsed.min(240_000) as f64 / 2_000_000.0))
    }
}

impl VibeQuicClient {
    /// A codec reset can break the reference chain without a single missing
    /// datagram. Reuse the normal repair feedback with its existing backoff.
    pub fn request_video_repair(&self) -> bool {
        if self.performance_plan.load(Acquire) == 0 || self.connection.close_reason().is_some() {
            return false;
        }
        // Lock order matches the receive loop and the in-session restart.
        let mut reasm = self.reassembler.lock().unwrap();
        let mut ready = self.received_reassembled_frames.lock().unwrap();
        let mut anchored = false;
        ready.retain(|frame| {
            if frame.track_id != 0 {
                return true;
            }
            anchored |= frame.flags & VIDEO_FLAG_KEYFRAME != 0;
            anchored
        });
        self.video_limits
            .depth
            .store(ready.len(), std::sync::atomic::Ordering::Release);
        if anchored {
            return true;
        }
        let gate = reasm.track_gates.entry(0).or_default();
        // The ordinary feedback train stops after bounded retries on a silent
        // desktop. A decoder still waiting for its first picture may explicitly
        // retry once per cooldown. Never restart the entire train or interrupt
        // an anchor that is already arriving.
        let now = std::time::Instant::now();
        let retry_silent = gate.needs_ltr_repair
            && !gate.pending_repair_feedback
            && gate.repair_retry_count >= MAX_REPAIR_FEEDBACK_RETRIES
            && !gate.is_uni_anchor_active(now)
            && gate.last_repair_feedback_at.is_some_and(|last| {
                now.saturating_duration_since(last) >= REPAIR_STEADY_STATE_COOLDOWN
            });
        if !gate.needs_ltr_repair || gate.last_acked_ltr.is_some() || retry_silent {
            gate.clear_holds();
            gate.delivered_pending_ltr = [None; 4];
            gate.confirmed_ltr_slots = [None; 4];
            gate.confirmed_is_hw = [false; 4];
            gate.valid_ltr_slots_mask = 0;
            gate.last_acked_ltr = None;
            gate.queue_chain_broken = true;
            gate.trigger_repair();
            self.rx_wakeup_notify.notify_one();
        }
        true
    }
}

impl VibeServerState {
    pub(crate) fn primary_anchor_admitted(&self, client: &ServerClient, frame_id: u32) {
        let mut anchor = client.primary_anchor.lock().unwrap();
        *anchor = Some((
            client.media_session_id.load(Acquire),
            frame_id,
            std::time::Instant::now(),
        ));
        self.latest_abr.write().unwrap().recovery_action = LossRecoveryAction::None;
    }

    pub(crate) fn primary_anchor_failed(
        &self,
        client: &ServerClient,
        session_id: u64,
        frame_id: u32,
        repair: LossRecoveryAction,
    ) {
        let mut anchor = client.primary_anchor.lock().unwrap();
        if client.media_session_id.load(Acquire) != session_id
            || anchor.is_some_and(|(s, f, _)| s != session_id || f != frame_id)
        {
            return;
        }
        *anchor = None;
        self.latest_abr.write().unwrap().recovery_action = repair;
    }

    pub(crate) fn publish_peer_feedback(
        &self,
        sender: usize,
        mut sample: VibeAbrDecision,
        decoded: Option<u32>,
    ) {
        if sample.recovery_action == LossRecoveryAction::None {
            self.publish_media_sample(sample);
            return;
        }
        let Some(client) = self
            .streaming_client()
            .filter(|c| c.conn.stable_id() == sender)
        else {
            return;
        };
        let anchor = client.primary_anchor.lock().unwrap();
        // A retry for the old reference can be delivered after its replacement.
        // A delayed retry may have no decoded frame yet. Give an outstanding
        // anchor time to arrive and be acknowledged, never suppress a new gap
        // that already acknowledges that anchor.
        if let Some((session, frame, at)) = *anchor
            && session == client.media_session_id.load(Acquire)
            && decoded.is_none_or(|ack| seq_gt_u32(frame, ack))
            && at.elapsed()
                < (client.conn.rtt() * 2)
                    .clamp(Duration::from_millis(180), Duration::from_millis(500))
        {
            sample.recovery_action = LossRecoveryAction::None;
        }
        self.publish_media_sample(sample);
    }

    /// A QUIC path sample may arrive between a gap report and the host's
    /// next tick. Only sending a new anchor clears a pending repair.
    pub(crate) fn publish_media_sample(&self, mut sample: VibeAbrDecision) {
        if let Ok(mut last) = self.latest_abr.write() {
            if sample.recovery_action == LossRecoveryAction::None {
                sample.recovery_action = last.recovery_action;
            }
            *last = sample;
        }
    }

    pub(crate) fn peer_received_anchor(&self, session: u64, id: u32) -> bool {
        self.streaming_client().is_some_and(|client| {
            client.media_session_id.load(Acquire) == session
                && self.client_has_decoded_frame.load(Acquire)
                && seq_ge_u32(self.client_last_decoded_frame_id.load(Acquire), id)
        })
    }
}

/// The client acknowledges an intact reference chain, not physical scanout.
/// A subsequent break is a new repair even within the duplicate-IDR guard.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_peer_received_anchor(server: u64, session: u64, frame: u32) -> i32 {
    crate::ffi_catch!(0, || {
        crate::get_server(server).is_some_and(|s| s.state.peer_received_anchor(session, frame))
            as i32
    })
}
