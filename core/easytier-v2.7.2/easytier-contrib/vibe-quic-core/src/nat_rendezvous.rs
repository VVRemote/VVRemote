//! VSP/1 v1.2 Encrypted Control-Stream P2P Rendezvous, Physical-NIC STUN/NAT Stride Discovery,
//! Simultaneous Bidirectional `76 B` `VP01` Hole-Punching (`47999/udp` <-> Adopted Client Socket),
//! and Zero-Downtime Overlay-to-Native-UDP QUIC Path Breakout ("脱壳直连").

pub(crate) mod probes;
pub(crate) mod warm;

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use prost::Message;
use quinn::Connection;
use ring::rand::{SecureRandom, SystemRandom};

use crate::client::VibeQuicClient;
use crate::controller_route::ControllerRoute;
use crate::lan_discovery::{enumerate_local_lan_ipv4_subnets, enumerate_local_lan_ipv4s};
use crate::nat_candidates::{CandidateKind, DirectCandidate, sanitize_peer_lan_candidates};
use crate::nat_classify::{
    NatMappingBehavior, NatStunSample, classify_nat_samples, predict_stride_target_ports,
};
use crate::nat_punch::{
    DirectRaceCoordinator, PunchWaveConfig, PunchedSocketWinner, generate_ephemeral_biased_ports,
};
use crate::net_policy::{VspSyntheticFirewallPolicy, VspTraversalPolicy};
use crate::phys_dns::resolve_host_bypassing_fake_ip;
use crate::phys_net::{bind_physical_udp_socket, preflight_physical_route};
use crate::portmap_gateway::query_global_effective_wan_endpoint;
use crate::protocol::{
    FRAME_P2P_RENDEZVOUS_REQUEST, FRAME_P2P_RENDEZVOUS_RESPONSE, P2pRendezvousRequest,
    P2pRendezvousResponse, read_control_frame_raw, write_control_frame,
};
use crate::server::VibeServerState;
use crate::stun_mux::{PrflxProbePayload, encode_vsp_zero_amp_stun_request_stack};
use crate::transport::{VibeHybridUdpSocket, decode_stateless_tunnel_ula};

const PUBLIC_STUN_HOSTNAMES: [&str; 3] = [
    "stun.cloudflare.com:3478",
    "stun.miwifi.com:3478",
    "stun.qq.com:3478",
];
const STUN_DNS_CACHE_TTL: Duration = Duration::from_secs(120);
const HOST_CONE_STUN_CACHE_TTL: Duration = Duration::from_secs(45);
const STUN_SAMPLE_TIMEOUT: Duration = Duration::from_millis(200);
const RENDEZVOUS_RPC_TIMEOUT: Duration = Duration::from_millis(1_500);
const SERVER_PUNCH_WAVES: usize = 4;
const SERVER_PROBES_PER_WAVE: usize = 48;

pub(crate) static GLOBAL_BREAKOUT_COORDINATOR: LazyLock<DirectRaceCoordinator> =
    LazyLock::new(DirectRaceCoordinator::new);
static NETWORK_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static CACHED_STUN_TARGETS: LazyLock<Mutex<Option<(u64, Option<u32>, Instant, Vec<SocketAddr>)>>> =
    LazyLock::new(|| Mutex::new(None));
static CACHED_HOST_STUN_OBS: LazyLock<
    Mutex<
        Option<(
            u64,
            u64,
            SocketAddr,
            Instant,
            SocketAddr,
            NatMappingBehavior,
            i32,
        )>,
    >,
> = LazyLock::new(|| Mutex::new(None));

#[cfg(test)]
static TEST_STUN_SERVERS: LazyLock<Mutex<Option<Vec<SocketAddr>>>> =
    LazyLock::new(|| Mutex::new(None));

#[cfg(test)]
#[allow(dead_code)]
pub(crate) fn set_test_stun_servers(servers: Option<Vec<SocketAddr>>) {
    if let Ok(mut g) = TEST_STUN_SERVERS.lock() {
        *g = servers;
    }
    if let Ok(mut g) = CACHED_HOST_STUN_OBS.lock() {
        *g = None;
    }
}

#[inline]
pub(crate) fn encode_nat_behavior(b: NatMappingBehavior) -> (u32, i32) {
    match b {
        NatMappingBehavior::OpenInternet => (1, 0),
        NatMappingBehavior::EndpointIndependentCone => (2, 0),
        NatMappingBehavior::SymmetricLinearInc { stride } => (3, i32::from(stride)),
        NatMappingBehavior::SymmetricLinearDec { stride } => (4, -i32::from(stride)),
        NatMappingBehavior::SymmetricRandom => (5, 0),
        NatMappingBehavior::UdpBlocked => (0, 0),
    }
}

#[inline]
pub(crate) fn decode_nat_behavior(code: u32, signed_stride: i32) -> NatMappingBehavior {
    let abs_stride = signed_stride.unsigned_abs().clamp(1, 64) as u16;
    match code {
        1 => NatMappingBehavior::OpenInternet,
        2 => NatMappingBehavior::EndpointIndependentCone,
        3 => NatMappingBehavior::SymmetricLinearInc { stride: abs_stride },
        4 => NatMappingBehavior::SymmetricLinearDec { stride: abs_stride },
        5 => NatMappingBehavior::SymmetricRandom,
        _ => NatMappingBehavior::UdpBlocked,
    }
}

fn generate_nonzero_punch_token() -> Option<u64> {
    let mut raw = [0u8; 8];
    if SystemRandom::new().fill(&mut raw).is_ok() {
        let tok = u64::from_be_bytes(raw);
        if tok != 0 {
            return Some(tok);
        }
    }
    None
}

pub fn invalidate_observations() {
    NETWORK_GENERATION.fetch_add(1, Ordering::AcqRel);
    if let Ok(mut g) = CACHED_STUN_TARGETS.lock() {
        *g = None
    }
    if let Ok(mut g) = CACHED_HOST_STUN_OBS.lock() {
        *g = None
    }
    crate::lan_discovery::invalidate_local_lan_subnet_cache();
}

pub(crate) fn resolve_public_stun_targets(physical_if_index: Option<u32>) -> Vec<SocketAddr> {
    #[cfg(test)]
    if let Ok(g) = TEST_STUN_SERVERS.lock()
        && let Some(ref list) = *g
    {
        return list.clone();
    }
    let epoch = NETWORK_GENERATION.load(Ordering::Acquire);
    if let Ok(g) = CACHED_STUN_TARGETS.lock()
        && let Some((scope, iface, at, ref list)) = *g
        && (scope, iface) == (epoch, physical_if_index)
        && at.elapsed() < STUN_DNS_CACHE_TTL
        && !list.is_empty()
    {
        return list.clone();
    }
    let mut out = Vec::with_capacity(3);
    for host in PUBLIC_STUN_HOSTNAMES {
        if let Ok(addrs) = resolve_host_bypassing_fake_ip(host, physical_if_index)
            && let Some(v4_sa) = addrs.into_iter().find(|a| a.is_ipv4())
            && !out.contains(&v4_sa)
        {
            out.push(v4_sa);
            if out.len() >= 2 {
                break;
            }
        }
    }
    if !out.is_empty()
        && let Ok(mut g) = CACHED_STUN_TARGETS.lock()
    {
        *g = Some((epoch, physical_if_index, Instant::now(), out.clone()));
    }
    out
}

fn detect_local_global_ipv6(port: u16, physical_if_index: Option<u32>) -> Option<SocketAddr> {
    let probe_dst: SocketAddr = "[2606:4700:4700::1111]:47999".parse().ok()?;
    let local = preflight_physical_route(probe_dst, physical_if_index).ok()?;
    let IpAddr::V6(v6) = VspSyntheticFirewallPolicy::canonicalize_embedded_ip(local.ip()) else {
        return None;
    };
    let s0 = v6.segments()[0];
    if v6.is_loopback()
        || v6.is_unspecified()
        || v6.is_multicast()
        || (s0 & 0xFE00) == 0xFC00
        || (s0 & 0xFFC0) == 0xFE80
    {
        return None;
    }
    Some(SocketAddr::new(IpAddr::V6(v6), port))
}

fn gather_local_direct_endpoints_with_subnets(
    port: u16,
    physical_if_index: Option<u32>,
    subnets: &[(Ipv4Addr, u8)],
) -> Vec<SocketAddr> {
    let mut out = Vec::with_capacity(9);
    if port == 0 {
        return out;
    }
    for &(v4, _) in subnets.iter().take(8) {
        out.push(SocketAddr::new(IpAddr::V4(v4), port));
    }
    if let Some(v6_sa) = detect_local_global_ipv6(port, physical_if_index) {
        out.push(v6_sa);
    }
    out
}

pub(crate) fn gather_local_direct_endpoints(
    port: u16,
    physical_if_index: Option<u32>,
) -> Vec<SocketAddr> {
    if port == 0 {
        return Vec::new();
    }
    let subnets = enumerate_local_lan_ipv4_subnets();
    gather_local_direct_endpoints_with_subnets(port, physical_if_index, &subnets)
}

struct ClientPhysicalObservation {
    primary_socket: Option<UdpSocket>,
    aux_sockets: Vec<UdpSocket>,
    wan_addr: Option<SocketAddr>,
    extra_ports: Vec<u32>,
    behavior: NatMappingBehavior,
    direct_endpoints: Vec<String>,
}

async fn observe_client_physical_nat(
    physical_if_index: Option<u32>,
    is_mobile: bool,
) -> Result<ClientPhysicalObservation, String> {
    // Binding may entail interface discovery. DNS and local enumeration
    // stay off the two QUIC workers, while packet waits use the reactor.
    let (stun_targets, socket, direct_endpoints) = tokio::task::spawn_blocking(move || {
        let targets = resolve_public_stun_targets(physical_if_index);
        let socket = bind_physical_udp_socket(false, physical_if_index).ok();
        let port = socket
            .as_ref()
            .and_then(|s| s.local_addr().ok())
            .map_or(0, |a| a.port());
        let local = gather_local_direct_endpoints(port, physical_if_index)
            .into_iter()
            .map(|sa| sa.to_string())
            .collect();
        (targets, socket, local)
    })
    .await
    .map_err(|e| e.to_string())?;
    let (primary_socket, samples) =
        probes::observe(socket, &stun_targets, STUN_SAMPLE_TIMEOUT).await;
    let behavior = classify_nat_samples(&samples);
    let wan_addr = samples.last().map(|s| s.mapped_addr);
    let mut aux_sockets = Vec::new();
    let mut extra_ports = Vec::new();
    if wan_addr.is_some()
        && !behavior.is_cone_or_open()
        && let Some(&first) = stun_targets.first()
    {
        let extra = |slot: u64| async move {
            if is_mobile && slot >= 2 {
                return (None, Vec::new());
            }
            if slot != 0 {
                tokio::time::sleep(Duration::from_millis(
                    slot * VspTraversalPolicy::HAPPY_EYEBALLS_STAGGER_MS,
                ))
                .await;
            }
            let aux = bind_physical_udp_socket(false, physical_if_index).ok();
            probes::observe(aux, &[first], Duration::from_millis(120)).await
        };
        let (a, b, c) = tokio::join!(biased; extra(0), extra(1), extra(2));
        for (socket, observed) in [a, b, c] {
            if let Some(socket) = socket {
                if let Some(sample) = observed.first() {
                    let port = u32::from(sample.mapped_addr.port());
                    if port >= 1024 && !extra_ports.contains(&port) {
                        extra_ports.push(port);
                    }
                }
                aux_sockets.push(socket);
            }
        }
    }
    Ok(ClientPhysicalObservation {
        primary_socket,
        aux_sockets,
        wan_addr,
        extra_ports,
        behavior,
        direct_endpoints,
    })
}

async fn observe_host_47999_stun(
    hybrid_socket: &Arc<VibeHybridUdpSocket>,
) -> (Option<SocketAddr>, NatMappingBehavior, i32) {
    let os_local = hybrid_socket.os_local_addr();
    let epoch = NETWORK_GENERATION.load(Ordering::Acquire);
    let route_sig = tokio::task::spawn_blocking(crate::lan_discovery::outbound_route_signature)
        .await
        .unwrap_or(0);
    if let Ok(g) = CACHED_HOST_STUN_OBS.lock()
        && let Some((scope, cached_sig, cached_local, at, mapped, beh, stride)) = *g
        && scope == epoch
        && cached_sig == route_sig
        && cached_local == os_local
        && beh.is_cone_or_open()
        && at.elapsed() < HOST_CONE_STUN_CACHE_TTL
    {
        return (Some(mapped), beh, stride);
    }

    let (latest_mapped, behavior, signed_stride) = sample_host_mapping(hybrid_socket).await;
    if let Some(mapped) = latest_mapped
        && behavior.is_cone_or_open()
        && let Ok(mut g) = CACHED_HOST_STUN_OBS.lock()
    {
        *g = Some((
            epoch,
            route_sig,
            os_local,
            Instant::now(),
            mapped,
            behavior,
            signed_stride,
        ));
    }
    (latest_mapped, behavior, signed_stride)
}

pub(crate) async fn sample_host_mapping(
    hybrid_socket: &Arc<VibeHybridUdpSocket>,
) -> (Option<SocketAddr>, NatMappingBehavior, i32) {
    let os_local = hybrid_socket.os_local_addr();
    let stun_targets = tokio::task::spawn_blocking(|| resolve_public_stun_targets(None))
        .await
        .unwrap_or_default();
    let mut samples = Vec::with_capacity(2);
    // One timeout window for both independent observations. Keep sample
    // numbering tied to send order even when the second server replies first.
    let observe = |idx: usize| {
        let addr = stun_targets.get(idx).copied();
        async move {
            let server_addr = addr?;
            let mapped_addr = hybrid_socket
                .probe_public_stun_on_active_socket(server_addr, STUN_SAMPLE_TIMEOUT)
                .await?;
            Some(NatStunSample {
                probe_idx: idx as u16,
                local_addr: os_local,
                server_addr,
                mapped_addr,
            })
        }
    };
    let (first, second) = tokio::join!(biased; observe(0), observe(1));
    samples.extend([first, second].into_iter().flatten());
    let behavior = classify_nat_samples(&samples);
    let (_, signed_stride) = encode_nat_behavior(behavior);
    (
        samples.last().map(|s| s.mapped_addr),
        behavior,
        signed_stride,
    )
}

fn push_unique_capped(ports: &mut Vec<u16>, seen: &mut HashSet<u16>, p: u16, total_cap: usize) {
    if p >= 1024 && ports.len() < total_cap && seen.insert(p) {
        ports.push(p);
    }
}

fn build_ordered_punch_ports(
    primary_port: u16,
    extra_ports: &[u32],
    behavior: NatMappingBehavior,
    seed: u64,
    total_cap: usize,
) -> Vec<u16> {
    let mut ports = Vec::with_capacity(total_cap);
    let mut seen = HashSet::with_capacity(total_cap * 2);
    push_unique_capped(&mut ports, &mut seen, primary_port, total_cap);
    for &ep in extra_ports {
        if let Ok(p16) = u16::try_from(ep) {
            push_unique_capped(&mut ports, &mut seen, p16, total_cap);
        }
    }
    for pred in predict_stride_target_ports(primary_port, behavior, 12) {
        push_unique_capped(&mut ports, &mut seen, pred, total_cap);
    }
    if !behavior.is_cone_or_open() || ports.is_empty() {
        let hint = (primary_port >= 1024).then_some(primary_port);
        for biased in generate_ephemeral_biased_ports(hint, total_cap, seed) {
            push_unique_capped(&mut ports, &mut seen, biased, total_cap);
        }
    }
    ports
}

fn spawn_server_outbound_punch_waves(
    hybrid_socket: Arc<VibeHybridUdpSocket>,
    conn: Connection,
    punch_token: u64,
    client_wan: Option<SocketAddr>,
    client_extra_ports: Vec<u32>,
    client_behavior: NatMappingBehavior,
    direct_pinhole_targets: Vec<SocketAddr>,
) {
    tokio::spawn(async move {
        let mut req_buf = [0u8; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
        // Open return pinholes for up to 2 sanitized same-WAN / LAN client endpoints.
        for (idx, dst) in direct_pinhole_targets.into_iter().take(2).enumerate() {
            let mut tx_id = [0u8; 12];
            tx_id[0..8].copy_from_slice(&punch_token.to_be_bytes());
            tx_id[10..12].copy_from_slice(&(idx as u16).to_be_bytes());
            let len = encode_vsp_zero_amp_stun_request_stack(
                &tx_id,
                PrflxProbePayload {
                    punch_token,
                    role: 1,
                    flags: 1,
                    wave_seq: 0,
                },
                &mut req_buf,
            );
            let _ = hybrid_socket.send_raw_physical_datagram(dst, &req_buf[..len]);
        }

        let Some(wan_sa) = client_wan else {
            return;
        };
        if VspSyntheticFirewallPolicy::is_forbidden_physical_stun_ip(wan_sa.ip()) {
            return;
        }
        let max_ports = if client_behavior.is_cone_or_open() {
            (1 + client_extra_ports.len()).clamp(1, 8)
        } else {
            SERVER_PUNCH_WAVES * SERVER_PROBES_PER_WAVE
        };
        let target_ports = build_ordered_punch_ports(
            wan_sa.port(),
            &client_extra_ports,
            client_behavior,
            punch_token ^ 0x484F_5354,
            max_ports,
        );

        for (w_idx, chunk) in target_ports
            .chunks(SERVER_PROBES_PER_WAVE)
            .take(SERVER_PUNCH_WAVES)
            .enumerate()
        {
            if conn.close_reason().is_some()
                || decode_stateless_tunnel_ula(conn.remote_address()).is_none()
                    && hybrid_socket
                        .tunnel_endpoint()
                        .and_then(|t| {
                            t.resolve_virtual_ip(conn.remote_address().ip().to_canonical())
                        })
                        .is_none()
            {
                break;
            }
            for (p_idx, &port) in chunk.iter().enumerate() {
                let dst = SocketAddr::new(wan_sa.ip(), port);
                let mut tx_id = [0u8; 12];
                let tag = punch_token.wrapping_add(((w_idx as u64) << 16) | (p_idx as u64));
                tx_id[0..8].copy_from_slice(&tag.to_be_bytes());
                tx_id[8..10].copy_from_slice(&port.to_be_bytes());
                tx_id[10..12].copy_from_slice(&0x4853u16.to_be_bytes());
                let len = encode_vsp_zero_amp_stun_request_stack(
                    &tx_id,
                    PrflxProbePayload {
                        punch_token,
                        role: 1,
                        flags: 1,
                        wave_seq: w_idx as u16,
                    },
                    &mut req_buf,
                );
                let _ = hybrid_socket.send_raw_physical_datagram(dst, &req_buf[..len]);
            }
            tokio::time::sleep(Duration::from_millis(
                VspTraversalPolicy::PUNCH_WAVE_SPACING_MS,
            ))
            .await;
        }
    });
}

pub(crate) async fn handle_server_p2p_rendezvous(
    state: &Arc<VibeServerState>,
    conn: &Connection,
    req: P2pRendezvousRequest,
) -> P2pRendezvousResponse {
    // Discovery is only valid for the current authenticated video session on an
    // overlay. Presence, transfer-only and superseded connections have no grant.
    let denied = || P2pRendezvousResponse {
        accepted: false,
        ..Default::default()
    };
    let Some(active) = state.streaming_client() else {
        return denied();
    };
    let Some(pipe) = state.hybrid_socket.tunnel_endpoint() else {
        return denied();
    };
    let remote = conn.remote_address();
    if !pipe.allows_physical_breakout()
        || active.conn.stable_id() != conn.stable_id()
        || req.punch_token == 0
        || (decode_stateless_tunnel_ula(remote).is_none()
            && pipe
                .resolve_virtual_ip(remote.ip().to_canonical())
                .is_none())
    {
        return denied();
    }
    let session = active.media_session_id.load(Ordering::Acquire);
    let Some(observation) = active.preparation.lock().unwrap().claim(session) else {
        return denied();
    };

    let punch_token = req.punch_token;

    let os_local = state.hybrid_socket.os_local_addr();
    let host_port = os_local.port();
    let local_subnets: Vec<(Ipv4Addr, u8)> = enumerate_local_lan_ipv4_subnets();
    let mut direct_addrs =
        gather_local_direct_endpoints_with_subnets(host_port, None, &local_subnets);
    if os_local.ip().is_loopback() && os_local.port() != 0 && !direct_addrs.contains(&os_local) {
        direct_addrs.insert(0, os_local);
    }

    let mapped_wan = query_global_effective_wan_endpoint(host_port);
    let (host_wan_opt, host_beh, host_stride) = *observation
        .get_or_init(|| observe_host_47999_stun(&state.hybrid_socket))
        .await;
    if !state.streaming_client().is_some_and(|c| {
        Arc::ptr_eq(&c, &active) && c.media_session_id.load(Ordering::Acquire) == session
    }) || !state
        .hybrid_socket
        .tunnel_endpoint()
        .is_some_and(|p| p.allows_physical_breakout())
    {
        return denied();
    }
    state.hybrid_socket.arm_prflx_punch_token(punch_token, 1);
    let (beh_code, _) = encode_nat_behavior(host_beh);
    let effective_code = if host_wan_opt.is_some() { beh_code } else { 0 };

    let client_wan = req.client_wan_endpoint.trim().parse::<SocketAddr>().ok();
    let client_beh = decode_nat_behavior(req.client_nat_behavior, req.client_port_stride);
    let raw_client_direct: Vec<SocketAddr> = req
        .client_direct_endpoints
        .iter()
        .filter_map(|s| s.trim().parse::<SocketAddr>().ok())
        .take(6)
        .collect();
    let sanitized_client_direct: Vec<SocketAddr> = sanitize_peer_lan_candidates(
        &local_subnets,
        host_wan_opt.map(|a| a.ip()),
        client_wan.map(|a| a.ip()),
        &raw_client_direct,
    )
    .into_iter()
    .map(|c| c.addr)
    .collect();

    spawn_server_outbound_punch_waves(
        state.hybrid_socket.clone(),
        conn.clone(),
        punch_token,
        client_wan,
        req.client_extra_ports,
        client_beh,
        sanitized_client_direct,
    );

    P2pRendezvousResponse {
        accepted: true,
        punch_token,
        host_wan_endpoint: host_wan_opt.map_or_else(String::new, |a| a.to_string()),
        host_mapped_wan_endpoint: mapped_wan.map_or_else(String::new, |a| a.to_string()),
        host_direct_endpoints: direct_addrs.into_iter().map(|a| a.to_string()).collect(),
        host_nat_behavior: effective_code,
        host_port_stride: if host_wan_opt.is_some() {
            host_stride
        } else {
            0
        },
    }
}

impl VibeQuicClient {
    /// Returns `true` when the active QUIC destination traverses an `InProcessTunnelEndpoint`
    /// (`fd56:5350:0100:...` ULA or EasyTier virtual IP) without an active physical route override.
    pub fn is_currently_overlay_routed(&self) -> bool {
        if self.via_socks5 || self.connection.close_reason().is_some() {
            return false;
        }
        let eff = self.effective_server_addr();
        if decode_stateless_tunnel_ula(eff).is_some() {
            return true;
        }
        self.hybrid_socket
            .tunnel_endpoint()
            .and_then(|t| t.resolve_virtual_ip(eff.ip().to_canonical()))
            .is_some()
    }

    /// Attempt native UDP only while the negotiated stream is using a relay.
    /// A working EasyTier direct route is already a successful path.
    pub fn spawn_overlay_physical_breakout_if_needed(&self) {
        if !self.dual_path_race.allows_breakout()
            || !crate::transport_ula::default_client_tunnel()
                .is_some_and(|pipe| pipe.allows_physical_breakout())
            || !self.is_currently_overlay_routed()
            || !self.dual_path_race.allow_background_breakout_now()
        {
            return;
        }
        if self
            .breakout_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        self.dual_path_race
            .start_attempt(ClientBreakoutHandle::from_client(self));
    }

    /// Executes the full out-of-band `FRAME_P2P_RENDEZVOUS` signaling exchange, Direct/LAN
    /// zero-punch candidate check, simultaneous bidirectional `76 B` `VP01` wave hole-punching,
    /// and seamless zero-downtime QUIC socket adoption & migration off the overlay tunnel.
    pub async fn attempt_physical_p2p_breakout(&self) -> Result<Option<SocketAddr>, String> {
        self.attempt_physical_p2p_breakout_ex(cfg!(test), false)
            .await
    }

    pub(crate) async fn attempt_physical_p2p_breakout_ex(
        &self,
        allow_loopback_direct: bool,
        force_wave_punch: bool,
    ) -> Result<Option<SocketAddr>, String> {
        if !self.dual_path_race.allows_breakout() || !self.is_currently_overlay_routed() {
            return Ok(None);
        }
        if self
            .breakout_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Ok(None);
        }
        struct ResetFlag<'a>(&'a AtomicBool);
        impl Drop for ResetFlag<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let _reset = ResetFlag(&self.breakout_in_flight);
        let handle = ClientBreakoutHandle::from_client(self);
        handle
            .run_breakout_inner(allow_loopback_direct, force_wave_punch)
            .await
    }
}

#[derive(Clone)]
pub(crate) struct ClientBreakoutHandle {
    pub endpoint: quinn::Endpoint,
    pub hybrid_socket: Arc<VibeHybridUdpSocket>,
    pub logical_server_addr: SocketAddr,
    pub connection: Connection,
    pub pinned_server_ed25519: [u8; 32],
    pub pacing_handle: Arc<crate::congestion::SharedGccPacingHandle>,
    pub reassembler: Arc<Mutex<crate::reassembler::VideoFrameReassembler>>,
    pub rx_wakeup_notify: Arc<tokio::sync::Notify>,
    pub tw_arrival_tracker: Arc<Mutex<crate::tw_arrival_tracker::TwSeqArrivalTracker>>,
    pub e2e_analyzer: Arc<Mutex<crate::observability::E2eBottleneckAnalyzer>>,
    pub last_path_generation: Arc<std::sync::atomic::AtomicU64>,
    pub handover_gen: Arc<std::sync::atomic::AtomicU64>,
    pub initial_generation: u64,
    pub warm_token: Option<u64>,
    pub tunnel_server_peer_id: u32,
    pub last_network_hint: u64,
    pub breakout_in_flight: Arc<AtomicBool>,
}

pub(crate) fn route_hint_scope(physical_if_index: Option<u32>, hint: u64) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut ips = enumerate_local_lan_ipv4s();
    ips.sort_unstable();
    let mut scope = std::hash::DefaultHasher::new();
    (physical_if_index, hint, ips).hash(&mut scope);
    scope.finish().max(1)
}

impl ClientBreakoutHandle {
    pub(crate) fn from_client(c: &VibeQuicClient) -> Self {
        Self {
            endpoint: c.endpoint.clone(),
            hybrid_socket: c.hybrid_socket.clone(),
            logical_server_addr: c.logical_server_addr,
            connection: c.connection.clone(),
            pinned_server_ed25519: c.pinned_server_ed25519,
            pacing_handle: c.pacing_handle.clone(),
            reassembler: c.reassembler.clone(),
            rx_wakeup_notify: c.rx_wakeup_notify.clone(),
            tw_arrival_tracker: c.tw_arrival_tracker.clone(),
            e2e_analyzer: c.e2e_analyzer.clone(),
            last_path_generation: c.last_path_generation.clone(),
            handover_gen: c.handover_gen.clone(),
            initial_generation: c.handover_gen.load(Ordering::Acquire),
            warm_token: c.dual_path_race.warm_token(),
            tunnel_server_peer_id: c.tunnel_server_peer_id(),
            last_network_hint: c.last_network_hint.load(Ordering::Acquire),
            breakout_in_flight: c.breakout_in_flight.clone(),
        }
    }

    // A network change while STUN or the control RPC was in flight invalidates
    // the observed mapping. Never install it on the replacement route.
    fn path_is_current(&self) -> bool {
        self.connection.close_reason().is_none()
            && self.handover_gen.load(Ordering::Acquire) == self.initial_generation
            && self
                .hybrid_socket
                .needs_physical_upgrade(self.tunnel_server_peer_id)
            && self.hybrid_socket.active_client_physical_peer().is_none()
    }

    async fn exchange_rendezvous_rpc(
        &self,
        req: &P2pRendezvousRequest,
    ) -> Result<P2pRendezvousResponse, String> {
        tokio::time::timeout(RENDEZVOUS_RPC_TIMEOUT, async {
            let (mut send, mut recv) =
                self.connection.open_bi().await.map_err(|e| e.to_string())?;
            write_control_frame(&mut send, FRAME_P2P_RENDEZVOUS_REQUEST, req).await?;
            let _ = send.finish();
            let (ft, raw) = read_control_frame_raw(&mut recv).await?;
            if ft != FRAME_P2P_RENDEZVOUS_RESPONSE {
                return Err(format!("unexpected P2P rendezvous response frame {}", ft));
            }
            P2pRendezvousResponse::decode(raw).map_err(|e| e.to_string())
        })
        .await
        .map_err(|_| "P2P rendezvous RPC timed out".to_string())?
    }

    pub(crate) async fn run_breakout_inner(
        &self,
        allow_loopback_direct: bool,
        force_wave_punch: bool,
    ) -> Result<Option<SocketAddr>, String> {
        if !self.path_is_current() {
            return Ok(None);
        }
        let route = ControllerRoute::current().unwrap_or(ControllerRoute::System);
        if matches!(route, ControllerRoute::Socks5 { .. }) {
            return Ok(None);
        }
        let physical_if_index = match route {
            ControllerRoute::Direct { interface_index } => Some(interface_index),
            _ => None,
        };
        let is_mobile = cfg!(any(target_os = "android", target_os = "ios"))
            || (self.last_network_hint
                & crate::net_policy::VspMigrationPolicy::NETWORK_HINT_CELLULAR_OR_METERED)
                != 0;
        let hint = self.last_network_hint;
        let network =
            tokio::task::spawn_blocking(move || route_hint_scope(physical_if_index, hint))
                .await
                .map_err(|e| e.to_string())?;
        if !self.path_is_current() {
            return Ok(None);
        }

        // A short interruption often leaves the old NAT mapping intact. Prove
        // reachability on the current socket before doing any public discovery.
        let cache = &GLOBAL_BREAKOUT_COORDINATOR.route_cache;
        if !force_wave_punch
            && let Some(token) = self.warm_token
            && let Some(probed) = cache.probe_snapshot(&self.pinned_server_ed25519, network)
            && (allow_loopback_direct || !probed.entry.winning_addr.ip().is_loopback())
        {
            let h = probed.entry;
            let budget = Duration::from_micros(h.rtt_us.saturating_mul(3).clamp(40_000, 140_000));
            let started = Instant::now();
            if self
                .hybrid_socket
                .verify_recent_peer(h.winning_addr, token, budget)
                .await
            {
                if !self.path_is_current() {
                    return Ok(None);
                }
                self.activate(None, h.winning_addr).await?;
                self.cache_path(
                    DirectCandidate {
                        addr: h.winning_addr,
                        kind: h.kind,
                        route_cost: 1,
                        probe_budget_ms: budget.as_millis() as u64,
                    },
                    started.elapsed().as_micros() as u64,
                    network,
                );
                return Ok(Some(h.winning_addr));
            }
            cache.discard_failed_probe(&self.pinned_server_ed25519, probed);
        }
        if !self.path_is_current() {
            return Ok(None);
        }
        let Some(punch_token) = generate_nonzero_punch_token() else {
            return Ok(None);
        };
        let lan_only_upgrade = !force_wave_punch
            && self
                .hybrid_socket
                .peer_is_same_lan_overlay(self.tunnel_server_peer_id);

        let obs = if lan_only_upgrade {
            let (socket, direct_endpoints) = tokio::task::spawn_blocking(move || {
                let socket = bind_physical_udp_socket(false, physical_if_index).ok();
                let port = socket
                    .as_ref()
                    .and_then(|s| s.local_addr().ok())
                    .map_or(0, |a| a.port());
                let local = gather_local_direct_endpoints(port, physical_if_index)
                    .into_iter()
                    .map(|sa| sa.to_string())
                    .collect();
                (socket, local)
            })
            .await
            .map_err(|e| e.to_string())?;
            ClientPhysicalObservation {
                primary_socket: socket,
                aux_sockets: Vec::new(),
                wan_addr: None,
                extra_ports: Vec::new(),
                behavior: NatMappingBehavior::UdpBlocked,
                direct_endpoints,
            }
        } else {
            observe_client_physical_nat(physical_if_index, is_mobile).await?
        };

        let (cli_beh_code, cli_stride) = encode_nat_behavior(obs.behavior);
        let req = P2pRendezvousRequest {
            punch_token,
            client_wan_endpoint: obs.wan_addr.map_or_else(String::new, |a| a.to_string()),
            client_extra_ports: obs.extra_ports,
            client_nat_behavior: if obs.wan_addr.is_some() {
                cli_beh_code
            } else {
                0
            },
            client_port_stride: if obs.wan_addr.is_some() {
                cli_stride
            } else {
                0
            },
            client_direct_endpoints: obs.direct_endpoints,
            client_is_mobile: is_mobile,
        };

        if !self.path_is_current() {
            return Ok(None);
        }
        let resp = self.exchange_rendezvous_rpc(&req).await?;
        if !resp.accepted || resp.punch_token != punch_token || !self.path_is_current() {
            return Ok(None);
        }
        let active_token = resp.punch_token;
        self.hybrid_socket.arm_prflx_punch_token(active_token, 0);

        let host_wan = resp.host_wan_endpoint.trim().parse::<SocketAddr>().ok();
        let host_mapped_wan = resp
            .host_mapped_wan_endpoint
            .trim()
            .parse::<SocketAddr>()
            .ok();
        let host_beh = decode_nat_behavior(resp.host_nat_behavior, resp.host_port_stride);

        let mut raw_direct: Vec<SocketAddr> = resp
            .host_direct_endpoints
            .iter()
            .take(6)
            .filter_map(|s| s.trim().parse::<SocketAddr>().ok())
            .collect();
        if let Some(underlay_ip) = self
            .hybrid_socket
            .tunnel_endpoint()
            .and_then(|t| t.peer_underlay_lan_ipv4(self.tunnel_server_peer_id))
        {
            let host_quic_port = raw_direct.first().map_or(47999, |sa| sa.port());
            let underlay_sa = SocketAddr::new(IpAddr::V4(underlay_ip), host_quic_port);
            if !raw_direct.contains(&underlay_sa) {
                raw_direct.insert(0, underlay_sa);
            }
        }
        if !lan_only_upgrade {
            if let Some(mapped) = host_mapped_wan
                && !raw_direct.contains(&mapped)
            {
                raw_direct.push(mapped);
            }
            if let Some(wan_sa) = host_wan
                && host_beh.is_cone_or_open()
                && !raw_direct.contains(&wan_sa)
            {
                raw_direct.push(wan_sa);
            }
        }

        let local_subnets: Vec<(Ipv4Addr, u8)> = enumerate_local_lan_ipv4_subnets();
        let mut sanitized = sanitize_peer_lan_candidates(
            &local_subnets,
            obs.wan_addr.map(|a| a.ip()),
            host_wan.map(|a| a.ip()),
            &raw_direct,
        );
        if allow_loopback_direct {
            for &sa in &raw_direct {
                if sa.ip().is_loopback()
                    && sa.port() != 0
                    && !sanitized.iter().any(|c| c.addr == sa)
                {
                    sanitized.insert(
                        0,
                        DirectCandidate {
                            addr: sa,
                            kind: CandidateKind::LanDirect,
                            route_cost: 0,
                            probe_budget_ms: 120,
                        },
                    );
                }
            }
        }
        let race_plan = GLOBAL_BREAKOUT_COORDINATOR.build_zero_relay_race_plan_on_network(
            &self.pinned_server_ed25519,
            network,
            &sanitized,
        );

        let mut primary_sock = obs.primary_socket;
        let mut aux_socks = obs.aux_sockets;
        let mut winner_opt: Option<(PunchedSocketWinner, DirectCandidate)> = None;

        if !force_wave_punch && !race_plan.is_empty() {
            let (direct_hit, returned_s0) = probes::direct(
                &race_plan,
                primary_sock.take(),
                physical_if_index,
                active_token,
            )
            .await;
            if !self.path_is_current() {
                return Ok(None);
            }
            primary_sock = returned_s0;
            winner_opt = direct_hit;
        }

        // Phase 2: Simultaneous Bidirectional `76 B` `VP01` Wave Hole-Punching
        if winner_opt.is_none()
            && !lan_only_upgrade
            && let Some(wan_sa) = host_wan
            && (!wan_sa.ip().is_loopback() || allow_loopback_direct)
        {
            let mut extra = Vec::new();
            if let Some(mapped) = host_mapped_wan
                && mapped.ip() == wan_sa.ip()
            {
                extra.push(u32::from(mapped.port()));
            }
            let total_probes = if is_mobile { 128 } else { 256 };
            let target_ports = build_ordered_punch_ports(
                wan_sa.port(),
                &extra,
                host_beh,
                active_token ^ 0x434C_4E54,
                total_probes,
            );
            let mut prebound = Vec::with_capacity(1 + aux_socks.len());
            if let Some(s0) = primary_sock.take() {
                prebound.push(s0);
            }
            prebound.append(&mut aux_socks);
            let mut cfg = PunchWaveConfig::for_platform(is_mobile, active_token);
            cfg.physical_if_index = physical_if_index;
            let remote_ip = wan_sa.ip();
            if let Ok(Ok(punched)) = tokio::task::spawn_blocking(move || {
                GLOBAL_BREAKOUT_COORDINATOR.execute_paced_hole_punch_with_sockets_sync(
                    remote_ip,
                    &target_ports,
                    cfg,
                    prebound,
                )
            })
            .await
            {
                let cand = DirectCandidate {
                    addr: punched.remote_addr,
                    kind: CandidateKind::P2pHolePunch,
                    route_cost: 1,
                    probe_budget_ms: VspTraversalPolicy::DIRECT_RACE_DEFAULT_TIMEOUT_MS,
                };
                winner_opt = Some((punched, cand));
            }
        }

        let Some((winner, winning_cand)) = winner_opt else {
            return Ok(None);
        };
        if !self.path_is_current() {
            return Ok(None);
        }

        self.activate(Some(winner.socket), winner.remote_addr)
            .await?;
        self.cache_path(winning_cand, winner.rtt_us, network);
        Ok(Some(winner.remote_addr))
    }

    pub(crate) fn cache_path(&self, candidate: DirectCandidate, rtt: u64, network: u64) {
        // The control-stream notice is asynchronous. Recheck ownership after
        // it completes, while serialized with all other route transitions.
        let _transition = self.hybrid_socket.route_change.lock().unwrap();
        if self.handover_gen.load(Ordering::Acquire) != self.initial_generation.wrapping_add(1)
            || self.connection.close_reason().is_some()
            || self
                .hybrid_socket
                .active_client_physical_peer()
                .is_none_or(|active| {
                    active.ip().to_canonical() != candidate.addr.ip().to_canonical()
                        || active.port() != candidate.addr.port()
                })
        {
            return;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.as_millis() as u64);
        GLOBAL_BREAKOUT_COORDINATOR.route_cache.remember(
            self.pinned_server_ed25519,
            candidate,
            rtt,
            now,
            network,
        );
    }

    async fn activate(&self, socket: Option<UdpSocket>, addr: SocketAddr) -> Result<(), String> {
        crate::client_handover::migrate_handles_with_adopted_socket(
            &self.endpoint,
            &self.hybrid_socket,
            self.logical_server_addr,
            &self.connection,
            &self.pacing_handle,
            Some(&self.reassembler),
            Some(&self.rx_wakeup_notify),
            &self.tw_arrival_tracker,
            &self.e2e_analyzer,
            &self.last_path_generation,
            &self.handover_gen,
            self.tunnel_server_peer_id,
            self.last_network_hint,
            socket,
            addr,
            crate::client_handover::SocketAdoption::Breakout(self.initial_generation),
        )
        .await
    }
}
