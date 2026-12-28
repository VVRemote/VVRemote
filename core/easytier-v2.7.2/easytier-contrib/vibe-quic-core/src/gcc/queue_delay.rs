//! A single smoothed QUIC RTT can be read by several writers and by the
//! receiver feedback loop. Count elapsed congestion time, not those reads.
use super::{BandwidthUsageState, VibeGccController};

#[derive(Default)]
pub(super) struct QueueDelay {
    since: Option<u64>,
    last_high: u64,
    last_cut: Option<u64>,
    clean_since: Option<u64>,
    prior_rate: Option<f64>,
}

pub(super) enum DelayAction {
    Clear,
    Hold,
    Reduce { factor: f64, persistent: bool },
    Restore(f64),
}

impl QueueDelay {
    pub fn active(&self) -> bool {
        self.since.is_some()
    }

    // The sender stamps each shard on the same monotonic clock as last_cut.
    // Only a later transmission can test whether that cut drained the queue.
    pub fn predates_cut(&self, last_send_us: u64) -> bool {
        self.last_cut.is_some_and(|cut| last_send_us <= cut)
    }

    pub fn inflated(rtt: u64, base: u64, rate: f64, video_kbps: u64) -> bool {
        // At high utilization a queue can overflow within one long RTT.
        // Do not wait for a 45% RTT increase on a loaded WAN link.
        let threshold = if video_kbps as f64 >= rate * 0.65 {
            (base / 4).clamp(10_000, 25_000)
        } else {
            base.saturating_mul(45) / 100 + 10_000
        };
        rtt.saturating_sub(base) > threshold
    }

    pub fn sample(
        &mut self,
        now: u64,
        rtt: u64,
        base: u64,
        rate: f64,
        video_kbps: u64,
    ) -> DelayAction {
        let excess = rtt.saturating_sub(base);
        if !Self::inflated(rtt, base, rate, video_kbps) {
            if !self.active() {
                return DelayAction::Clear;
            }
            // Two clean observations, including one near the baseline. Never
            // bypass normal probing after sustained congestion.
            let clean = *self.clean_since.get_or_insert(now);
            let near_base = excess <= base / 4 + 6_000;
            let hold = if near_base {
                base.clamp(80_000, 200_000)
            } else {
                500_000
            };
            if now.saturating_sub(clean) < hold {
                return DelayAction::Hold;
            }
            let prior = self.prior_rate.filter(|_| near_base);
            *self = Self::default();
            return prior.map_or(DelayAction::Clear, DelayAction::Restore);
        }
        self.clean_since = None;
        if now.saturating_sub(self.last_high) > 500_000 {
            // Time with no samples is not evidence of a standing queue.
            self.since = Some(now);
        }
        self.last_high = now;
        let age = now.saturating_sub(*self.since.get_or_insert(now));
        let severe = excess >= 50_000;
        if age < if severe { 40_000 } else { 100_000 } {
            return DelayAction::Hold;
        }
        // A mostly still desktop offers much less than the configured cap.
        // Allow one shallow cut on moderate delay. Escalate for a deep queue,
        // sustained delay or real demand. Loss and CE bypass this filter.
        let light = video_kbps > 0 && (video_kbps as f64) < rate * 0.35;
        let persistent = self.last_cut.is_some() || severe;
        if let Some(last) = self.last_cut {
            let spacing = if severe { 100_000 } else { 200_000 };
            if (!severe && light && age < 3_000_000) || now.saturating_sub(last) < spacing.max(base)
            {
                return DelayAction::Hold;
            }
        }
        self.prior_rate = (!persistent).then_some(rate);
        self.last_cut = Some(now);
        let factor = if severe {
            0.82
        } else if persistent {
            0.85
        } else {
            0.92
        };
        DelayAction::Reduce { factor, persistent }
    }
}

impl VibeGccController {
    pub(super) fn handle_queue_delay(&mut self, now: u64, rtt: u64, base: u64, video: u64) {
        let rate = self.current_bitrate_kbps;
        match self.delay.sample(now, rtt, base, rate, video) {
            DelayAction::Hold => {}
            DelayAction::Reduce { factor, persistent } => {
                self.state = BandwidthUsageState::Overusing;
                self.fast_queue_drain_active = true;
                if persistent {
                    self.recovery_window
                        .observe(now, self.smoothed_loss_ratio, true);
                    self.abort_handover_ramp_at_inflection();
                }
                self.current_bitrate_kbps = (rate * factor).max(self.effective_floor_kbps() as f64);
                self.last_rate_update_us = Some(now);
            }
            action => {
                self.state = BandwidthUsageState::Normal;
                self.fast_queue_drain_active = false;
                if let DelayAction::Restore(goal) = action
                    && self.migration_path_validated
                    && !self.awaiting_post_migration_fb
                    && !self.receiver_limited()
                    && self.smoothed_loss_ratio < 0.002
                    && self.recovery_window.can_probe(
                        now,
                        now.saturating_sub(self.last_rate_update_us.unwrap_or(0)),
                    )
                {
                    self.current_bitrate_kbps = goal.min(self.effective_ceiling_kbps() as f64);
                    self.last_rate_update_us = Some(now);
                }
            }
        }
    }
}
