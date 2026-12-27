//! Clean-Room Direct/P2P Candidate Taxonomy & Cross-WAN RFC 1918 Collision Sanitizer (`< 210` lines).
//!
//! ## Candidate Safety Rules
//! 1. **Different-WAN RFC 1918 Collision Stripping**: Private IPv4 candidates (`10.0.0.0/8`,
//!    `172.16.0.0/12`, `192.168.0.0/16`) that do not match a local interface subnet are **stripped**
//!    whenever `local_wan_ip != remote_wan_ip` (or WAN IP is unknown), preventing home-router
//!    `192.168.1.x` false-positive dialing against unrelated local devices.
//! 2. **Same-WAN Cross-VLAN Hairpin Exemption**: When `local_wan_ip.is_some() && local_wan_ip == remote_wan_ip`
//!    (same campus/enterprise NAT gateway across routed VLANs), exempts **at most `2`** cross-subnet
//!    RFC 1918 candidates with a strict `45 ms` probe budget (`CROSS_VLAN_HAIRPIN_BUDGET_MS`).
//! 3. **Zero-Relay Classification (`is_zero_relay`)**: Strictly separates `route_cost < 2` direct/P2P
//!    candidates from `MeteredRelayFallback` (`route_cost >= 2`) so `DirectRaceCoordinator` never races relays.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use crate::net_policy::{VspSyntheticFirewallPolicy, VspTraversalPolicy};
use crate::portmap_gateway::is_globally_routable_wan_ipv4;

/// Direct-first Happy-Eyeballs candidate tier (`Tier 0..=3` are strictly zero-relay!).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CandidateKind {
    /// Tier 0 (`0 ms` stagger): Last-winning direct endpoint from `CachedDirectRouteHint`.
    CachedDirectHint = 0,
    /// Tier 1a (`0..25 ms` stagger): Same-subnet physical LAN IPv4 or link-reachable LAN IPv6.
    LanDirect = 1,
    /// Tier 1b (`0..25 ms` stagger): Opted-in third-party overlay direct endpoint (Tailscale / ZeroTier / WireGuard).
    OverlayDirect = 2,
    /// Tier 1c (`0..25 ms` stagger): Globally routable end-to-end IPv6 (`2000::/3`).
    PublicIpv6Direct = 3,
    /// Tier 2a (`25..50 ms` stagger): Gateway-mapped WAN IPv4 (`NAT-PMP / PCP / UPnP` `47999/udp`).
    MappedGatewayWan = 4,
    /// Tier 2b (`25..50 ms` stagger, `<= 2` candidates, `45 ms` cap): Same-WAN cross-VLAN RFC 1918.
    SameWanCrossVlan = 5,
    /// Tier 3 (`50 ms+` stagger): Direct P2P hole-punched endpoint (`cost <= 1`, zero relay!).
    P2pHolePunch = 6,
    /// Excluded from `DirectRaceCoordinator`: metered relay (`cost >= 2`), gated behind 100% direct failure + opt-in.
    MeteredRelayFallback = 99,
}

impl CandidateKind {
    /// Returns `true` iff this candidate carries zero relay hops (`cost < 2`).
    #[inline]
    pub const fn is_zero_relay(self) -> bool {
        !matches!(self, Self::MeteredRelayFallback)
    }

    /// Happy-Eyeballs launch stagger offset (milliseconds) inside `DirectRaceCoordinator`.
    #[inline]
    pub const fn stagger_delay_ms(self) -> u64 {
        match self {
            Self::CachedDirectHint => 0,
            Self::LanDirect | Self::OverlayDirect | Self::PublicIpv6Direct => 0,
            Self::MappedGatewayWan | Self::SameWanCrossVlan => {
                VspTraversalPolicy::HAPPY_EYEBALLS_STAGGER_MS
            }
            Self::P2pHolePunch => VspTraversalPolicy::HAPPY_EYEBALLS_STAGGER_MS * 2,
            Self::MeteredRelayFallback => u64::MAX,
        }
    }
}

/// Sanitized candidate endpoint annotated with route cost and optional cross-VLAN probe budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirectCandidate {
    pub addr: SocketAddr,
    pub kind: CandidateKind,
    pub route_cost: u8,
    pub probe_budget_ms: u64,
}

impl DirectCandidate {
    #[inline]
    pub const fn is_zero_relay(&self) -> bool {
        self.kind.is_zero_relay() && self.route_cost < VspTraversalPolicy::RELAY_MIN_ROUTE_COST
    }
}

/// Returns `true` iff `ip` lies in RFC 1918 private IPv4 space (`10/8`, `172.16/12`, `192.168/16`).
#[inline]
pub const fn is_rfc1918_private_ipv4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 10 || (o[0] == 172 && (o[1] & 0xF0) == 16) || (o[0] == 192 && o[1] == 168)
}

#[inline]
fn ipv4_matches_subnet(ip: Ipv4Addr, net: Ipv4Addr, prefix_len: u8) -> bool {
    let p = prefix_len.min(32);
    if p == 0 {
        return false;
    }
    let mask = u32::MAX << (32 - p);
    (u32::from_be_bytes(ip.octets()) & mask) == (u32::from_be_bytes(net.octets()) & mask)
}

/// Sanitizes peer-advertised socket candidates:
/// - Strips synthetic (`fd56:5350:0100::/48`, `198.19.254.0/24`), Fake-IP (`198.18.0.0/15`),
///   EasyTier virtual subnets (`10.144.0.0/16`, `10.126.0.0/16`), loopback, unspecified,
///   link-local, and multicast addresses;
/// - Keeps same-subnet RFC 1918 IPs as `LanDirect`;
/// - When `local_overlay_subnets` is non-empty (opt-in third-party overlay routing enabled),
///   keeps peer candidates matching an active local overlay subnet (including RFC 6598
///   `100.64.0.0/10`, WireGuard, or ZeroTier subnets) as `OverlayDirect` (`route_cost = 0`);
/// - Strips unmatched CGNAT (`100.64.0.0/10`) and cross-subnet RFC 1918 IPs on different WANs,
///   while exempting `<= 2` cross-VLAN private candidates (`probe_budget_ms = 45`) when
///   `local_wan_ip == remote_wan_ip` (both `Some` and non-unspecified).
pub fn sanitize_peer_lan_candidates(
    local_lan_subnets: &[(Ipv4Addr, u8)],
    local_overlay_subnets: &[(Ipv4Addr, u8)],
    local_wan_ip: Option<IpAddr>,
    remote_wan_ip: Option<IpAddr>,
    raw_candidates: &[SocketAddr],
) -> Vec<DirectCandidate> {
    let same_wan = match (local_wan_ip, remote_wan_ip) {
        (Some(l), Some(r)) => {
            let cl = VspSyntheticFirewallPolicy::canonicalize_embedded_ip(l);
            let cr = VspSyntheticFirewallPolicy::canonicalize_embedded_ip(r);
            !cl.is_unspecified() && !cl.is_loopback() && cl == cr
        }
        _ => false,
    };

    let mut out: Vec<DirectCandidate> = Vec::with_capacity(raw_candidates.len());
    let mut cross_vlan_kept = 0usize;

    for &raw_sa in raw_candidates {
        if raw_sa.port() == 0
            || VspSyntheticFirewallPolicy::is_os_forbidden_synthetic_ip(raw_sa.ip())
            || VspSyntheticFirewallPolicy::is_synthetic_tunnel_ip(raw_sa.ip())
            || VspSyntheticFirewallPolicy::is_rfc2544_fake_ip(raw_sa.ip())
        {
            continue;
        }
        let canon_ip = VspSyntheticFirewallPolicy::canonicalize_embedded_ip(raw_sa.ip());
        let norm_sa = SocketAddr::new(canon_ip, raw_sa.port());
        if out.iter().any(|c| c.addr == norm_sa) {
            continue;
        }

        match canon_ip {
            IpAddr::V4(v4) => {
                let o = v4.octets();
                if v4.is_loopback()
                    || v4.is_unspecified()
                    || v4.is_link_local()
                    || v4.is_multicast()
                    || v4.is_broadcast()
                    || (o[0] == 10 && (o[1] == 144 || o[1] == 126))
                {
                    continue;
                }
                let on_local_lan = is_rfc1918_private_ipv4(v4)
                    && local_lan_subnets
                        .iter()
                        .any(|&(net, pfx)| ipv4_matches_subnet(v4, net, pfx));
                let on_local_overlay = !local_overlay_subnets.is_empty()
                    && local_overlay_subnets
                        .iter()
                        .any(|&(net, pfx)| ipv4_matches_subnet(v4, net, pfx));
                if on_local_lan {
                    out.push(DirectCandidate {
                        addr: norm_sa,
                        kind: CandidateKind::LanDirect,
                        route_cost: 0,
                        probe_budget_ms: VspTraversalPolicy::DIRECT_RACE_DEFAULT_TIMEOUT_MS,
                    });
                } else if on_local_overlay {
                    out.push(DirectCandidate {
                        addr: norm_sa,
                        kind: CandidateKind::OverlayDirect,
                        route_cost: 0,
                        probe_budget_ms: VspTraversalPolicy::DIRECT_RACE_DEFAULT_TIMEOUT_MS,
                    });
                } else if is_rfc1918_private_ipv4(v4) {
                    if same_wan
                        && cross_vlan_kept < VspTraversalPolicy::MAX_SAME_WAN_CROSS_VLAN_CANDIDATES
                    {
                        cross_vlan_kept += 1;
                        out.push(DirectCandidate {
                            addr: norm_sa,
                            kind: CandidateKind::SameWanCrossVlan,
                            route_cost: 0,
                            probe_budget_ms: VspTraversalPolicy::CROSS_VLAN_HAIRPIN_BUDGET_MS,
                        });
                    }
                } else if is_globally_routable_wan_ipv4(v4) {
                    out.push(DirectCandidate {
                        addr: norm_sa,
                        kind: CandidateKind::MappedGatewayWan,
                        route_cost: 0,
                        probe_budget_ms: VspTraversalPolicy::DIRECT_RACE_DEFAULT_TIMEOUT_MS,
                    });
                }
            }
            IpAddr::V6(v6) => {
                let s0 = v6.segments()[0];
                if v6.is_loopback()
                    || v6.is_unspecified()
                    || v6.is_multicast()
                    || (s0 & 0xFFC0) == 0xFE80
                {
                    continue;
                }
                let is_ula = (s0 & 0xFE00) == 0xFC00;
                if !is_ula {
                    out.push(DirectCandidate {
                        addr: norm_sa,
                        kind: CandidateKind::PublicIpv6Direct,
                        route_cost: 0,
                        probe_budget_ms: VspTraversalPolicy::DIRECT_RACE_DEFAULT_TIMEOUT_MS,
                    });
                }
            }
        }
    }

    out.sort_by_key(|c| c.kind);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_candidates_require_matching_local_overlay_subnet_and_block_fake_ip() {
        let lan = [(Ipv4Addr::new(192, 168, 1, 0), 24)];
        let overlays = [
            (Ipv4Addr::new(100, 64, 0, 1), 10),
            (Ipv4Addr::new(10, 8, 0, 1), 24),
        ];
        let raw: Vec<SocketAddr> = [
            "100.64.12.34:47999",
            "10.8.0.42:47999",
            "198.18.0.1:47999",
            "198.19.254.1:47999",
            "10.144.8.5:47999",
            "[fd56:5350:0100::1]:47999",
        ]
        .iter()
        .map(|s| s.parse().unwrap())
        .collect();

        // Opt-in disabled (empty overlay list): overlay candidates must be dropped.
        let disabled = sanitize_peer_lan_candidates(&lan, &[], None, None, &raw);
        assert!(disabled.is_empty(), "expected no candidates when overlay opt-in is off");

        // Opt-in enabled: matching Tailscale & WireGuard candidates kept as OverlayDirect (cost 0),
        // while Clash Fake-IP, synthetic tunnel, and EasyTier subnets remain strictly rejected.
        let enabled = sanitize_peer_lan_candidates(&lan, &overlays, None, None, &raw);
        assert_eq!(enabled.len(), 2);
        for cand in &enabled {
            assert_eq!(cand.kind, CandidateKind::OverlayDirect);
            assert_eq!(cand.route_cost, 0);
            assert!(cand.is_zero_relay());
            assert_eq!(cand.kind.stagger_delay_ms(), 0);
        }
        assert!(enabled.iter().any(|c| c.addr == "100.64.12.34:47999".parse().unwrap()));
        assert!(enabled.iter().any(|c| c.addr == "10.8.0.42:47999".parse().unwrap()));
    }
}
