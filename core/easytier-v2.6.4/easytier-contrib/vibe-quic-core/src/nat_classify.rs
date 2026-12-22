//! Clean-Room 6-Tier NAT Mapping Classifier (`NatMappingBehavior`), Immediate 2-Sample Cone
//! Short-Circuit, Loss-Tolerant Sequence-Normalized Stride Estimator `(port_b - port_a) / (idx_b - idx_a)`,
//! and `±1`-Neighbor-Jittered Port Predictor (`< 240` lines, 100% Clean-Room RFC 5389 / RFC 4787).

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use crate::net_policy::{VspSyntheticFirewallPolicy, VspTraversalPolicy};
use crate::portmap_gateway::is_globally_routable_wan_ipv4;

/// 6-tier RFC 4787 / symmetric-stride NAT mapping taxonomy guiding `DirectRaceCoordinator` & `nat_punch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NatMappingBehavior {
    /// Local physical socket IP:port matches STUN-mapped external IP:port on a globally routable address.
    OpenInternet,
    /// Endpoint-Independent Mapping (Full/Restricted/Port-Restricted Cone): identical external `(ip, port)`
    /// across distinct remote STUN destinations.
    EndpointIndependentCone,
    /// Monotonically increasing port allocation (`+stride` per new destination 5-tuple, `1..=64`).
    SymmetricLinearInc { stride: u16 },
    /// Monotonically decreasing port allocation (`-stride` per new destination 5-tuple, `1..=64`).
    SymmetricLinearDec { stride: u16 },
    /// Unpredictable or multi-IP CGNAT symmetric port randomization (triggers `70%` ephemeral-biased wave punch).
    SymmetricRandom,
    /// Zero STUN responses received across physical probes.
    UdpBlocked,
}

impl NatMappingBehavior {
    #[inline]
    pub const fn is_cone_or_open(self) -> bool {
        matches!(self, Self::OpenInternet | Self::EndpointIndependentCone)
    }

    #[inline]
    pub const fn max_sample3_wait() -> Duration {
        Duration::from_millis(VspTraversalPolicy::NAT_CLASSIFY_SAMPLE3_MAX_WAIT_MS)
    }
}

/// Indexed STUN Binding observation (`probe_idx` increments monotonically per emitted probe socket/target
/// even when intermediate UDP probes are lost on the wire).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NatStunSample {
    pub probe_idx: u16,
    pub local_addr: SocketAddr,
    pub server_addr: SocketAddr,
    pub mapped_addr: SocketAddr,
}

#[inline]
fn is_globally_routable_ip(ip: IpAddr) -> bool {
    match VspSyntheticFirewallPolicy::canonicalize_embedded_ip(ip) {
        IpAddr::V4(v4) => is_globally_routable_wan_ipv4(v4),
        IpAddr::V6(v6) => {
            let s0 = v6.segments()[0];
            !v6.is_loopback()
                && !v6.is_unspecified()
                && !v6.is_multicast()
                && (s0 & 0xFE00) != 0xFC00
                && (s0 & 0xFFC0) != 0xFE80
        }
    }
}

/// Immediate 2-sample short-circuit check: when two distinct STUN server endpoints report the exact
/// same mapped external `(ip, port)` from the same local socket, returns `Some(OpenInternet | EndpointIndependentCone)`
/// immediately so the caller skips the `65 ms` 3rd-sample wait!
#[inline]
pub fn try_short_circuit_two_samples(s0: &NatStunSample, s1: &NatStunSample) -> Option<NatMappingBehavior> {
    if s0.server_addr == s1.server_addr {
        return None;
    }
    if s0.mapped_addr == s1.mapped_addr {
        let same_as_local = s0.local_addr == s0.mapped_addr
            && is_globally_routable_ip(s0.mapped_addr.ip());
        return Some(if same_as_local {
            NatMappingBehavior::OpenInternet
        } else {
            NatMappingBehavior::EndpointIndependentCone
        });
    }
    None
}

/// Loss-tolerant sequence-normalized signed port stride `(port_b - port_a) / (idx_b - idx_a)`.
/// Properly recovers `stride = 2` even if `probe_idx = 1` dropped (`idx 0 -> port 50000`, `idx 2 -> port 50004`
/// gives `(50004 - 50000) / (2 - 0) = +2`).
#[inline]
pub fn compute_normalized_port_stride(a: &NatStunSample, b: &NatStunSample) -> Option<i32> {
    if b.probe_idx <= a.probe_idx || a.mapped_addr.ip() != b.mapped_addr.ip() {
        return None;
    }
    let idx_span = i32::from(b.probe_idx - a.probe_idx);
    let port_diff = i32::from(b.mapped_addr.port()) - i32::from(a.mapped_addr.port());
    if port_diff == 0 {
        return Some(0);
    }
    // Round to nearest integer step across `idx_span` while requiring bounded residual `<= idx_span`.
    let step = if port_diff >= 0 {
        (port_diff + idx_span / 2) / idx_span
    } else {
        (port_diff - idx_span / 2) / idx_span
    };
    let residual = (port_diff - step * idx_span).abs();
    if step == 0 || residual > idx_span {
        return None;
    }
    Some(step)
}

/// Classifies NAT mapping behavior from `0..=N` STUN observations collected within the `65 ms` window.
pub fn classify_nat_samples(samples: &[NatStunSample]) -> NatMappingBehavior {
    if samples.is_empty() {
        return NatMappingBehavior::UdpBlocked;
    }
    if samples.len() == 1 {
        let s0 = &samples[0];
        return if s0.local_addr == s0.mapped_addr && is_globally_routable_ip(s0.mapped_addr.ip()) {
            NatMappingBehavior::OpenInternet
        } else {
            NatMappingBehavior::EndpointIndependentCone
        };
    }

    let mut sorted = samples.to_vec();
    sorted.sort_by_key(|s| s.probe_idx);
    sorted.dedup_by_key(|s| s.probe_idx);

    if sorted.len() == 1 {
        return NatMappingBehavior::EndpointIndependentCone;
    }
    if let Some(cone) = try_short_circuit_two_samples(&sorted[0], &sorted[1]) {
        return cone;
    }
    if sorted.windows(2).any(|w| w[0].mapped_addr.ip() != w[1].mapped_addr.ip()) {
        return NatMappingBehavior::SymmetricRandom;
    }

    let max_stride = i32::from(VspTraversalPolicy::NAT_MAX_LINEAR_STRIDE);
    let Some(first_step) = compute_normalized_port_stride(&sorted[0], &sorted[1]) else {
        return NatMappingBehavior::SymmetricRandom;
    };
    if first_step == 0 {
        return NatMappingBehavior::EndpointIndependentCone;
    }
    if first_step.abs() > max_stride {
        return NatMappingBehavior::SymmetricRandom;
    }

    // When a 3rd sample arrived before the 65ms timeout, verify directional & `±1` step consistency!
    for win in sorted.windows(2).skip(1) {
        let Some(step) = compute_normalized_port_stride(&win[0], &win[1]) else {
            return NatMappingBehavior::SymmetricRandom;
        };
        if step.signum() != first_step.signum() || (step - first_step).abs() > 1 {
            return NatMappingBehavior::SymmetricRandom;
        }
    }

    if first_step > 0 {
        NatMappingBehavior::SymmetricLinearInc {
            stride: first_step as u16,
        }
    } else {
        NatMappingBehavior::SymmetricLinearDec {
            stride: (-first_step) as u16,
        }
    }
}

#[inline]
fn wrap_unprivileged_port(port_i32: i32) -> u16 {
    let min_p = i32::from(*VspTraversalPolicy::FULL_UNPRIVILEGED_PORT_RANGE.start());
    let max_p = i32::from(*VspTraversalPolicy::FULL_UNPRIVILEGED_PORT_RANGE.end());
    let span = max_p - min_p + 1;
    let shifted = (port_i32 - min_p).rem_euclid(span);
    (min_p + shifted) as u16
}

fn push_unique_port(out: &mut Vec<u16>, port: u16) {
    if port >= 1024 && !out.contains(&port) {
        out.push(port);
    }
}

/// Predicts ordered target punch ports from `last_observed_port` and classified `NatMappingBehavior`.
/// For linear symmetric NATs, emits **`±1` neighbor jitter (`pred - 1, pred, pred + 1`)** on
/// `step <= 2` (`VspTraversalPolicy::NAT_STRIDE_JITTER_MAX_STEP`) to tolerate concurrent OS background sockets.
pub fn predict_stride_target_ports(
    last_observed_port: u16,
    behavior: NatMappingBehavior,
    max_steps: u16,
) -> Vec<u16> {
    let base = last_observed_port.max(1024);
    let signed_stride: i32 = match behavior {
        NatMappingBehavior::OpenInternet | NatMappingBehavior::EndpointIndependentCone => {
            return vec![base];
        }
        NatMappingBehavior::SymmetricLinearInc { stride } => i32::from(stride.max(1)),
        NatMappingBehavior::SymmetricLinearDec { stride } => -i32::from(stride.max(1)),
        NatMappingBehavior::SymmetricRandom | NatMappingBehavior::UdpBlocked => {
            return Vec::new();
        }
    };

    let steps = max_steps.clamp(1, 32);
    let mut ports = Vec::with_capacity((steps as usize) * 3);
    for step in 1..=steps {
        let pred = wrap_unprivileged_port(i32::from(base) + signed_stride * i32::from(step));
        if step <= VspTraversalPolicy::NAT_STRIDE_JITTER_MAX_STEP {
            let prev_n = wrap_unprivileged_port(i32::from(pred) - 1);
            let next_n = wrap_unprivileged_port(i32::from(pred) + 1);
            push_unique_port(&mut ports, prev_n);
            push_unique_port(&mut ports, pred);
            push_unique_port(&mut ports, next_n);
        } else {
            push_unique_port(&mut ports, pred);
        }
    }
    ports
}
