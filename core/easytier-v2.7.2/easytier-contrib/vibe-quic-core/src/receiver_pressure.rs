//! Sustained receiver pressure is independent of QUIC overuse. A slow
//! surface must not poison the network estimator or recursively cut the
//! user's ceiling on every LTR acknowledgement.
use crate::protocol::TransportFeedbackPacket;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct ReceiverPressure {
    last: Option<Instant>,
    hot: u8,
    cool: u8,
    limit: Option<u32>,
    sparse_loss: Option<Instant>,
}

impl ReceiverPressure {
    pub fn observe(&mut self, fb: &TransportFeedbackPacket, now: Instant, fps: f64, rate: u32) {
        let count = u32::from(fb.received_packets_window) + u32::from(fb.lost_packets_window);
        if count >= 32
            && fb.lost_packets_window > 0
            && u32::from(fb.lost_packets_window) * 100 <= count * 2
        {
            self.sparse_loss = Some(now);
        }
        if !fb.has_decoded_frame() || fb.track_id != 0 || fb.requests_ltr_repair() {
            return;
        }
        if let Some(prev) = self.last {
            let elapsed = now.saturating_duration_since(prev);
            if elapsed < Duration::from_millis(80) {
                return;
            }
            if elapsed > Duration::from_millis(600) {
                self.hot = 0;
                self.cool = 0;
                self.limit = None;
            }
        }
        self.last = Some(now);
        let slot = 1_000_000.0 / fps;
        let decode = f64::from(fb.avg_decode_time_us);
        // One pipelined decode can span a refresh interval without losing
        // throughput. Demand independent evidence of a backlog for that case.
        let slow = fb.decoder_pending_frames >= 3
            || (decode > 0.85 * slot && fb.decoder_pending_frames >= 1)
            || decode > 1.5 * slot;
        if slow {
            self.cool = 0;
            self.hot += 1;
            if self.hot >= 3 {
                let cap = self.limit.unwrap_or(rate).min(rate);
                let floor = (u64::from(rate) * 80 / 100) as u32;
                self.limit = Some(cap.saturating_sub(rate / 12).max(floor));
                self.hot = 0;
            }
        } else if fb.avg_decode_time_us != 0 {
            self.hot = 0;
            self.cool += 1;
            if self.cool >= 3 {
                self.cool = 0;
                self.limit = self
                    .limit
                    .map(|v| v.saturating_add((rate / 20).max(1)))
                    .filter(|v| *v < rate);
            }
        }
    }

    pub fn apply(&self, now: Instant, network: u32) -> u32 {
        if self
            .last
            .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(600))
        {
            self.limit.unwrap_or(network).min(network)
        } else {
            network
        }
    }

    /// One parity shard for substantial datagram trains only, with a short
    /// tail to avoid oscillating on and off between loss reports.
    pub fn fec(&self, now: Instant) -> u8 {
        u8::from(
            self.sparse_loss
                .is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(2)),
        )
    }
}

impl crate::gcc::VibeGccController {
    pub(crate) fn on_peer_feedback(
        &mut self,
        fb: &TransportFeedbackPacket,
        srtt: u64,
        host_us: u64,
    ) -> crate::gcc::VibeAbrDecision {
        let clean_rtt = srtt.max(1_000);
        self.last_quic_rtt_us = Some(clean_rtt);
        let base = self.current_min_rtt_us().map_or(clean_rtt, |v| v.min(clean_rtt));
        self.min_quic_rtt_us = Some(base);
        self.apply_feedback_at(fb, Some(clean_rtt.saturating_sub(base)), host_us)
    }
}
