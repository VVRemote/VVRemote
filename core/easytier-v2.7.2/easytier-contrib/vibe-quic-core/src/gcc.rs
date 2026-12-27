//! Microsecond-Grade Closed-Loop Congestion, RFC 8298 / RFC 9330 / draft-ietf-ccwg-rfc8298bis-screamv2 `SCReAMv2` Dynamic Pacing Slack
//! (`1.35x` steady direct -> `1.10x` overuse/clamp), L4S ECN-CE & Post-RAT-Handover Fast Standing-Queue
//! Drain (`0.85x` isolated / `0.70x` loss+overuse + `should_drop_pending_non_ref`), Zero-Tax Dynamic
//! FEC, Dual-Slot LTR, 0-FPS Desktop Idle Freeze, and Dual-Gate Path-Migration Controller.

use serde::{Deserialize, Serialize};

use crate::gcc_trendline::TrendlineDelayDetector;
pub use crate::ltr_tracker::{
    DEFAULT_LTR_SLOTS, LossRecoveryAction, LtrSlotTracker, MAX_LTR_SLOTS,
};
use crate::net_policy::VspScreamPacingPolicy;
use crate::protocol::TransportFeedbackPacket;
use crate::seq_arith::seq_gt_u32;

#[cfg(test)]
mod tests_jitter;
mod queue_delay;
use queue_delay::QueueDelay;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BandwidthUsageState {
    Normal = 0,
    Underusing = 1,
    Overusing = 2,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct VibeAbrDecision {
    pub state: BandwidthUsageState,
    pub target_max_bitrate_kbps: u32,
    pub min_floor_bitrate_kbps: u32,
    pub recommended_encoder_bitrate_kbps: u32,
    pub single_frame_vbv_bytes: u32,
    pub recommended_fec_pct: u8,
    pub recovery_action: LossRecoveryAction,
    pub next_ltr_mark_slot: u8,
    pub trendline_slope: f64,
    pub adaptive_threshold_gamma: f64,
    pub observed_recv_rate_kbps: u32,
    pub loss_ratio: f64,
    /// `SCReAMv2` pacing burst slack (`135` = `1.35x` on steady direct links; `110` = `1.10x` on overuse/clamp/relay).
    pub pacing_burst_slack_x100: u16,
    /// Encoder queue-flush hint asserted during ECN-CE, QUIC congestion, or post-handover queue-gradient drain.
    pub should_drop_pending_non_ref: bool,
}

pub struct VibeGccController {
    target_max_bitrate_kbps: u32,
    min_floor_bitrate_kbps: u32,
    relay_cap_kbps: Option<u32>,
    desktop_idle: bool,
    fps: f64,
    current_bitrate_kbps: f64,
    last_inflection_kbps: Option<f64>,
    pre_handover_kbps: Option<f64>,
    handover_recover_steps: u8,
    recovering_direct: bool,
    migration_baseline_fb_seq: Option<u32>,
    awaiting_post_migration_fb: bool,
    migration_path_validated: bool,
    fast_queue_drain_active: bool,
    receiver: crate::receiver_pressure::ReceiverPressure,
    recovery_window: crate::media_recovery::RecoveryWindow,
    delay: QueueDelay,
    brake_until_us: u64,
    baseline_fec_pct: u8,
    current_fec_pct: u8,
    pub ltr_tracker: LtrSlotTracker,
    last_feedback_seq: Option<u32>,
    detector: TrendlineDelayDetector,
    state: BandwidthUsageState,
    last_rate_update_us: Option<u64>,
    smoothed_recv_kbps: f64,
    smoothed_loss_ratio: f64,
    pub(crate) min_quic_rtt_us: Option<u64>,
    quic_stats_baseline_primed: bool,
    last_dgram_loss_fb_us: Option<u64>,
    last_quic_sent_pkts: u64,
    last_quic_lost_pkts: u64,
    last_quic_congestion_events: u64,
    last_quic_sample_us: u64,
}

impl VibeGccController {
    pub fn new(
        target_max_bitrate_kbps: u32,
        min_floor_bitrate_kbps: u32,
        fps_x100: u32,
        baseline_fec_pct: u8,
    ) -> Self {
        let floor = min_floor_bitrate_kbps.max(1_500);
        let ceiling = target_max_bitrate_kbps.max(floor);
        let fps = (fps_x100.max(3_000) as f64) / 100.0;
        let base_fec = baseline_fec_pct.min(30);
        let initial_kbps = if ceiling <= 15_000 {
            ceiling as f64
        } else {
            ((ceiling as f64) * 0.78).max(floor as f64)
        };
        Self {
            target_max_bitrate_kbps: ceiling,
            min_floor_bitrate_kbps: floor,
            relay_cap_kbps: None,
            desktop_idle: false,
            fps,
            current_bitrate_kbps: initial_kbps,
            last_inflection_kbps: None,
            pre_handover_kbps: None,
            handover_recover_steps: 0,
            recovering_direct: false,
            migration_baseline_fb_seq: None,
            awaiting_post_migration_fb: false,
            migration_path_validated: true,
            fast_queue_drain_active: false,
            receiver: Default::default(),
            recovery_window: Default::default(),
            delay: Default::default(),
            brake_until_us: 0,
            baseline_fec_pct: base_fec,
            current_fec_pct: base_fec,
            ltr_tracker: LtrSlotTracker::new(),
            last_feedback_seq: None,
            detector: TrendlineDelayDetector::new(),
            state: BandwidthUsageState::Normal,
            last_rate_update_us: None,
            smoothed_recv_kbps: initial_kbps,
            smoothed_loss_ratio: 0.0,
            min_quic_rtt_us: None,
            quic_stats_baseline_primed: false,
            last_dgram_loss_fb_us: None,
            last_quic_sent_pkts: 0,
            last_quic_lost_pkts: 0,
            last_quic_congestion_events: 0,
            last_quic_sample_us: 0,
        }
    }
    #[inline]
    pub fn effective_ceiling_kbps(&self) -> u32 {
        match self.relay_cap_kbps {
            Some(cap) => self
                .target_max_bitrate_kbps
                .min(cap.max(1)),
            None => self.target_max_bitrate_kbps,
        }
    }
    #[inline]
    fn effective_floor_kbps(&self) -> u32 {
        self.min_floor_bitrate_kbps.min(self.effective_ceiling_kbps())
    }
    #[inline]
    pub fn migration_baseline_feedback_seq(&self) -> Option<u32> {
        self.migration_baseline_fb_seq
    }
    #[inline]
    pub fn is_fresh_post_migration_feedback(&self, feedback_seq: u32) -> bool {
        self.migration_baseline_fb_seq
            .is_none_or(|base| seq_gt_u32(feedback_seq, base))
    }
    #[inline]
    pub fn set_migration_path_validated(&mut self, validated: bool) {
        self.migration_path_validated = validated;
    }
    #[inline]
    pub fn compute_scream_pacing_slack_x100(&self) -> u16 {
        if self.state == BandwidthUsageState::Overusing
            || self.fast_queue_drain_active
            || !self.migration_path_validated
            || self.awaiting_post_migration_fb
            || self.relay_cap_kbps.is_some()
        {
            VspScreamPacingPolicy::TIGHT_OVERUSE_OR_CLAMP_SLACK_X100
        } else {
            VspScreamPacingPolicy::STEADY_DIRECT_PACING_SLACK_X100
        }
    }
    pub fn set_target_max_bitrate_kbps(&mut self, new_ceiling_kbps: u32) {
        self.target_max_bitrate_kbps = new_ceiling_kbps.max(self.min_floor_bitrate_kbps);
        let eff = self.effective_ceiling_kbps() as f64;
        if self.current_bitrate_kbps > eff {
            self.current_bitrate_kbps = eff;
        }
    }
    pub fn set_relay_bitrate_cap(&mut self, relay_cap_kbps: Option<u32>) {
        self.relay_cap_kbps = relay_cap_kbps;
        let eff = self.effective_ceiling_kbps() as f64;
        if self.current_bitrate_kbps > eff {
            self.current_bitrate_kbps = eff;
        }
    }
    pub fn notify_desktop_idle(&mut self, idle: bool) {
        if self.desktop_idle != idle {
            self.desktop_idle = idle;
            if idle {
                self.fast_queue_drain_active = false;
            }
            self.detector.reset_bursts_for_idle();
        }
    }
    #[inline]
    pub fn is_desktop_idle(&self) -> bool {
        self.desktop_idle
    }
    #[inline]
    fn abort_handover_ramp_at_inflection(&mut self) {
        self.handover_recover_steps = 0;
        self.pre_handover_kbps = None;
        self.last_inflection_kbps = Some(self.current_bitrate_kbps);
    }
    pub fn on_path_changed(&mut self, relay_cap_kbps: Option<u32>) {
        self.receiver = Default::default();
        self.recovery_window = Default::default();
        self.delay = Default::default();
        self.brake_until_us = 0;
        // A socket change and its control notice may arrive separately. While
        // validation is pending, the temporary cap is not a bandwidth sample.
        // Keep the ramp target, never the old path's validation or feedback.
        let pending = (!self.migration_path_validated || self.awaiting_post_migration_fb)
            && self.handover_recover_steps > 0 && relay_cap_kbps == self.relay_cap_kbps;
        self.recovering_direct = (self.relay_cap_kbps.is_some() && relay_cap_kbps.is_none())
            || (pending && self.recovering_direct);
        let saved_pre = if pending {
            self.pre_handover_kbps.unwrap_or(self.current_bitrate_kbps)
        } else {
            self.current_bitrate_kbps
        };
        self.smoothed_loss_ratio = 0.0;
        self.last_rate_update_us = None;
        self.detector.reset_for_path_change();
        self.min_quic_rtt_us = None;
        self.quic_stats_baseline_primed = false;
        self.last_quic_sample_us = 0;
        self.last_dgram_loss_fb_us = None;
        self.last_inflection_kbps = None;
        self.fast_queue_drain_active = false;
        self.state = BandwidthUsageState::Normal;
        self.migration_baseline_fb_seq = self.last_feedback_seq;
        self.awaiting_post_migration_fb = true;
        self.set_relay_bitrate_cap(relay_cap_kbps);
        let eff = self.effective_ceiling_kbps() as f64;
        self.pre_handover_kbps = Some(if self.recovering_direct {
            // A metered path's cap says nothing about the capacity of the new path.
            // Approach the normal startup rate only on fresh, clean, validated feedback.
            saved_pre.max(eff * 0.78).min(eff)
        } else { saved_pre.min(eff) });
        self.handover_recover_steps = 8;
    }
    pub fn enter_transient_handover_clamp(&mut self, clamp_cap_kbps: u32) {
        let eff = self.effective_ceiling_kbps() as f64;
        let pre = self
            .pre_handover_kbps
            .unwrap_or(self.current_bitrate_kbps)
            .min(eff);
        self.pre_handover_kbps = Some(pre);
        self.handover_recover_steps = 8;
        self.last_inflection_kbps = None;
        self.migration_baseline_fb_seq = self.last_feedback_seq;
        self.awaiting_post_migration_fb = true;
        let clamped = (clamp_cap_kbps.max(self.min_floor_bitrate_kbps) as f64).min(eff);
        if self.current_bitrate_kbps > clamped {
            self.current_bitrate_kbps = clamped;
        }
    }
    pub fn reconfigure_live(
        &mut self,
        new_fps_x100: u32,
        new_target_max_kbps: u32,
        new_min_floor_kbps: u32,
        reset_ltr_epoch: bool,
    ) {
        self.receiver = Default::default();
        self.delay = Default::default();
        self.fps = (new_fps_x100.max(3_000) as f64) / 100.0;
        self.min_floor_bitrate_kbps = new_min_floor_kbps.max(1_500);
        self.target_max_bitrate_kbps = new_target_max_kbps.max(self.min_floor_bitrate_kbps);
        if self.recovering_direct && self.relay_cap_kbps.is_none() && self.handover_recover_steps > 0 {
            self.pre_handover_kbps = Some(self.effective_ceiling_kbps() as f64 * 0.78);
        }
        self.current_bitrate_kbps = self
            .current_bitrate_kbps
            .clamp(self.effective_floor_kbps() as f64, self.effective_ceiling_kbps() as f64);
        if reset_ltr_epoch {
            self.ltr_tracker.reset_for_new_epoch();
        }
    }
    #[inline]
    fn current_single_frame_vbv_bytes(&self) -> u32 {
        ((((self.current_bitrate_kbps.round() as f64) * 1000.0 / self.fps) * 1.15) / 8.0).round()
            as u32
    }
    #[inline]
    pub fn current_min_rtt_us(&self) -> Option<u64> {
        self.min_quic_rtt_us
    }
    pub fn current_decision(&self, recovery_action: LossRecoveryAction) -> VibeAbrDecision {
        let eff_ceiling = self.effective_ceiling_kbps();
        let now = std::time::Instant::now();
        let bitrate_kbps = self.receiver.apply(now, self.current_bitrate_kbps.round() as u32)
            .clamp(self.effective_floor_kbps(), eff_ceiling);
        let frame_bytes = (((bitrate_kbps as f64) * 1000.0 / self.fps) * 1.15 / 8.0).round() as u32;
        let drop_non_ref = !self.desktop_idle
            && (self.fast_queue_drain_active
                || (self.state == BandwidthUsageState::Overusing
                    && self.detector.smoothed_delay_ms
                        >= VspScreamPacingPolicy::STANDING_QUEUE_SPIKE_MS));
        let mut fec = self.current_fec_pct;
        if !self.desktop_idle {
            if self.state != BandwidthUsageState::Overusing {
                fec = fec.max(self.receiver.fec(now));
            }
            // After a real loss cut, the next predictive frame may follow an
            // expensive repair before the next feedback window. Use only the
            // space already freed by rate control, never add parity for RTT alone.
            let early_protection = (0.01..=0.08).contains(&self.smoothed_loss_ratio)
                && u64::from(bitrate_kbps) * 3 <= u64::from(eff_ceiling) * 2;
            if bitrate_kbps < eff_ceiling / 2 || early_protection {
                let latest = self.last_quic_sample_us.max(self.last_dgram_loss_fb_us.unwrap_or(0));
                fec = fec.max(self.recovery_window.protection(latest));
            }
        }
        VibeAbrDecision {
            state: self.state,
            target_max_bitrate_kbps: eff_ceiling,
            min_floor_bitrate_kbps: self.effective_floor_kbps(),
            recommended_encoder_bitrate_kbps: bitrate_kbps,
            single_frame_vbv_bytes: frame_bytes.max(8_000),
            recommended_fec_pct: fec,
            recovery_action,
            next_ltr_mark_slot: self.ltr_tracker.choose_next_writable_slot(),
            trendline_slope: self.detector.prev_trend,
            adaptive_threshold_gamma: self.detector.gamma,
            observed_recv_rate_kbps: self.smoothed_recv_kbps.round() as u32,
            loss_ratio: self.smoothed_loss_ratio,
            pacing_burst_slack_x100: self.compute_scream_pacing_slack_x100(),
            should_drop_pending_non_ref: drop_non_ref,
        }
    }
    pub fn observe_quic_stream_stats(
        &mut self,
        rtt_us: u64,
        total_sent_pkts: u64,
        total_lost_pkts: u64,
        now_us: u64,
    ) -> VibeAbrDecision {
        let cur_ce = self.last_quic_congestion_events;
        self.observe_quic_path_stats(rtt_us, total_sent_pkts, total_lost_pkts, cur_ce, now_us)
    }

    /// Ingests `quinn` `PathStats` (`rtt`, `sent_packets`, `lost_packets`, and `congestion_events`
    /// including L4S ECN-CE marks), applying `SCReAMv2` fast standing-queue drain brakes:
    /// `0.85x` on isolated congestion / ECN-CE, `0.70x` when loss/ECN-CE coincides with `Overusing`/RTT inflation.
    pub fn observe_quic_path_stats(
        &mut self,
        rtt_us: u64,
        total_sent_pkts: u64,
        total_lost_pkts: u64,
        total_congestion_events: u64,
        now_us: u64,
    ) -> VibeAbrDecision {
        self.observe_video_path(rtt_us, total_sent_pkts, total_lost_pkts, total_congestion_events, now_us, 0)
    }

    pub(crate) fn observe_video_path(
        &mut self, rtt_us: u64, total_sent_pkts: u64, total_lost_pkts: u64,
        total_congestion_events: u64, now_us: u64, video_kbps: u64,
    ) -> VibeAbrDecision {
        let floor = self.effective_floor_kbps() as f64;
        let ceiling = self.effective_ceiling_kbps() as f64;
        let clean_rtt = rtt_us.max(1_000);
        let min_rtt = match self.min_quic_rtt_us {
            Some(prev) if clean_rtt < prev => clean_rtt,
            Some(prev) => {
                // Age the baseline at the same rate for both sparse datagrams
                // and multiple observations of a single reliable picture.
                let dt = now_us.saturating_sub(self.last_quic_sample_us).min(1_000_000);
                prev.saturating_add(prev.max(5_120).saturating_mul(dt) / 25_600_000).min(clean_rtt)
            }
            None => clean_rtt,
        };
        self.min_quic_rtt_us = Some(min_rtt);

        let (delta_sent, delta_lost, delta_ce) = if !self.quic_stats_baseline_primed
            || total_sent_pkts < self.last_quic_sent_pkts
            || total_lost_pkts < self.last_quic_lost_pkts
            || total_congestion_events < self.last_quic_congestion_events
        {
            self.quic_stats_baseline_primed = true;
            (0, 0, 0)
        } else {
            (
                total_sent_pkts - self.last_quic_sent_pkts,
                total_lost_pkts - self.last_quic_lost_pkts,
                total_congestion_events - self.last_quic_congestion_events,
            )
        };
        self.last_quic_sent_pkts = total_sent_pkts;
        self.last_quic_lost_pkts = total_lost_pkts;
        self.last_quic_congestion_events = total_congestion_events;

        let recent_dgram_loss_fb = self
            .last_dgram_loss_fb_us
            .is_some_and(|fb_us| now_us.saturating_sub(fb_us) <= 35_000);
        if delta_sent >= 4 && !recent_dgram_loss_fb {
            let inst_loss = ((delta_lost as f64) / (delta_sent as f64)).clamp(0.0, 1.0);
            self.smoothed_loss_ratio = if inst_loss == 0.0 && self.smoothed_loss_ratio < 0.003 {
                0.0
            } else {
                0.65 * self.smoothed_loss_ratio + 0.35 * inst_loss
            };
        }

        let rtt_inflated = QueueDelay::inflated(clean_rtt, min_rtt, self.current_bitrate_kbps, video_kbps);
        self.last_quic_sample_us = self.last_quic_sample_us.max(now_us);
        if !self.desktop_idle && (delta_lost > 0 || delta_ce > 0) {
            self.delay = Default::default();
            if rtt_inflated && delta_lost >= 4 {
                self.recovery_window.note_overflow(now_us, self.current_bitrate_kbps);
            }
            self.recovery_window.observe(now_us, self.smoothed_loss_ratio, rtt_inflated);
        }
        let elapsed = self.last_rate_update_us.map_or(u64::MAX, |t| now_us.saturating_sub(t));
        if !self.desktop_idle {
            let has_loss_and_overuse = (delta_lost > 0 || self.smoothed_loss_ratio > 0.02)
                && (rtt_inflated || self.state == BandwidthUsageState::Overusing || delta_ce > 0);
            if delta_ce > 0 || (delta_lost > 0 && (has_loss_and_overuse || self.smoothed_loss_ratio > 0.08)) {
                self.delay = Default::default();
                if self.brake_pending(now_us) {
                    return self.current_decision(LossRecoveryAction::None);
                }
                self.state = BandwidthUsageState::Overusing;
                self.fast_queue_drain_active = delta_ce > 0 || has_loss_and_overuse;
                self.abort_handover_ramp_at_inflection();
                let factor = if has_loss_and_overuse {
                    let brake = VspScreamPacingPolicy::COMBINED_LOSS_OVERUSE_DRAIN_BRAKE;
                    // When the bottleneck collapses, several ordinary RTT
                    // steps can leave even a repair picture stuck in the queue.
                    // Require fresh packet loss, a high filtered ratio and RTT
                    // inflation together. Never amplify a lone delay sample.
                    if delta_lost >= 4 && self.smoothed_loss_ratio >= 0.20 && rtt_inflated {
                        brake * (1.0 - self.smoothed_loss_ratio).max(0.5)
                    } else {
                        brake
                    }
                } else if delta_ce > 0 {
                    VspScreamPacingPolicy::ISOLATED_CONGESTION_OR_ECN_BRAKE
                } else {
                    0.88
                };
                self.current_bitrate_kbps = (self.current_bitrate_kbps * factor).clamp(floor, ceiling);
                self.note_brake(now_us, clean_rtt);
            } else if delta_sent > 0 && (rtt_inflated || self.delay.active()) {
                if !self.brake_pending(now_us) {
                    self.handle_queue_delay(now_us, clean_rtt, min_rtt, video_kbps);
                }
            } else if self.smoothed_loss_ratio > 0.015 {
                self.handover_recover_steps = 0;
                self.pre_handover_kbps = None;
                self.current_fec_pct = ((1.65 * self.smoothed_loss_ratio * 100.0).ceil() as u8)
                    .saturating_add(4)
                    .clamp(4, 30);
            } else {
                if delta_sent >= 4 && delta_lost == 0 && elapsed >= 40_000 && !self.brake_pending(now_us)
                    && !self.awaiting_post_migration_fb
                    && !self.delay.active() {
                    self.fast_queue_drain_active = false;
                    self.state = BandwidthUsageState::Normal;
                    if self.migration_path_validated && !recent_dgram_loss_fb && self.smoothed_loss_ratio < 0.002
                        && self.current_bitrate_kbps < ceiling && !self.receiver_limited()
                        && self.recovery_window.can_probe(now_us, elapsed) {
                        let rate = self.current_bitrate_kbps;
                        self.current_bitrate_kbps = self.recovery_window
                            .probe_target(now_us, elapsed, rate, rate * 1.045 + 250.0).min(ceiling);
                        if self.current_bitrate_kbps > rate {
                            self.last_rate_update_us = Some(now_us);
                        }
                    }
                }
                return self.current_decision(LossRecoveryAction::None);
            }
        }
        self.current_decision(LossRecoveryAction::None)
    }
    fn brake_pending(&self, now: u64) -> bool {
        now < self.brake_until_us
    }

    fn note_brake(&mut self, now: u64, rtt: u64) {
        // Shared by QUIC and transport feedback. The second observation
        // of the same round trip neither spends nor prolongs a rate cut.
        self.brake_until_us = now.saturating_add(rtt.clamp(40_000, 100_000));
        self.last_rate_update_us = Some(now);
    }

    fn receiver_limited(&self) -> bool {
        let rate = self.current_bitrate_kbps as u32;
        self.receiver.apply(std::time::Instant::now(), rate) < rate
    }

    pub fn on_transport_feedback(
        &mut self, fb: &TransportFeedbackPacket, quic_rtt_delta_us: Option<u64>,
    ) -> VibeAbrDecision {
        let now = fb.samples.last().map(|s| s.recv_ts_us).or(self.last_rate_update_us).unwrap_or(0);
        self.apply_feedback_at(fb, quic_rtt_delta_us, now)
    }

    pub(crate) fn apply_feedback_at(&mut self, fb: &TransportFeedbackPacket, quic_rtt_delta_us: Option<u64>, host_us: u64) -> VibeAbrDecision {
        if let Some(prev_seq) = self.last_feedback_seq
            && !seq_gt_u32(fb.feedback_seq, prev_seq)
        {
            return self.current_decision(LossRecoveryAction::None);
        }
        self.last_feedback_seq = Some(fb.feedback_seq);
        if self.awaiting_post_migration_fb && self.is_fresh_post_migration_feedback(fb.feedback_seq)
        {
            self.awaiting_post_migration_fb = false;
        }

        if fb.is_authoritative_ltr_state() {
            self.ltr_tracker
                .apply_authoritative_client_ltr_state_with_mask(
                    fb.has_explicit_acked_ltr_flag(),
                    fb.acked_ltr_slot(),
                    fb.last_acked_ltr_frame_id,
                    fb.valid_ltr_slots_low2(),
                );
        } else if fb.has_acked_ltr() {
            self.ltr_tracker
                .record_client_ltr_ack(fb.acked_ltr_slot(), fb.last_acked_ltr_frame_id);
        }

        if !self.desktop_idle {
            self.receiver.observe(fb, std::time::Instant::now(), self.fps, self.current_bitrate_kbps as u32);
        }
        let total_pkts = (fb.received_packets_window as u32) + (fb.lost_packets_window as u32);
        if fb.samples.is_empty() && (self.desktop_idle || total_pkts == 0)
        {
            let recovery = if fb.requests_ltr_repair() {
                self.ltr_tracker.plan_loss_recovery(
                    self.current_single_frame_vbv_bytes().max(8_000),
                    self.state == BandwidthUsageState::Overusing,
                )
            } else {
                LossRecoveryAction::None
            };
            return self.current_decision(recovery);
        }

        if total_pkts > 0 {
            if host_us > 0 {
                self.last_dgram_loss_fb_us = Some(host_us);
            }
        }
        let inst_loss = if total_pkts > 0 {
            (fb.lost_packets_window as f64) / (total_pkts as f64)
        } else {
            0.0
        };
        if !self.desktop_idle && total_pkts >= 32 && fb.lost_packets_window > 0 {
            self.recovery_window.observe(host_us, inst_loss, false);
        }
        self.smoothed_loss_ratio = if inst_loss == 0.0 && self.smoothed_loss_ratio < 0.003 {
            0.0
        } else {
            0.65 * self.smoothed_loss_ratio + 0.35 * inst_loss
        };

        let mut delivery_bound = None;
        if !self.desktop_idle && fb.samples.len() >= 2 {
            let mut min_recv = u64::MAX;
            let mut max_recv = 0u64;
            let mut min_send = u64::MAX;
            let mut max_send = 0u64;
            let mut sum_bytes = 0u64;
            for s in &fb.samples {
                min_recv = min_recv.min(s.recv_ts_us);
                max_recv = max_recv.max(s.recv_ts_us);
                min_send = min_send.min(s.send_ts_us);
                max_send = max_send.max(s.send_ts_us);
                sum_bytes += s.wire_bytes as u64;
            }
            let span_us = max_recv.saturating_sub(min_recv);
            if span_us >= 2_000 {
                let inst_recv_kbps = ((sum_bytes * 8 * 1_000) as f64) / (span_us as f64);
                let source_limited_recovery = self.handover_recover_steps > 0
                    && inst_loss == 0.0
                    && self.state != BandwidthUsageState::Overusing
                    && inst_recv_kbps < self.smoothed_recv_kbps;
                if !source_limited_recovery {
                    self.smoothed_recv_kbps =
                        0.50 * self.smoothed_recv_kbps + 0.50 * inst_recv_kbps;
                }
                // A stretched train is useful capacity evidence only if the
                // sender actually offered substantial traffic over this span.
                // Sparse audio and one coalesced batch cannot bound video.
                let send_span = max_send.saturating_sub(min_send);
                if fb.samples.len() >= 4 && sum_bytes >= 4096 && send_span >= 2_000
                    && span_us.saturating_sub(send_span) >= 2_000
                    && (sum_bytes * 8_000) as f64 >= self.current_bitrate_kbps * 0.5 * send_span as f64
                {
                    delivery_bound = Some(self.smoothed_recv_kbps.max(inst_recv_kbps));
                }
            }
        }

        let fallback_recv_us = self.last_rate_update_us.unwrap_or(0);
        // Receiver timestamps are only compared to other receiver timestamps.
        // Rate changes and QUIC path samples share the host monotonic clock.
        // Feedback with no new delay gradient cannot repeat a QUIC rate cut.
        let mut arrival_state = BandwidthUsageState::Normal;
        self.detector.ingest_samples(
            &fb.samples,
            &mut arrival_state,
            quic_rtt_delta_us,
            fallback_recv_us,
        );
        if fb.lost_packets_window > 0 || (arrival_state == BandwidthUsageState::Overusing
            && delivery_bound.is_some() && self.detector.smoothed_delay_ms >= VspScreamPacingPolicy::STANDING_QUEUE_SPIKE_MS) {
            self.delay = Default::default();
        }
        // Retain an explicit transport brake for one feedback interval.
        // A simultaneous receiver report can still update loss and LTR state.
        if !self.delay.active() && !self.brake_pending(host_us) {
            self.state = arrival_state;
        }
        let rtt = self.min_quic_rtt_us.unwrap_or(0).saturating_add(quic_rtt_delta_us.unwrap_or(0));
        self.apply_rate_fec_and_ltr_control(fb, host_us, delivery_bound, rtt)
    }
    fn apply_rate_fec_and_ltr_control(
        &mut self,
        fb: &TransportFeedbackPacket,
        now_us: u64,
        delivery_bound: Option<f64>,
        rtt: u64,
    ) -> VibeAbrDecision {
        let floor = self.effective_floor_kbps() as f64;
        let ceiling = self.effective_ceiling_kbps() as f64;
        let receiver_limited = self.receiver_limited();
        let can_ramp_post_migration =
            self.migration_path_validated && !self.awaiting_post_migration_fb;

        if !self.desktop_idle && !self.delay.active() && !self.brake_pending(now_us) {
            match self.state {
                BandwidthUsageState::Overusing => {
                    self.abort_handover_ramp_at_inflection();
                    let has_loss = self.smoothed_loss_ratio > 0.02 || fb.lost_packets_window > 0;
                    let queue_spike = self.detector.smoothed_delay_ms
                        >= VspScreamPacingPolicy::STANDING_QUEUE_SPIKE_MS;
                    let factor = if has_loss {
                        self.fast_queue_drain_active = true;
                        VspScreamPacingPolicy::COMBINED_LOSS_OVERUSE_DRAIN_BRAKE
                    } else {
                        self.fast_queue_drain_active = queue_spike;
                        VspScreamPacingPolicy::ISOLATED_CONGESTION_OR_ECN_BRAKE
                    };
                    let rate = self.current_bitrate_kbps;
                    let bound = if has_loss || queue_spike { delivery_bound.unwrap_or(rate) } else { rate };
                    self.current_bitrate_kbps = (factor * rate.min(bound)).clamp(floor, ceiling);
                    self.current_fec_pct = 0;
                    self.note_brake(now_us, rtt);
                }
                BandwidthUsageState::Underusing => {
                    self.fast_queue_drain_active = false;
                    if self.smoothed_loss_ratio > 0.10 {
                        self.current_bitrate_kbps =
                            (self.current_bitrate_kbps * (1.0 - 0.5 * self.smoothed_loss_ratio))
                                .clamp(floor, ceiling);
                        self.note_brake(now_us, rtt);
                        self.current_fec_pct = 2;
                    }
                }
                BandwidthUsageState::Normal => {
                    self.fast_queue_drain_active = false;
                    if self.smoothed_loss_ratio > 0.002 {
                        if self.smoothed_loss_ratio > 0.015 {
                            self.handover_recover_steps = 0;
                            self.pre_handover_kbps = None;
                        }
                        self.current_fec_pct = ((1.65 * self.smoothed_loss_ratio * 100.0).ceil()
                            as u8)
                            .saturating_add(4)
                            .clamp(4, 30);
                        if self.smoothed_loss_ratio > 0.12 {
                            self.current_bitrate_kbps =
                                (self.current_bitrate_kbps * 0.93).clamp(floor, ceiling);
                            self.note_brake(now_us, rtt);
                        }
                    } else if can_ramp_post_migration && !receiver_limited
                        && (!self.recovering_direct || self.handover_recover_steps == 0 || fb.lost_packets_window == 0) {
                        self.current_fec_pct = self.baseline_fec_pct;
                        let elapsed_us = self
                            .last_rate_update_us
                            .map(|prev| now_us.saturating_sub(prev))
                            .unwrap_or(50_000);
                        if self.recovery_window.can_probe(now_us, elapsed_us) && self.current_bitrate_kbps < ceiling {
                            let next = if self.handover_recover_steps > 0
                                && let Some(target_pre) = self.pre_handover_kbps
                                && self.current_bitrate_kbps + 500.0 < target_pre.min(ceiling)
                            {
                                self.handover_recover_steps -= 1;
                                let goal = target_pre.min(ceiling);
                                let gap_step = (goal - self.current_bitrate_kbps) * 0.48;
                                let step = if self.recovering_direct {
                                    gap_step.max(1_000.0).min(self.current_bitrate_kbps * 0.25)
                                } else { gap_step.max(1_500.0) };
                                let candidate = self.current_bitrate_kbps + step;
                                if candidate + 1_000.0 >= goal {
                                    self.handover_recover_steps = 0;
                                    goal
                                } else {
                                    candidate
                                }
                            } else {
                                self.handover_recover_steps = 0;
                                let near_inflection = self.last_inflection_kbps.is_some_and(|inf| {
                                    (self.current_bitrate_kbps - inf).abs() < 0.12 * inf
                                });
                                if near_inflection {
                                    self.current_bitrate_kbps + 450.0
                                } else {
                                    (self.current_bitrate_kbps * 1.055) + 250.0
                                }
                            };
                            let rate = self.current_bitrate_kbps;
                            self.current_bitrate_kbps = self.recovery_window
                                .probe_target(now_us, elapsed_us, rate, next)
                                .clamp(floor, ceiling);
                            if self.current_bitrate_kbps > rate {
                                self.last_rate_update_us = Some(now_us);
                            }
                        }
                    }
                }
            }
        }

        let recovery_action = if fb.requests_ltr_repair() {
            self.ltr_tracker.plan_loss_recovery(
                self.current_single_frame_vbv_bytes().max(8_000),
                self.state == BandwidthUsageState::Overusing,
            )
        } else {
            LossRecoveryAction::None
        };
        self.current_decision(recovery_action)
    }
}

#[test]
fn duplicate_migration_notice_preserves_the_pre_clamp_target_only() {
    let mut gcc = VibeGccController::new(100_000, 1_500, 14_400, 0);
    let before = gcc.current_decision(LossRecoveryAction::None).recommended_encoder_bitrate_kbps;
    let packet = |seq| TransportFeedbackPacket {
        feedback_seq: seq, received_packets_window: 200, ..Default::default()
    };
    for seq in 1..=2 {
        gcc.on_path_changed(None);
        gcc.enter_transient_handover_clamp(18_000);
        gcc.set_migration_path_validated(false);
        let d = gcc.apply_feedback_at(&packet(seq), None, seq as u64 * 50_000);
        assert_eq!(d.recommended_encoder_bitrate_kbps, 18_000);
    }
    gcc.set_migration_path_validated(true);
    assert_eq!(gcc.apply_feedback_at(&packet(2), None, 125_000).recommended_encoder_bitrate_kbps, 18_000);
    let next = gcc.apply_feedback_at(&packet(3), None, 150_000).recommended_encoder_bitrate_kbps;
    assert!(next > 35_000 && next <= before);
    gcc.on_path_changed(Some(8_000));
    assert_eq!(gcc.current_decision(LossRecoveryAction::None).recommended_encoder_bitrate_kbps, 8_000);
}

#[test]
fn leaving_a_relay_respects_caps_and_only_recovers_on_validated_feedback() {
    let mut gcc = VibeGccController::new(180_000, 15_000, 12_000, 0);
    gcc.set_relay_bitrate_cap(Some(12_000));
    let limited = gcc.current_decision(LossRecoveryAction::None);
    assert_eq!(limited.recommended_encoder_bitrate_kbps, 12_000);
    assert!(limited.min_floor_bitrate_kbps <= 12_000);
    gcc.on_path_changed(None);
    gcc.set_migration_path_validated(false);
    gcc.reconfigure_live(12_000, 100_000, 3_000, false);
    let packet = |seq| TransportFeedbackPacket {
        feedback_seq: seq, received_packets_window: 200, ..Default::default()
    };
    let before = gcc.apply_feedback_at(&packet(1), None, 50_000);
    assert_eq!(before.recommended_encoder_bitrate_kbps, 12_000);
    gcc.set_migration_path_validated(true);
    let mut measurements = Vec::new();
    for i in 2..=9 {
        let d = gcc.apply_feedback_at(&packet(i), None, i as u64 * 50_000);
        measurements.push(d.recommended_encoder_bitrate_kbps);
        assert!(d.recommended_encoder_bitrate_kbps <= 100_000);
    }
    assert!(measurements[0] <= 15_000 && measurements[7] >= 60_000, "{measurements:?}");
    println!("validated P2P rate budget (kbps), 50ms feedback: {measurements:?}");
    gcc.on_path_changed(Some(8_000));
    assert!(gcc.current_decision(LossRecoveryAction::None).recommended_encoder_bitrate_kbps <= 8_000);
}

#[test]
fn repair_feedback_updates_loss_pressure_and_fec_before_recovery_plan() {
    use crate::protocol::PacketArrivalSample;
    use std::time::Instant;

    let mut gcc = VibeGccController::new(50_000, 3_000, 6_000, 0);
    assert_eq!(gcc.ltr_tracker.record_server_ltr_emitted(10), 0);
    assert_eq!(gcc.smoothed_loss_ratio, 0.0);
    assert_eq!(gcc.current_fec_pct, 0);
    assert_eq!(gcc.receiver.fec(Instant::now()), 0);

    // Build a repair feedback packet carrying drained TwSeqArrivalTracker telemetry
    // (59 received, 1 lost -> total 60 >= 32 and <= 2% loss so sparse_loss triggers).
    let samples: Vec<PacketArrivalSample> = (1..=12u32)
        .map(|i| PacketArrivalSample {
            tw_seq: 48 + i,
            send_ts_us: 10_000 + u64::from(i) * 1_000,
            recv_ts_us: 20_000 + u64::from(i) * 1_000,
            wire_bytes: 1_144,
        })
        .collect();
    let repair_fb = TransportFeedbackPacket {
        feedback_seq: 1,
        received_packets_window: 59,
        lost_packets_window: 1,
        decoder_pending_frames: 0,
        track_id: 0,
        ltr_control_byte: TransportFeedbackPacket::pack_ltr_control_v12_auth_with_mask(
            true, true, true, 0, 0b01,
        ),
        avg_decode_time_us: 1_200,
        last_acked_ltr_frame_id: 10,
        last_decoded_frame_id: 10,
        samples,
        extra_track_blocks: Vec::new(),
    };

    let dec = gcc.apply_feedback_at(&repair_fb, Some(1_000), 100_000);
    assert!(gcc.smoothed_loss_ratio > 0.0, "smoothed_loss_ratio must update on repair feedback");
    assert!(dec.loss_ratio > 0.0, "decision loss_ratio must reflect updated smoothed_loss_ratio");
    assert_eq!(
        gcc.receiver.fec(Instant::now()),
        1,
        "ReceiverPressure must record sparse_loss from repair feedback packet counts"
    );
    assert!(
        gcc.current_fec_pct >= 4 && dec.recommended_fec_pct >= 4,
        "FEC must increase before planning recovery, got pct={} decision={}",
        gcc.current_fec_pct,
        dec.recommended_fec_pct
    );
    assert!(
        matches!(
            dec.recovery_action,
            LossRecoveryAction::EncodeLtrRepairPFrame {
                ltr_slot: 0,
                ltr_frame_id: 10,
                ..
            }
        ),
        "plan_loss_recovery must still return LTR repair action, got {:?}",
        dec.recovery_action
    );

    // A subsequent repair retry with fresh loss continues updating smoothed_loss_ratio and FEC.
    let retry_fb = TransportFeedbackPacket {
        feedback_seq: 2,
        received_packets_window: 24,
        lost_packets_window: 6,
        samples: vec![
            PacketArrivalSample {
                tw_seq: 70,
                send_ts_us: 60_000,
                recv_ts_us: 70_000,
                wire_bytes: 1_144,
            },
            PacketArrivalSample {
                tw_seq: 71,
                send_ts_us: 62_000,
                recv_ts_us: 72_000,
                wire_bytes: 1_144,
            },
        ],
        ..repair_fb
    };
    let dec_retry = gcc.apply_feedback_at(&retry_fb, Some(1_000), 150_000);
    assert!(dec_retry.loss_ratio > dec.loss_ratio);
    assert!(dec_retry.recommended_fec_pct > dec.recommended_fec_pct);
    assert!(matches!(
        dec_retry.recovery_action,
        LossRecoveryAction::EncodeLtrRepairPFrame {
            ltr_slot: 0,
            ltr_frame_id: 10,
            ..
        }
    ));
}

