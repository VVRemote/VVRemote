//! Recovery is driven by decode progress, not by the bitrate sample cadence.
use crate::client::VibeQuicClient;
use crate::gcc::{LossRecoveryAction, VibeAbrDecision};
use crate::protocol::VIDEO_FLAG_KEYFRAME;
use crate::reasm_order_gate::REPAIR_STEADY_STATE_COOLDOWN;
use crate::reassembler::MAX_REPAIR_FEEDBACK_RETRIES;
use crate::seq_arith::{seq_ge_u32, seq_gt_u32};
use crate::server::{ServerClient, VibeServerState};
use std::sync::atomic::Ordering::Acquire;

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
        self.video_limits.depth.store(ready.len(), std::sync::atomic::Ordering::Release);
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
        *anchor = Some((client.media_session_id.load(Acquire), frame_id, std::time::Instant::now()));
        self.latest_abr.write().unwrap().recovery_action = LossRecoveryAction::None;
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
        let Some(client) = self.streaming_client().filter(|c| c.conn.stable_id() == sender) else { return };
        let anchor = client.primary_anchor.lock().unwrap();
        // A retry for the old reference can be delivered after its replacement.
        // The same 180 ms guard as the encoder applies only to older references.
        // Feedback acknowledging the new anchor is a new gap, even immediately.
        if let (Some(ack), Some((session, frame, at))) = (decoded, *anchor)
            && session == client.media_session_id.load(Acquire) && seq_gt_u32(frame, ack)
            && at.elapsed() < std::time::Duration::from_millis(180)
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
