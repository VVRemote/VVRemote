use bytes::{Buf, BufMut, Bytes, BytesMut};
use prost::Message;
use serde::{Deserialize, Serialize};

/// Control-stream RPC message toggling wire-level & host-probe E2E pipeline timestamps.
/// When `enable_wire_timestamps == false` (default), wire overhead is strictly `0 Bytes`
/// (`0` `DGRAM_TIMING_PROBE` packets sent) and the host skips fine-grained stage timing probes.
#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct SetObservabilityConfig {
    #[prost(bool, tag = "1")]
    pub enable_wire_timestamps: bool,
    #[prost(uint32, tag = "2")]
    pub sample_interval_frames: u32, // 0 or 1 = every frame when enabled; N > 1 = every Nth frame
    #[prost(bool, tag = "3")]
    pub reset_skew_estimator: bool,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct SetObservabilityResponse {
    #[prost(bool, tag = "1")]
    pub wire_timestamps_active: bool,
    #[prost(uint32, tag = "2")]
    pub effective_sample_interval_frames: u32,
}

/// 16-byte Host Pipeline Stage Timing tuple carried inside `DGRAM_TIMING_PROBE (0x08)`.
/// Decoupled from `DGRAM_VIDEO_SHARD` so RS-FEC stripes remain uniform-length zero-copy slices
/// AND losing any individual video shard never causes survivor-bias loss of the timing probe!
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoE2eTimingExt {
    pub host_capture_dur_us: u32,
    pub host_encode_queue_us: u32,
    pub host_encode_dur_us: u32,
    pub host_pacer_hold_us: u32,
}

impl VideoE2eTimingExt {
    pub const WIRE_LEN: usize = 16;

    pub fn encode_into(&self, out: &mut BytesMut) {
        out.put_u32_le(self.host_capture_dur_us);
        out.put_u32_le(self.host_encode_queue_us);
        out.put_u32_le(self.host_encode_dur_us);
        out.put_u32_le(self.host_pacer_hold_us);
    }

    pub fn decode_prefix(mut buf: Bytes) -> Option<(Self, Bytes)> {
        if buf.len() < Self::WIRE_LEN {
            return None;
        }
        let ext = Self {
            host_capture_dur_us: buf.get_u32_le(),
            host_encode_queue_us: buf.get_u32_le(),
            host_encode_dur_us: buf.get_u32_le(),
            host_pacer_hold_us: buf.get_u32_le(),
        };
        Some((ext, buf))
    }

    pub fn total_host_us(&self) -> u64 {
        (self.host_capture_dur_us as u64)
            + (self.host_encode_queue_us as u64)
            + (self.host_encode_dur_us as u64)
            + (self.host_pacer_hold_us as u64)
    }
}

/// Standalone 32-byte timing probe with optional 12-byte input echo (`DGRAM_TIMING_PROBE = 0x08`).
/// Emitted ONLY when `wire_observability_enabled == true` at the final shard (`EOF`) of a
/// sampled frame (when all 4 host stage durations are physically finalized post-encode).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservabilityProbePacket {
    pub track_id: u8,
    pub flags: u16,
    pub frame_id: u32,
    pub server_eof_send_ts_us: u64,
    pub timing: VideoE2eTimingExt,
    pub input: crate::input_timing::InputEcho,
}

impl ObservabilityProbePacket {
    pub const TAG: u8 = 0x08;
    pub const WIRE_LEN: usize = 32;
    pub fn wire_len(&self) -> usize { Self::WIRE_LEN + if self.input.token != 0 { 12 } else { 0 } }
    pub fn epoch(&self) -> u8 { ((self.flags >> 8) & 15) as u8 }

    pub fn encode(&self) -> Bytes {
        let mut buf = BytesMut::with_capacity(self.wire_len());
        buf.put_u8(Self::TAG);
        buf.put_u8(self.track_id);
        buf.put_u16_le(self.flags);
        buf.put_u32_le(self.frame_id);
        buf.put_u64_le(self.server_eof_send_ts_us);
        self.timing.encode_into(&mut buf);
        if self.input.token != 0 { buf.put_u64_le(self.input.token); buf.put_u32_le(self.input.wait_us); }
        buf.freeze()
    }

    pub fn decode(mut raw: Bytes) -> Option<Self> {
        if raw.len() < Self::WIRE_LEN || raw[0] != Self::TAG {
            return None;
        }
        let _tag = raw.get_u8();
        let track_id = raw.get_u8();
        let flags = raw.get_u16_le();
        let frame_id = raw.get_u32_le();
        let server_eof_send_ts_us = raw.get_u64_le();
        let (timing, mut tail) = VideoE2eTimingExt::decode_prefix(raw)?;
        let input = match tail.len() {
            0 => Default::default(),
            12 => crate::input_timing::InputEcho { token: tail.get_u64_le(), wait_us: tail.get_u32_le() },
            _ => return None,
        };
        Some(Self {
            track_id,
            flags,
            frame_id,
            server_eof_send_ts_us,
            timing,
            input,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum BottleneckOrigin {
    Healthy = 0,
    HostGpuCapture = 1,
    HostEncoderSaturated = 2,
    NetworkFlightJitter = 3,
    ClientDecoderBacklog = 4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct E2eFrameDiagnostic {
    pub frame_id: u32,
    pub host_capture_dur_us: u32,
    pub host_encode_queue_us: u32,
    pub host_encode_dur_us: u32,
    pub host_pacer_hold_us: u32,
    pub calibrated_net_flight_us: u32,
    pub net_jitter_above_min_us: u32,
    pub client_reassembly_us: u32,
    pub client_decode_queue_us: u32,
    pub client_decode_dur_us: u32,
    pub total_glass_to_glass_us: u32,
    pub bottleneck: BottleneckOrigin,
}

/// A lower envelope of the difference between two monotonic clocks.
/// Advance the floor only over the *next* interval. Refitting the slope
/// must never move the start of a stream that may be hours old.
#[derive(Debug, Clone)]
struct ClockFloor {
    last_send_us: u64,
    floor_us: f64,
    slope_anchor: (u64, f64),
}

#[derive(Debug, Clone)]
pub struct E2eBottleneckAnalyzer {
    clock: Option<ClockFloor>,
    baseline_min_rtt_half_us: u32,
    skew: f64,
}

impl Default for E2eBottleneckAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl E2eBottleneckAnalyzer {
    pub fn new() -> Self {
        Self {
            clock: None,
            baseline_min_rtt_half_us: 1_500,
            skew: 0.0,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// A new path has a new latency floor. The device clocks are unchanged.
    pub fn on_path_changed(&mut self, new_rtt_hint_us: u32) {
        self.clock = None;
        self.baseline_min_rtt_half_us = 1_500;
        if new_rtt_hint_us > 0 {
            self.baseline_min_rtt_half_us = (new_rtt_hint_us / 2).max(200);
        }
    }

    pub fn update_rtt_hint_us(&mut self, rtt_us: u32) {
        if rtt_us > 0 {
            let half = (rtt_us / 2).max(200);
            self.baseline_min_rtt_half_us = if self.clock.is_some() {
                self.baseline_min_rtt_half_us.min(half).max(200)
            } else {
                half
            };
        }
    }

    fn excess_delay_us(&mut self, sent: u64, received: u64) -> u32 {
        const MAX_SKEW: f64 = 250e-6;
        const FLOOR_RISE: f64 = 20e-6;
        let offset = (i128::from(received) - i128::from(sent)) as f64;
        let clock = self.clock.get_or_insert(ClockFloor {
            last_send_us: sent,
            floor_us: offset,
            slope_anchor: (sent, offset),
        });
        if sent > clock.last_send_us {
            let step = sent - clock.last_send_us;
            clock.last_send_us = sent;
            // Retain fractional microseconds. Use time instead of frame count
            // so idle gaps and a change in FPS do not change the calibration.
            let drift = if step > 5_000_000 {
                MAX_SKEW
            } else {
                self.skew + FLOOR_RISE
            };
            clock.floor_us = offset.min(clock.floor_us + step as f64 * drift);

            // Single-frame jitter is orders of magnitude larger than clock
            // drift. Only estimate a slope over a long, near-floor span.
            let (anchor, before) = clock.slope_anchor;
            let span = sent - anchor;
            if span >= 1_000_000 {
                let delta = offset - before;
                if span <= 5_000_000 && delta.abs() < 4_000.0 && offset - clock.floor_us < 2_000.0 {
                    let slope = (delta / span as f64).clamp(-MAX_SKEW, MAX_SKEW);
                    self.skew += (slope - self.skew) * 0.25;
                }
                // Re-anchor even after long gaps so calibration always resumes.
                clock.slope_anchor = (sent, offset);
            }
        }
        // Late probes may be measured but cannot move the clock backwards.
        (offset - clock.floor_us).max(0.0).round() as u32
    }

    #[allow(clippy::too_many_arguments)]
    pub fn analyze_frame(
        &mut self,
        frame_id: u32,
        server_send_ts_us: u64,
        client_first_shard_recv_us: u64,
        client_last_shard_recv_us: u64,
        host_timing: VideoE2eTimingExt,
        client_decode_queue_us: u32,
        client_decode_dur_us: u32,
        target_frame_budget_us: u32,
    ) -> E2eFrameDiagnostic {
        // Anchor the network estimator at the first media byte; the full
        // first-to-ready interval is separately attributed to reassembly.
        let jitter_above_min_us =
            self.excess_delay_us(server_send_ts_us, client_first_shard_recv_us);
        let calibrated_net_flight_us = self
            .baseline_min_rtt_half_us
            .saturating_add(jitter_above_min_us);
        let client_reassembly_us =
            client_last_shard_recv_us.saturating_sub(client_first_shard_recv_us) as u32;

        let total_us = (host_timing.total_host_us() as u32)
            .saturating_add(calibrated_net_flight_us)
            .saturating_add(client_reassembly_us)
            .saturating_add(client_decode_queue_us)
            .saturating_add(client_decode_dur_us);

        let budget = target_frame_budget_us.max(1_000);
        let capture_stage = host_timing.host_capture_dur_us;
        let encode_stage = host_timing
            .host_encode_queue_us
            .saturating_add(host_timing.host_encode_dur_us);
        let net_stage = jitter_above_min_us
            .saturating_add(host_timing.host_pacer_hold_us)
            .saturating_add(client_reassembly_us);
        let decode_stage = client_decode_queue_us.saturating_add(client_decode_dur_us);

        let bottleneck = if capture_stage <= budget / 2
            && encode_stage <= budget
            && net_stage <= 6_000
            && decode_stage <= budget
        {
            BottleneckOrigin::Healthy
        } else {
            let max_stage = capture_stage
                .max(encode_stage)
                .max(net_stage)
                .max(decode_stage);
            if max_stage == net_stage && net_stage > 6_000 {
                BottleneckOrigin::NetworkFlightJitter
            } else if max_stage == decode_stage {
                BottleneckOrigin::ClientDecoderBacklog
            } else if max_stage == encode_stage {
                BottleneckOrigin::HostEncoderSaturated
            } else {
                BottleneckOrigin::HostGpuCapture
            }
        };

        E2eFrameDiagnostic {
            frame_id,
            host_capture_dur_us: host_timing.host_capture_dur_us,
            host_encode_queue_us: host_timing.host_encode_queue_us,
            host_encode_dur_us: host_timing.host_encode_dur_us,
            host_pacer_hold_us: host_timing.host_pacer_hold_us,
            calibrated_net_flight_us,
            net_jitter_above_min_us: jitter_above_min_us,
            client_reassembly_us,
            client_decode_queue_us: client_decode_queue_us,
            client_decode_dur_us: client_decode_dur_us,
            total_glass_to_glass_us: total_us,
            bottleneck,
        }
    }
}

#[cfg(test)]
mod clock_tests {
    use super::*;

    fn observe(a: &mut E2eBottleneckAnalyzer, id: u32, sent: u64, extra_us: u64) -> u32 {
        let received = 1_000_000 + sent + extra_us;
        a.analyze_frame(
            id,
            sent,
            received,
            received + 250,
            VideoE2eTimingExt::default(),
            100,
            500,
            6_944,
        )
        .net_jitter_above_min_us
    }

    #[test]
    fn stable_link_does_not_accrue_session_age_as_latency() {
        for period in [6_944, 16_667, 41_667] {
            let mut a = E2eBottleneckAnalyzer::new();
            let mut peak = 0;
            for i in 0..(600_000_000 / period) {
                let jitter = [0, 80, 40, 120, 20, 60, 100][i as usize % 7];
                peak = peak.max(observe(&mut a, i as u32, i * period, jitter));
            }
            assert!(
                peak < 1_000,
                "period={period}us, peak={peak}us for 120us of jitter"
            );
        }
    }

    #[test]
    fn long_clock_skew_and_a_late_probe_do_not_hide_a_real_queue() {
        for ppm in [-200_i64, 200] {
            let mut a = E2eBottleneckAnalyzer::new();
            let mut sent = 0_u64;
            let mut peak = 0;
            let offset = |ts: u64| (200_000 + ts as i64 * ppm / 1_000_000) as u64;
            for id in 0..15_000 {
                sent += 40_000;
                peak = peak.max(observe(&mut a, id, sent, offset(sent)));
            }
            assert!(peak < 1_000, "{ppm} ppm, peak {peak}us");
            let mut reference = a.clone();
            observe(&mut a, 15_001, sent - 500_000, 0);
            for id in 15_002..15_252 {
                sent += 40_000;
                let delay = offset(sent) + 35_000;
                let actual = observe(&mut a, id, sent, delay);
                assert_eq!(actual, observe(&mut reference, id, sent, delay));
                assert!((34_000..=36_000).contains(&actual), "queue {actual}us");
            }
        }
    }

    #[test]
    fn idle_gaps_do_not_freeze_skew_and_backlog_remains_visible() {
        let mut a = E2eBottleneckAnalyzer::new();
        observe(&mut a, 1, 1, 100);
        observe(&mut a, 2, 41_668, 0);
        let mut last = 0;
        for i in 0..600 {
            last = observe(&mut a, i + 3, 1_000_000 * (i as u64 + 1), 0);
        }
        assert!(last < 1_000, "idle drift={last}us");
        let queued = observe(&mut a, 604, 600_041_667, 35_000);
        assert!((34_000..=36_000).contains(&queued), "queue={queued}us");
        a.on_path_changed(42_000);
        assert_eq!(observe(&mut a, 605, 600_083_334, 50_000), 0);
    }
}
