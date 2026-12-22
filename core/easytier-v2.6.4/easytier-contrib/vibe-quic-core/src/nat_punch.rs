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

use dashmap::DashMap;
use once_cell::sync::Lazy;

use crate::nat_candidates::{CandidateKind, DirectCandidate};
use crate::net_policy::{VspSyntheticFirewallPolicy, VspTraversalPolicy};
use crate::phys_net::bind_physical_udp_socket;
use crate::stun_mux::{
    PrflxProbePayload, encode_stun_binding_request_stack, parse_stun_binding_response,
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

static GLOBAL_DIRECT_ROUTE_CACHE: Lazy<DashMap<[u8; 32], CachedDirectEntry>> =
    Lazy::new(DashMap::new);

/// Persistent direct-only winning-route cache (`CachedDirectRouteHint`).
/// **Strictly refuses** to store `MeteredRelayFallback`, `route_cost >= 2`, or synthetic addresses!
#[derive(Debug, Default)]
pub struct CachedDirectRouteHint {
    local_entries: Mutex<HashMap<[u8; 32], CachedDirectEntry>>,
}

impl CachedDirectRouteHint {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a verified direct/P2P winner (`returns false` and refuses storage if relay or synthetic).
    pub fn record_direct_winner(
        &self,
        peer_ed25519: [u8; 32],
        candidate: DirectCandidate,
        rtt_us: u64,
        now_ms: u64,
    ) -> bool {
        if !candidate.is_zero_relay()
            || VspSyntheticFirewallPolicy::is_os_forbidden_synthetic_ip(candidate.addr.ip())
        {
            return false;
        }
        let entry = CachedDirectEntry {
            winning_addr: candidate.addr,
            kind: candidate.kind,
            rtt_us: rtt_us.max(1),
            verified_at_ms: now_ms,
        };
        if let Ok(mut g) = self.local_entries.lock() {
            g.insert(peer_ed25519, entry);
        }
        GLOBAL_DIRECT_ROUTE_CACHE.insert(peer_ed25519, entry);
        true
    }

    pub fn lookup(&self, peer_ed25519: &[u8; 32]) -> Option<CachedDirectEntry> {
        if let Ok(g) = self.local_entries.lock()
            && let Some(&e) = g.get(peer_ed25519)
        {
            return Some(e);
        }
        GLOBAL_DIRECT_ROUTE_CACHE.get(peer_ed25519).map(|r| *r.value())
    }

    pub fn invalidate(&self, peer_ed25519: &[u8; 32]) {
        if let Ok(mut g) = self.local_entries.lock() {
            g.remove(peer_ed25519);
        }
        GLOBAL_DIRECT_ROUTE_CACHE.remove(peer_ed25519);
    }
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
        let mut plan = Vec::with_capacity(candidates.len() + 1);
        if let Some(cached) = self.route_cache.lookup(peer_ed25519)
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
        for _ in 0..sock_cap {
            if let Ok(s) = bind_physical_udp_socket(is_v6, cfg.physical_if_index) {
                let _ = s.set_nonblocking(true);
                pool.push(s);
            }
        }
        if pool.is_empty() {
            return Err(DirectRaceError::AllDirectAndP2pCandidatesFailed);
        }

        let per_wave = cfg.probes_per_wave.clamp(1, 128);
        let waves = target_ports
            .chunks(per_wave)
            .take(cfg.max_waves.max(1));
        let mut sent_tx_ids: HashMap<(usize, SocketAddr), ([u8; 12], Instant, u16)> =
            HashMap::new();
        let mut rbuf = [0u8; 256];

        for (w_idx, port_chunk) in waves.enumerate() {
            let wave_u16 = w_idx as u16;
            for (p_idx, &port) in port_chunk.iter().enumerate() {
                if port == 0 {
                    continue;
                }
                let sock_idx = (w_idx * per_wave + p_idx) % pool.len();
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
                let mut req = [0u8; 48];
                let req_len = encode_stun_binding_request_stack(&tx_id, Some(prflx), &mut req);
                if pool[sock_idx].send_to(&req[..req_len], dst).is_ok() {
                    sent_tx_ids.insert((sock_idx, dst), (tx_id, Instant::now(), wave_u16));
                }
            }

            let wait_until = Instant::now() + Duration::from_millis(cfg.wave_spacing_ms.max(5));
            while Instant::now() < wait_until {
                for s_idx in 0..pool.len() {
                    while let Ok((n, from)) = pool[s_idx].recv_from(&mut rbuf) {
                        if let Some((expected_tx, t0, w_seq)) = sent_tx_ids.get(&(s_idx, from))
                            && let Some((_mapped, echo_opt)) =
                                parse_stun_binding_response(&rbuf[..n], expected_tx)
                        {
                            let token_ok = cfg.punch_token == 0
                                || echo_opt.is_some_and(|e| e.punch_token == cfg.punch_token);
                            if token_ok {
                                // Extract winning socket and immediately drop all losing `pool` sockets!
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
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        Err(DirectRaceError::AllDirectAndP2pCandidatesFailed)
    }
}
