//! Clean-Room `70%`-Ephemeral-Biased P2P Hole-Puncher, Paced Wave Shaper (`64` probes/wave, `20 ms`
//! spacing, single-flight `AtomicBool`, instant losing-socket cleanup), `CachedDirectRouteHint`,
//! and **Strict Zero-Relay `DirectRaceCoordinator`** (`< 450` lines, 100% AGPL/GPL-free).
//!
//! ## Strict Direct-First Zero-Relay Mandate
//! - `DirectRaceCoordinator` races **exclusively zero-relay (`route_cost < 2`) candidates**:
//!   1. `CachedDirectRouteHint` (Tier 0, `0 ms` stagger): last-winning direct endpoint;
//!   2. `LanDirect` + `PublicIpv6Direct` (Tier 1, `0 ms` stagger);
//!   3. `MappedGatewayWan` (`NAT-PMP / PCP / UPnP` `47999/udp`) + `SameWanCrossVlan` (Tier 2, `25 ms` stagger);
//!   4. `P2pHolePunch` (`±1` stride prediction + `70%` ephemeral-biased wave punching, Tier 3, `50 ms` stagger).
//! - **NO `0 ms` Relay Instant-On**: Any `MeteredRelayFallback` / `route_cost >= 2` candidate passed
//!   into `DirectRaceCoordinator` is unconditionally stripped before racing and refused by
//!   `CachedDirectRouteHint`. Relay remains fail-closed unless 100% of direct + P2P punch candidates
//!   fail **AND** `allow_single_session_relay` is explicitly authorized!

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::ops::RangeInclusive;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};


use crate::nat_candidates::{CandidateKind, DirectCandidate};
use crate::net_policy::{VspSyntheticFirewallPolicy, VspTraversalPolicy};
use crate::phys_net::bind_physical_udp_socket;
use crate::stun_mux::{
    PrflxProbePayload, encode_stun_binding_response_stack, encode_vsp_zero_amp_stun_request_stack,
    parse_stun_binding_request, parse_stun_binding_response,
};

#[inline]
fn splitmix64_next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Infers the peer kernel's ephemeral port allocator band from an observed port hint:
/// - `>= 49,152`: IANA / Windows / macOS / BSD / modern Android high ephemeral range (`49152..=65535`);
/// - `32,768..=60,999`: Linux / Android `ip_local_port_range` (`32768..=60999`);
/// - Otherwise: full unprivileged range (`1024..=65535`).
#[inline]
pub fn infer_peer_ephemeral_band(observed_port_hint: Option<u16>) -> RangeInclusive<u16> {
    match observed_port_hint {
        Some(p) if p >= *VspTraversalPolicy::IANA_HIGH_EPHEMERAL_RANGE.start() => {
            VspTraversalPolicy::IANA_HIGH_EPHEMERAL_RANGE
        }
        Some(p) if VspTraversalPolicy::LINUX_EPHEMERAL_RANGE.contains(&p) => {
            VspTraversalPolicy::LINUX_EPHEMERAL_RANGE
        }
        _ => VspTraversalPolicy::FULL_UNPRIVILEGED_PORT_RANGE,
    }
}

/// Generates `total_count` **100% deduplicated** target ports concentrating **70%**
/// (`VspTraversalPolicy::EPHEMERAL_BIAS_PERCENT`) inside the inferred peer OS ephemeral band and
/// **30%** across the remaining `1024..=65535` unprivileged port space.
pub fn generate_ephemeral_biased_ports(
    observed_port_hint: Option<u16>,
    total_count: usize,
    seed: u64,
) -> Vec<u16> {
    let full_min = *VspTraversalPolicy::FULL_UNPRIVILEGED_PORT_RANGE.start();
    let full_max = *VspTraversalPolicy::FULL_UNPRIVILEGED_PORT_RANGE.end();
    let max_unique = usize::from(full_max - full_min) + 1;
    let target_len = total_count.min(max_unique);
    if target_len == 0 {
        return Vec::new();
    }

    let band = infer_peer_ephemeral_band(observed_port_hint);
    let band_min = *band.start();
    let band_max = *band.end();
    let band_span = usize::from(band_max - band_min) + 1;
    let has_sub_band = band_span < max_unique;

    let mut out = Vec::with_capacity(target_len);
    let mut seen = HashSet::with_capacity(target_len * 2);
    let mut rng = seed ^ 0x5653_5031_0000_4799 ^ u64::from(observed_port_hint.unwrap_or(0));

    let band_quota = if has_sub_band {
        ((target_len * VspTraversalPolicy::EPHEMERAL_BIAS_PERCENT + 50) / 100).min(band_span)
    } else {
        target_len
    };

    if let Some(hint) = observed_port_hint.filter(|&p| p >= full_min) {
        seen.insert(hint);
        out.push(hint);
    }

    // Phase 1: Fill `70%` quota from the inferred high-probability OS ephemeral band.
    let mut attempts = 0usize;
    while out.len() < band_quota && attempts < band_quota * 16 + 64 {
        attempts += 1;
        let p = band_min + (splitmix64_next(&mut rng) % (band_span as u64)) as u16;
        if seen.insert(p) {
            out.push(p);
        }
    }
    if out.len() < band_quota {
        for p in band_min..=band_max {
            if out.len() >= band_quota {
                break;
            }
            if seen.insert(p) {
                out.push(p);
            }
        }
    }

    // Phase 2: Fill remaining `30%` strictly outside the sub-band (when a sub-band exists) so the
    // 70%/30% partition across `band` vs `complement(1024..=65535)` is exact and deduplicated!
    let full_span = max_unique as u64;
    let mut full_attempts = 0usize;
    while out.len() < target_len && full_attempts < target_len * 24 + 128 {
        full_attempts += 1;
        let p = full_min + (splitmix64_next(&mut rng) % full_span) as u16;
        if has_sub_band && (band_min..=band_max).contains(&p) && (max_unique - band_span) >= (target_len - band_quota) {
            continue;
        }
        if seen.insert(p) {
            out.push(p);
        }
    }
    if out.len() < target_len {
        for p in full_min..=full_max {
            if out.len() >= target_len {
                break;
            }
            if seen.insert(p) {
                out.push(p);
            }
        }
    }
    out
}

/// Verified winning direct/P2P endpoint persisted per peer Ed25519 identity (`Tier 0` `0 ms` race hint).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CachedDirectEntry {
    pub winning_addr: SocketAddr,
    pub kind: CandidateKind,
    pub rtt_us: u64,
    pub verified_at_ms: u64,
}

/// Process-local hints. Each match needs fresh validation on this session's socket.
const ROUTE_HINT_TTL: Duration = Duration::from_secs(45);
const ROUTE_HINT_CAPACITY: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RouteSnapshot {
    refreshed: Instant,
    network: u64,
    pub entry: CachedDirectEntry,
}

#[derive(Debug, Default)]
pub struct CachedDirectRouteHint {
    entries: Mutex<HashMap<[u8; 32], RouteSnapshot>>,
}

impl CachedDirectRouteHint {
    pub fn new() -> Self { Self::default() }

    pub fn record_direct_winner(
        &self, peer: [u8; 32], candidate: DirectCandidate, rtt_us: u64, now_ms: u64,
    ) -> bool {
        self.remember(peer, candidate, rtt_us, now_ms, 0)
    }

    pub(crate) fn remember(
        &self, peer: [u8; 32], candidate: DirectCandidate, rtt_us: u64, now_ms: u64, network: u64,
    ) -> bool {
        if !candidate.is_zero_relay() || candidate.addr.port() == 0
            || VspSyntheticFirewallPolicy::is_os_forbidden_synthetic_ip(candidate.addr.ip()) {
            return false;
        }
        let Ok(mut map) = self.entries.lock() else { return false };
        let now = Instant::now();
        map.retain(|_, route| now.saturating_duration_since(route.refreshed) < ROUTE_HINT_TTL);
        if map.len() >= ROUTE_HINT_CAPACITY && !map.contains_key(&peer)
            && let Some(old) = map.iter().min_by_key(|(_, route)| route.refreshed).map(|(id, _)| *id) {
            map.remove(&old);
        }
        let entry = CachedDirectEntry {
            winning_addr: candidate.addr,
            kind: candidate.kind,
            rtt_us: rtt_us.max(1),
            verified_at_ms: now_ms,
        };
        map.insert(peer, RouteSnapshot { refreshed: now, network, entry });
        true
    }

    pub fn lookup(&self, peer: &[u8; 32]) -> Option<CachedDirectEntry> {
        self.on_network(peer, 0)
    }

    pub(crate) fn on_network(&self, peer: &[u8; 32], network: u64) -> Option<CachedDirectEntry> {
        self.probe_snapshot(peer, network).map(|route| route.entry)
    }

    pub(crate) fn probe_snapshot(&self, peer: &[u8; 32], network: u64) -> Option<RouteSnapshot> {
        let mut map = self.entries.lock().ok()?;
        let route = *map.get(peer)?;
        if route.refreshed.elapsed() >= ROUTE_HINT_TTL {
            map.remove(peer);
            return None;
        }
        (route.network == network).then_some(route)
    }

    // A failed probe may outlive its session. Only discard the exact route
    // it tested, including its freshness, under the same lock as the check.
    pub(crate) fn discard_failed_probe(&self, peer: &[u8; 32], probed: RouteSnapshot) {
        if let Ok(mut map) = self.entries.lock() && map.get(peer) == Some(&probed) {
            map.remove(peer);
        }
    }

    pub(crate) fn touch_active_route(&self, peer: &[u8; 32], addr: SocketAddr) {
        if let Ok(mut map) = self.entries.lock()
            && let Some(route) = map.get_mut(peer)
            && route.entry.winning_addr == addr && route.refreshed.elapsed() < ROUTE_HINT_TTL {
            route.refreshed = Instant::now();
        }
    }

    pub fn invalidate(&self, peer: &[u8; 32]) {
        if let Ok(mut g) = self.entries.lock() { g.remove(peer); }
    }
}

#[test]
fn direct_route_hints_are_short_lived_and_network_scoped() {
    let cache = CachedDirectRouteHint::new();
    let candidate = DirectCandidate {
        addr: "192.168.1.72:47999".parse().unwrap(),
        kind: CandidateKind::LanDirect, route_cost: 0, probe_budget_ms: 80,
    };
    assert!(cache.remember([1; 32], candidate, 5_000, 1, 7));
    assert!(cache.on_network(&[1; 32], 8).is_none());
    assert!(cache.on_network(&[2; 32], 7).is_none());
    assert_eq!(cache.on_network(&[1; 32], 7).unwrap().winning_addr, candidate.addr);
    cache.entries.lock().unwrap().get_mut(&[1; 32]).unwrap().refreshed -= ROUTE_HINT_TTL;
    assert!(cache.on_network(&[1; 32], 7).is_none());
}

#[test]
fn timed_out_probe_only_retires_the_route_it_actually_checked() {
    let cache = CachedDirectRouteHint::new();
    let peer = [7; 32];
    let cand = DirectCandidate {
        addr: "192.168.1.72:47999".parse().unwrap(),
        kind: CandidateKind::LanDirect, route_cost: 0, probe_budget_ms: 80,
    };
    assert!(cache.remember(peer, cand, 900, 1, 7));
    let old = cache.probe_snapshot(&peer, 7).unwrap();
    assert!(cache.remember(peer, cand, 900, 1, 8));
    cache.discard_failed_probe(&peer, old);
    let current = cache.probe_snapshot(&peer, 8).unwrap();
    assert!(cache.remember(peer, cand, 500, 2, 8));
    cache.discard_failed_probe(&peer, current);
    let refreshed = cache.probe_snapshot(&peer, 8).unwrap();
    assert_eq!(refreshed.entry.rtt_us, 500);
    cache.discard_failed_probe(&peer, refreshed);
    assert!(cache.on_network(&peer, 8).is_none());
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PunchWaveConfig {
    pub is_mobile: bool,
    pub probes_per_wave: usize,
    pub wave_spacing_ms: u64,
    pub max_waves: usize,
    pub punch_token: u64,
    pub physical_if_index: Option<u32>,
}

impl PunchWaveConfig {
    pub const fn for_platform(is_mobile: bool, punch_token: u64) -> Self {
        Self {
            is_mobile,
            probes_per_wave: VspTraversalPolicy::PUNCH_PROBES_PER_WAVE,
            wave_spacing_ms: VspTraversalPolicy::PUNCH_WAVE_SPACING_MS,
            max_waves: 4,
            punch_token,
            physical_if_index: None,
        }
    }

    #[inline]
    pub const fn max_socket_pool(&self) -> usize {
        if self.is_mobile {
            VspTraversalPolicy::PUNCH_MAX_SOCKETS_MOBILE
        } else {
            VspTraversalPolicy::PUNCH_MAX_SOCKETS_DESKTOP
        }
    }
}

/// Winning punched physical OS socket ready for `VibeHybridUdpSocket::adopt_physical_socket` handoff.
pub struct PunchedSocketWinner {
    pub socket: UdpSocket,
    pub remote_addr: SocketAddr,
    pub rtt_us: u64,
    pub wave_idx: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectRaceError {
    PunchAlreadyInFlight,
    NoZeroRelayCandidates,
    AllDirectAndP2pCandidatesFailed,
    RelayBlockedByDirectFirstPolicy,
}

/// Single-flight P2P wave hole-puncher & **Direct-First Zero-Relay `DirectRaceCoordinator`**.
pub struct DirectRaceCoordinator {
    punch_in_flight: AtomicBool,
    pub route_cache: CachedDirectRouteHint,
}

impl Default for DirectRaceCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

impl DirectRaceCoordinator {
    pub fn new() -> Self {
        Self {
            punch_in_flight: AtomicBool::new(false),
            route_cache: CachedDirectRouteHint::new(),
        }
    }

    /// Builds the strictly **zero-relay** Happy-Eyeballs race plan:
    /// - Prepends any `CachedDirectRouteHint` for `peer_ed25519` at Tier 0 (`0 ms` stagger);
    /// - **Unconditionally strips** all `MeteredRelayFallback` and `route_cost >= 2` candidates
    ///   (guaranteeing zero `0 ms` relay pre-start or parallel relay warming!).
    pub fn build_zero_relay_race_plan(
        &self,
        peer_ed25519: &[u8; 32],
        candidates: &[DirectCandidate],
    ) -> Vec<DirectCandidate> {
        self.build_zero_relay_race_plan_on_network(peer_ed25519, 0, candidates)
    }

    pub fn build_zero_relay_race_plan_on_network(
        &self,
        peer_ed25519: &[u8; 32],
        network: u64,
        candidates: &[DirectCandidate],
    ) -> Vec<DirectCandidate> {
        let mut plan = Vec::with_capacity(candidates.len() + 1);
        if let Some(cached) = self.route_cache.on_network(peer_ed25519, network)
            && cached.kind.is_zero_relay()
        {
            plan.push(DirectCandidate {
                addr: cached.winning_addr,
                kind: CandidateKind::CachedDirectHint,
                route_cost: 0,
                probe_budget_ms: VspTraversalPolicy::DIRECT_RACE_DEFAULT_TIMEOUT_MS,
            });
        }
        for &c in candidates {
            if !c.is_zero_relay()
                || VspSyntheticFirewallPolicy::is_os_forbidden_synthetic_ip(c.addr.ip())
            {
                continue;
            }
            if !plan.iter().any(|existing| existing.addr == c.addr) {
                plan.push(c);
            }
        }
        plan.sort_by_key(|c| (c.kind.stagger_delay_ms(), c.kind));
        plan
    }

    /// Enforces the strict post-race fail-closed relay gate: relay is permitted **ONLY** when
    /// `direct_winner.is_none()` (100% of direct + P2P punch candidates failed) **AND**
    /// `allow_single_session_relay == true`.
    #[inline]
    pub const fn evaluate_post_race_relay_gate(
        direct_winner: Option<&DirectCandidate>,
        allow_single_session_relay: bool,
    ) -> Result<bool, DirectRaceError> {
        if direct_winner.is_some() {
            return Ok(false);
        }
        if allow_single_session_relay {
            Ok(true)
        } else {
            Err(DirectRaceError::RelayBlockedByDirectFirstPolicy)
        }
    }

    /// Synchronous single-flight paced wave hole-puncher (`64` probes/wave, `20 ms` spacing,
    /// `<= 32` mobile / `<= 64` desktop sockets). Immediately drops all losing `UdpSocket`s in `pool`
    /// the instant a single socket receives an authenticated `VP01` STUN Binding Response!
    pub fn execute_paced_hole_punch_sync(
        &self,
        remote_ip: IpAddr,
        target_ports: &[u16],
        cfg: PunchWaveConfig,
    ) -> Result<PunchedSocketWinner, DirectRaceError> {
        self.execute_paced_hole_punch_with_sockets_sync(remote_ip, target_ports, cfg, Vec::new())
    }

    /// Variant of [`Self::execute_paced_hole_punch_sync`] seeding `pool` with pre-probed physical
    /// sockets (e.g. `S_0` whose STUN-mapped external port was advertised to the host during
    /// `FRAME_P2P_RENDEZVOUS_REQUEST`) and handling both `0x0101` responses and simultaneous-open
    /// inbound `0x0001` `VP01` requests (including dynamically allocated Symmetric-Host ports).
    pub fn execute_paced_hole_punch_with_sockets_sync(
        &self,
        remote_ip: IpAddr,
        target_ports: &[u16],
        cfg: PunchWaveConfig,
        prebound_sockets: Vec<UdpSocket>,
    ) -> Result<PunchedSocketWinner, DirectRaceError> {
        struct SingleFlightGuard<'a>(&'a AtomicBool);
        impl Drop for SingleFlightGuard<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }

        if self
            .punch_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(DirectRaceError::PunchAlreadyInFlight);
        }
        let _guard = SingleFlightGuard(&self.punch_in_flight);

        if target_ports.is_empty()
            || VspSyntheticFirewallPolicy::is_os_forbidden_synthetic_ip(remote_ip)
        {
            return Err(DirectRaceError::NoZeroRelayCandidates);
        }

        let sock_cap = cfg.max_socket_pool().max(1);
        let is_v6 = remote_ip.is_ipv6();
        let mut pool: Vec<UdpSocket> = Vec::with_capacity(sock_cap);
        for s in prebound_sockets {
            if pool.len() >= sock_cap {
                break;
            }
            if let Ok(la) = s.local_addr()
                && la.is_ipv6() == is_v6
            {
                let _ = s.set_nonblocking(true);
                pool.push(s);
            }
        }
        while pool.len() < sock_cap {
            match bind_physical_udp_socket(is_v6, cfg.physical_if_index) {
                Ok(s) => {
                    let _ = s.set_nonblocking(true);
                    pool.push(s);
                }
                Err(_) => break,
            }
        }
        if pool.is_empty() {
            return Err(DirectRaceError::AllDirectAndP2pCandidatesFailed);
        }

        let expected_remote_ip = VspSyntheticFirewallPolicy::canonicalize_embedded_ip(remote_ip);
        let per_wave = cfg.probes_per_wave.clamp(1, 128);
        let wave_chunks: Vec<&[u16]> = target_ports
            .chunks(per_wave)
            .take(cfg.max_waves.max(1))
            .collect();
        let total_waves = wave_chunks.len();
        let mut sent_tx_ids: HashMap<(usize, SocketAddr), ([u8; 12], Instant, u16)> =
            HashMap::new();
        let mut rbuf = [0u8; 256];

        for (w_idx, port_chunk) in wave_chunks.into_iter().enumerate() {
            let wave_u16 = w_idx as u16;
            for (p_idx, &port) in port_chunk.iter().enumerate() {
                if port == 0 {
                    continue;
                }
                // Always prioritize `pool[0]` (the STUN-advertised socket) on probe #0 of every wave!
                let sock_idx = if p_idx == 0 {
                    0
                } else {
                    (w_idx * per_wave + p_idx) % pool.len()
                };
                let dst = SocketAddr::new(remote_ip, port);
                let mut tx_id = [0u8; 12];
                let tag = cfg
                    .punch_token
                    .wrapping_add(((w_idx as u64) << 16) | (p_idx as u64));
                tx_id[0..8].copy_from_slice(&tag.to_be_bytes());
                tx_id[8..10].copy_from_slice(&port.to_be_bytes());
                tx_id[10..12].copy_from_slice(&(sock_idx as u16).to_be_bytes());

                let prflx = PrflxProbePayload {
                    punch_token: cfg.punch_token,
                    role: 0,
                    flags: 1,
                    wave_seq: wave_u16,
                };
                let mut req = [0u8; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
                let req_len = encode_vsp_zero_amp_stun_request_stack(&tx_id, prflx, &mut req);
                if pool[sock_idx].send_to(&req[..req_len], dst).is_ok() {
                    sent_tx_ids.insert((sock_idx, dst), (tx_id, Instant::now(), wave_u16));
                }
            }

            let wait_ms = if w_idx + 1 == total_waves {
                cfg.wave_spacing_ms.max(90)
            } else {
                cfg.wave_spacing_ms.max(5)
            };
            let wait_until = Instant::now() + Duration::from_millis(wait_ms);
            while Instant::now() < wait_until {
                for s_idx in 0..pool.len() {
                    while let Ok((n, from)) = pool[s_idx].recv_from(&mut rbuf) {
                        if let Some((expected_tx, t0, w_seq)) = sent_tx_ids.get(&(s_idx, from))
                            && let Some((_mapped, echo_opt)) =
                                parse_stun_binding_response(&rbuf[..n], expected_tx)
                        {
                            let token_ok = cfg.punch_token == 0
                                || echo_opt.is_some_and(|e| {
                                    e.punch_token == cfg.punch_token
                                        && e.role == 1
                                        && (e.flags & 0x80) != 0
                                });
                            if token_ok {
                                let rtt_us = (t0.elapsed().as_micros() as u64).max(1);
                                let wave_won = *w_seq;
                                let winner_sock = pool.swap_remove(s_idx);
                                drop(pool);
                                return Ok(PunchedSocketWinner {
                                    socket: winner_sock,
                                    remote_addr: from,
                                    rtt_us,
                                    wave_idx: wave_won,
                                });
                            }
                        } else if cfg.punch_token != 0
                            && VspSyntheticFirewallPolicy::canonicalize_embedded_ip(from.ip())
                                == expected_remote_ip
                            && let Some((peer_tx, Some(peer_prflx))) =
                                parse_stun_binding_request(&rbuf[..n])
                            && peer_prflx.punch_token == cfg.punch_token
                            && peer_prflx.role == 1
                        {
                            // Simultaneous-open or Symmetric-Host hit: echo `0x0101` AND probe `from`
                            // directly so round-trip `0x0101` confirms full bidirectional NAT open!
                            let mut resp =
                                [0u8; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
                            let echo = PrflxProbePayload {
                                punch_token: cfg.punch_token,
                                role: 0,
                                flags: peer_prflx.flags | 0x80,
                                wave_seq: peer_prflx.wave_seq,
                            };
                            let resp_len = encode_stun_binding_response_stack(
                                &peer_tx,
                                from,
                                Some(echo),
                                &mut resp,
                            );
                            let _ = pool[s_idx].send_to(&resp[..resp_len], from);
                            if !sent_tx_ids.contains_key(&(s_idx, from)) {
                                let mut confirm_tx = [0u8; 12];
                                confirm_tx[0..8]
                                    .copy_from_slice(&(cfg.punch_token ^ 0xA5A5_5A5A).to_be_bytes());
                                confirm_tx[8..10].copy_from_slice(&from.port().to_be_bytes());
                                confirm_tx[10..12].copy_from_slice(&(s_idx as u16).to_be_bytes());
                                let mut creq =
                                    [0u8; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
                                let clen = encode_vsp_zero_amp_stun_request_stack(
                                    &confirm_tx,
                                    PrflxProbePayload {
                                        punch_token: cfg.punch_token,
                                        role: 0,
                                        flags: 1,
                                        wave_seq: wave_u16,
                                    },
                                    &mut creq,
                                );
                                if pool[s_idx].send_to(&creq[..clen], from).is_ok() {
                                    sent_tx_ids
                                        .insert((s_idx, from), (confirm_tx, Instant::now(), wave_u16));
                                }
                            }
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        Err(DirectRaceError::AllDirectAndP2pCandidatesFailed)
    }
}
