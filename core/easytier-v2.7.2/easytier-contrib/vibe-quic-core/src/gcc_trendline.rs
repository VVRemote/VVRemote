//! Decoupled Skew-Compensated Delay-Gradient Trendline & Adaptive `gamma` Overuse Detector
//! for `VibeGccController` (`< 245` lines, extracted from `gcc.rs`).

use std::collections::VecDeque;

use crate::gcc::BandwidthUsageState;
use crate::protocol::PacketArrivalSample;

pub(crate) const BURST_QUANTUM_US: u64 = 2_000;
pub(crate) const TRENDLINE_WINDOW_SIZE: usize = 8;
const TRENDLINE_GAIN: f64 = 4.0;
const ACCUM_LEAK_BETA: f64 = 1.0;
const ACCUM_EMA_ALPHA: f64 = 0.88;

const SKEW_FORGET_LAMBDA: f64 = 0.9995;
const MAX_CLOCK_SKEW_PPM: f64 = 2.5e-4;

pub(crate) const GAMMA_INIT: f64 = 5.5;
const GAMMA_MIN: f64 = 2.8;
const GAMMA_MAX: f64 = 15.0;
const K_GAMMA_DOWN: f64 = 0.039;
const K_GAMMA_UP: f64 = 0.006;
const OVERUSE_HOLD_US: u64 = 5_000;

#[derive(Debug, Clone, Copy)]
pub(crate) struct BurstSample {
    pub first_send_us: u64,
    pub last_send_us: u64,
    pub last_recv_us: u64,
    pub total_bytes: u32,
}

#[derive(Debug, Clone)]
pub(crate) struct TrendlineDelayDetector {
    pub pending_burst: Option<BurstSample>,
    pub prev_completed_burst: Option<BurstSample>,
    pub clock_skew_est: f64,
    pub accum_delay_us: f64,
    pub smoothed_delay_ms: f64,
    pub trend_window: VecDeque<(f64, f64)>,
    pub gamma: f64,
    pub prev_trend: f64,
    pub overuse_accum_us: u64,
    pub first_arrival_us: Option<u64>,
}

impl TrendlineDelayDetector {
    pub fn new() -> Self {
        Self {
            pending_burst: None,
            prev_completed_burst: None,
            clock_skew_est: 0.0,
            accum_delay_us: 0.0,
            smoothed_delay_ms: 0.0,
            trend_window: VecDeque::with_capacity(TRENDLINE_WINDOW_SIZE + 1),
            gamma: GAMMA_INIT,
            prev_trend: 0.0,
            overuse_accum_us: 0,
            first_arrival_us: None,
        }
    }

    pub fn reset_bursts_for_idle(&mut self) {
        self.pending_burst = None;
        self.prev_completed_burst = None;
        self.overuse_accum_us = 0;
    }

    pub fn reset_for_path_change(&mut self) {
        self.pending_burst = None;
        self.prev_completed_burst = None;
        self.accum_delay_us = 0.0;
        self.smoothed_delay_ms = 0.0;
        self.trend_window.clear();
        self.overuse_accum_us = 0;
        self.prev_trend = 0.0;
        self.first_arrival_us = None;
    }

    pub fn ingest_samples(
        &mut self,
        samples: &[PacketArrivalSample],
        state: &mut BandwidthUsageState,
        quic_rtt_delta_us: Option<u64>,
        fallback_recv_us: u64,
    ) -> u64 {
        let mut latest_recv_us = fallback_recv_us;
        for s in samples {
            latest_recv_us = latest_recv_us.max(s.recv_ts_us);
            match self.pending_burst {
                None => {
                    self.pending_burst = Some(BurstSample {
                        first_send_us: s.send_ts_us,
                        last_send_us: s.send_ts_us,
                        last_recv_us: s.recv_ts_us,
                        total_bytes: s.wire_bytes as u32,
                    });
                }
                Some(mut b) => {
                    if s.send_ts_us >= b.first_send_us
                        && s.send_ts_us.saturating_sub(b.first_send_us) <= BURST_QUANTUM_US
                    {
                        b.last_send_us = b.last_send_us.max(s.send_ts_us);
                        b.last_recv_us = b.last_recv_us.max(s.recv_ts_us);
                        b.total_bytes = b.total_bytes.saturating_add(s.wire_bytes as u32);
                        self.pending_burst = Some(b);
                    } else if s.send_ts_us > b.first_send_us {
                        self.process_completed_burst(b, state, quic_rtt_delta_us);
                        self.pending_burst = Some(BurstSample {
                            first_send_us: s.send_ts_us,
                            last_send_us: s.send_ts_us,
                            last_recv_us: s.recv_ts_us,
                            total_bytes: s.wire_bytes as u32,
                        });
                    }
                }
            }
        }
        latest_recv_us
    }

    fn process_completed_burst(
        &mut self,
        burst: BurstSample,
        state: &mut BandwidthUsageState,
        quic_rtt_delta_us: Option<u64>,
    ) {
        let Some(prev) = self.prev_completed_burst else {
            self.prev_completed_burst = Some(burst);
            self.first_arrival_us = Some(burst.last_recv_us);
            return;
        };
        if burst.last_send_us <= prev.last_send_us || burst.last_recv_us < prev.last_recv_us {
            return;
        }

        let delta_send_us = (burst.last_send_us - prev.last_send_us) as f64;
        let delta_recv_us = (burst.last_recv_us - prev.last_recv_us) as f64;
        let raw_gradient_us = delta_recv_us - delta_send_us;

        if *state == BandwidthUsageState::Normal && raw_gradient_us.abs() < 500.0 {
            let inst_skew = raw_gradient_us / delta_send_us.max(1_000.0);
            self.clock_skew_est = (SKEW_FORGET_LAMBDA * self.clock_skew_est
                + (1.0 - SKEW_FORGET_LAMBDA) * inst_skew)
                .clamp(-MAX_CLOCK_SKEW_PPM, MAX_CLOCK_SKEW_PPM);
        }

        let skew_compensated_us = raw_gradient_us - self.clock_skew_est * delta_send_us;

        if let Some(rtt_infl_us) = quic_rtt_delta_us
            && rtt_infl_us < 2_000
            && self.accum_delay_us > 4_000.0
        {
            self.accum_delay_us *= 0.5;
        }

        self.accum_delay_us = ACCUM_LEAK_BETA * self.accum_delay_us + skew_compensated_us;
        let delay_ms = self.accum_delay_us * 1e-3;
        self.smoothed_delay_ms =
            ACCUM_EMA_ALPHA * self.smoothed_delay_ms + (1.0 - ACCUM_EMA_ALPHA) * delay_ms;

        let origin_us = *self.first_arrival_us.get_or_insert(burst.last_recv_us);
        let rel_arrival_ms = (burst.last_recv_us.saturating_sub(origin_us) as f64) * 1e-3;

        if self.trend_window.len() >= TRENDLINE_WINDOW_SIZE {
            self.trend_window.pop_front();
        }
        self.trend_window
            .push_back((rel_arrival_ms, self.smoothed_delay_ms));

        if self.trend_window.len() >= 4 {
            let slope = self.compute_wls_slope();
            let trend = TRENDLINE_GAIN * (self.trend_window.len() as f64) * slope;
            self.update_detector_state(
                state,
                trend,
                burst.last_send_us - prev.last_send_us,
                delta_recv_us * 1e-3,
            );
            self.prev_trend = trend;
        }

        self.prev_completed_burst = Some(burst);
    }

    fn compute_wls_slope(&self) -> f64 {
        let n = self.trend_window.len() as f64;
        let (mut sum_t, mut sum_d) = (0.0, 0.0);
        for &(t, d) in &self.trend_window {
            sum_t += t;
            sum_d += d;
        }
        let (mean_t, mean_d) = (sum_t / n, sum_d / n);
        let (mut num, mut den) = (0.0, 1e-6);
        for &(t, d) in &self.trend_window {
            let dt = t - mean_t;
            num += dt * (d - mean_d);
            den += dt * dt;
        }
        num / den
    }

    fn update_detector_state(
        &mut self,
        state: &mut BandwidthUsageState,
        trend: f64,
        delta_send_us: u64,
        delta_recv_ms: f64,
    ) {
        if trend > self.gamma {
            self.overuse_accum_us = self.overuse_accum_us.saturating_add(delta_send_us);
            if self.overuse_accum_us >= OVERUSE_HOLD_US {
                *state = BandwidthUsageState::Overusing;
            }
        } else if trend < -self.gamma {
            self.overuse_accum_us = 0;
            *state = BandwidthUsageState::Underusing;
        } else {
            self.overuse_accum_us = 0;
            *state = BandwidthUsageState::Normal;
        }

        let dt_ms = delta_recv_ms.clamp(0.5, 80.0);
        let diff = (trend.abs() - self.gamma).clamp(-12.0, 12.0);
        let k = if trend.abs() < self.gamma {
            K_GAMMA_DOWN
        } else {
            K_GAMMA_UP
        };
        self.gamma = (self.gamma + dt_ms * k * diff).clamp(GAMMA_MIN, GAMMA_MAX);
    }
}
