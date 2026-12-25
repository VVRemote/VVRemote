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

/// Sliding-envelope + RLS clock-offset/skew calibrator converting unsynchronized `(server_send_ts_us, client_recv_ts_us)`
/// pairs into microsecond-accurate `calibrated_net_flight_us` without NTP/PTP synchronization.
#[derive(Debug, Clone)]
pub struct E2eBottleneckAnalyzer {
    initialized: bool,
    first_server_ts_us: u64,
    min_raw_offset_us: i64,
    baseline_min_rtt_half_us: u32,
    skew_ppm_est: f64,
    rls_p: f64,
    prev_srv_us: u64,
    prev_cli_us: u64,
}

impl Default for E2eBottleneckAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl E2eBottleneckAnalyzer {
    pub fn new() -> Self {
        Self {
            initialized: false,
            first_server_ts_us: 0,
            min_raw_offset_us: 0,
            baseline_min_rtt_half_us: 1_500,
            skew_ppm_est: 0.0,
            rls_p: 100.0,
            prev_srv_us: 0,
            prev_cli_us: 0,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Invoked on QUIC Connection Migration (`Direct LAN <-> EasyTier P2P <-> Relay`) so a path
    /// RTT step-change (`8 ms -> 45 ms`) re-anchors `min_raw_offset_us` immediately while keeping
    /// the already-converged crystal oscillator `skew_ppm_est`!
    pub fn on_path_changed(&mut self, new_rtt_hint_us: u32) {
        let preserved_skew = self.skew_ppm_est;
        let preserved_p = self.rls_p;
        *self = Self::new();
        self.skew_ppm_est = preserved_skew;
        self.rls_p = preserved_p;
        if new_rtt_hint_us > 0 {
            self.baseline_min_rtt_half_us = (new_rtt_hint_us / 2).max(200);
        }
    }

    pub fn update_rtt_hint_us(&mut self, rtt_us: u32) {
        if rtt_us > 0 {
            let half = (rtt_us / 2).max(200);
            self.baseline_min_rtt_half_us = if self.initialized {
                self.baseline_min_rtt_half_us.min(half).max(200)
            } else {
                half
            };
        }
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
        let raw_offset = (client_first_shard_recv_us as i64) - (server_send_ts_us as i64);
        if !self.initialized {
            self.initialized = true;
            self.first_server_ts_us = server_send_ts_us;
            self.min_raw_offset_us = raw_offset;
            self.prev_srv_us = server_send_ts_us;
            self.prev_cli_us = client_first_shard_recv_us;
        } else {
            let ds = (server_send_ts_us.saturating_sub(self.prev_srv_us)) as f64;
            let dc = (client_first_shard_recv_us as i64 - self.prev_cli_us as i64) as f64;
            if (2_000.0..=250_000.0).contains(&ds) {
                let err = (dc - ds) - self.skew_ppm_est * ds;
                if err.abs() < 4_000.0 {
                    let lambda = 0.999;
                    let denom = lambda + ds * self.rls_p * ds;
                    let k = (self.rls_p * ds) / denom;
                    self.skew_ppm_est = (self.skew_ppm_est + k * err).clamp(-2.5e-4, 2.5e-4);
                    self.rls_p = ((self.rls_p - k * ds * self.rls_p) / lambda).clamp(1e-8, 1e4);
                }
                self.prev_srv_us = server_send_ts_us;
                self.prev_cli_us = client_first_shard_recv_us;
            }
        }

        let elapsed_srv = server_send_ts_us.saturating_sub(self.first_server_ts_us) as f64;
        let drift_corr_us = (elapsed_srv * self.skew_ppm_est).round() as i64;
        let skew_adjusted_offset = raw_offset - drift_corr_us;
        if skew_adjusted_offset < self.min_raw_offset_us {
            self.min_raw_offset_us = skew_adjusted_offset;
        } else {
            self.min_raw_offset_us = self
                .min_raw_offset_us
                .saturating_add(1)
                .min(skew_adjusted_offset);
        }

        let jitter_above_min_us = (skew_adjusted_offset - self.min_raw_offset_us).max(0) as u32;
        let calibrated_net_flight_us = self
            .baseline_min_rtt_half_us
            .saturating_add(jitter_above_min_us);
        let client_reassembly_us = client_last_shard_recv_us
            .saturating_sub(client_first_shard_recv_us) as u32;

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
