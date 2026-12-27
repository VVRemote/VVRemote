//! Peer topology snapshot & 64-byte lock-free 8-slot `AtomicPeerLinkCache` (`PERF-R3-03`) packing
//! `(occupied, PunchedP2p/MeteredRelay, 30-bit rtt_us, 32-bit peer_id)` into a single `AtomicU64`.

use crate::bootstrap_retry::{BootstrapRetry, SeedConn};
use crate::pipe_scheduler::{DualPriorityCoDelQueue, InboundVspQueue};
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use easytier::{
    common::{
        config::PeerConfig,
        global_ctx::{EventBusSubscriber, GlobalCtxEvent},
    },
    instance::factory::NativeCoreInstance,
    proto::common::NatType,
};
use easytier_core::peers::peer_manager::PeerManagerCore as PeerManager;
use serde::{Deserialize, Serialize};
use url::Url;
use vibe_quic_core::transport_ula::encode_stateless_tunnel_ula;

use crate::android_diagnostics::{
    DIAG_LEVEL_INFO, DIAG_LEVEL_WARN, DIAGNOSTIC_RING, SecretRedactor,
};

const TOPOLOGY_REFRESH_INTERVAL: Duration = Duration::from_millis(250);
const ATOMIC_LINK_SLOTS: usize = 8;
const RTT_30BIT_MAX_US: u64 = 0x3FFF_FFFF;

pub(crate) fn push_pipe_diag(
    lvl: std::ffi::c_int,
    lvl_s: &str,
    code: i32,
    name: &str,
    tag: &str,
    inst: &str,
    msg: &str,
) {
    DIAGNOSTIC_RING.push(lvl, lvl_s, "raw_pipe", code, name, tag, inst, msg);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RawPeerLinkKind {
    PunchedP2p,
    MeteredRelay,
}

/// Routing evidence for the UI. The media gate separately decides whether a
/// path qualifies for unmetered UDP video.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PeerRoute {
    Direct,
    Relay,
    #[default]
    Unknown,
}

fn display_route(connected: bool, hops: Option<i32>) -> PeerRoute {
    match hops {
        Some(n) if n >= 2 => PeerRoute::Relay,
        Some(1) if connected => PeerRoute::Direct,
        _ => PeerRoute::Unknown,
    }
}

#[test]
fn route_role_is_not_inferred_from_a_missing_udp_sample() {
    assert_eq!(display_route(false, None), PeerRoute::Unknown);
    assert_eq!(display_route(true, None), PeerRoute::Unknown);
    assert_eq!(display_route(true, Some(0)), PeerRoute::Unknown);
    assert_eq!(display_route(true, Some(1)), PeerRoute::Direct);
    assert_eq!(display_route(false, Some(2)), PeerRoute::Relay);
    assert_eq!(display_route(true, Some(3)), PeerRoute::Relay);
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawPeerPathSnapshot {
    pub peer_id: u32,
    pub hostname: String,
    #[serde(default)]
    pub virtual_ipv4: String,
    #[serde(default)]
    pub ula_endpoint: String,
    pub link_kind: RawPeerLinkKind,
    #[serde(default)]
    pub route_kind: PeerRoute,
    #[serde(default)]
    pub cost: u8,
    #[serde(default)]
    pub overlay_cost: Option<u32>,
    pub rtt_us: Option<u64>,
    #[serde(default)]
    pub tunnel_proto: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub underlay_lan_ipv4: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RawPipeStatusReport {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_rendezvous: Option<vibe_quic_core::peer_rendezvous::Startup>,
    pub handle: u64,
    pub instance_name: String,
    pub hostname: String,
    pub network_name: String,
    pub my_peer_id: u32,
    pub listen_port: u16,
    pub running: bool,
    #[serde(default)]
    pub bootstrap_connected: bool,
    #[serde(default)]
    pub connected_server_count: usize,
    #[serde(default)]
    pub bootstrap_rtt_us: u64,
    #[serde(default)]
    pub server_rtt_us: HashMap<String, u64>,
    #[serde(default)]
    pub route_sync_pending: bool,
    #[serde(default)]
    pub route_sync_stalled: bool,
    #[serde(default)]
    pub route_retry_managed: bool,
    #[serde(default)]
    pub local_virtual_ipv4: String,
    #[serde(default)]
    pub stun_nat_type: String,
    #[serde(default)]
    pub error_msg: String,
    pub strict_p2p_only: bool,
    pub tx_frames: u64,
    pub rx_frames: u64,
    pub tx_dropped: u64,
    pub rx_dropped: u64,
    pub reachable_peers: Vec<RawPeerPathSnapshot>,
}

#[derive(Default)]
pub(crate) struct TopologyCache {
    pub pending_seeds: Vec<SeedConn>,
    pub route_sync_stalled: bool,
    pub by_peer: HashMap<u32, RawPeerPathSnapshot>,
    pub ip_to_peer: HashMap<IpAddr, u32>,
    pub ordered: Vec<RawPeerPathSnapshot>,
    pub local_virtual_ipv4: String,
    pub stun_nat_type: String,
    pub bootstrap_connected: bool,
    pub connected_server_count: usize,
    pub bootstrap_rtt_us: u64,
    pub server_rtt_us: HashMap<String, u64>,
    pub route_sync_pending: bool,
}

// Direct, UDP and TCP connectors share this notification. Trigger once on a
// newly usable relay route, not for each metric sample or outgoing packet.
fn needs_direct_attempt(previous: &TopologyCache, next: &TopologyCache) -> bool {
    next.ordered.iter().any(|peer| {
        peer.route_kind == PeerRoute::Relay
            && (previous.stun_nat_type != next.stun_nat_type
                || previous
                    .by_peer
                    .get(&peer.peer_id)
                    .is_none_or(|old| old.route_kind != PeerRoute::Relay))
    })
}

#[test]
fn direct_wake_is_edge_triggered_and_does_not_follow_rtt_noise() {
    let table = |kind: PeerRoute, latency: u64| {
        let peer = RawPeerPathSnapshot {
            peer_id: 24,
            hostname: String::new(),
            virtual_ipv4: String::new(),
            ula_endpoint: String::new(),
            route_kind: kind,
            link_kind: RawPeerLinkKind::MeteredRelay,
            cost: 2,
            overlay_cost: Some(2),
            rtt_us: Some(latency),
            tunnel_proto: String::new(),
            underlay_lan_ipv4: String::new(),
        };
        TopologyCache {
            by_peer: HashMap::from([(24, peer.clone())]),
            ordered: vec![peer],
            stun_nat_type: "Symmetric".into(),
            ..Default::default()
        }
    };
    let empty = TopologyCache::default();
    let relay = table(PeerRoute::Relay, 500_000);
    let direct = table(PeerRoute::Direct, 8000);
    let mut updated = table(PeerRoute::Relay, 530_000);
    assert!(!needs_direct_attempt(&empty, &empty));
    assert!(!needs_direct_attempt(&empty, &direct));
    assert!(needs_direct_attempt(&empty, &relay));
    assert!(!needs_direct_attempt(&relay, &updated));
    assert!(!needs_direct_attempt(&relay, &direct));
    assert!(needs_direct_attempt(&direct, &relay));
    updated.stun_nat_type = "Restricted".into();
    assert!(needs_direct_attempt(&relay, &updated));
}

pub fn synthetic_mesh_ipv4_for_peer(peer_id: u32) -> Ipv4Addr {
    let mixed = peer_id ^ (peer_id >> 16);
    let b2 = ((mixed >> 8) & 0xFF) as u8;
    let b3 = ((mixed & 0xFF) as u8).clamp(1, 254);
    Ipv4Addr::new(10, 144, b2, b3)
}

fn format_nat_type_label(raw_code: i32) -> String {
    match NatType::try_from(raw_code) {
        Ok(NatType::OpenInternet) => "OpenInternet".into(),
        Ok(NatType::NoPat) => "NoPAT".into(),
        Ok(NatType::FullCone) => "FullCone".into(),
        Ok(NatType::Restricted) => "Restricted".into(),
        Ok(NatType::PortRestricted) => "PortRestricted".into(),
        Ok(NatType::Symmetric) => "Symmetric".into(),
        Ok(NatType::SymUdpFirewall) => "SymUdpFirewall".into(),
        Ok(NatType::SymmetricEasyInc) => "SymmetricEasyInc".into(),
        Ok(NatType::SymmetricEasyDec) => "SymmetricEasyDec".into(),
        _ => String::new(),
    }
}

/// 64-byte cache-line-aligned lock-free atomic snapshot for `<= 8` active streaming peers (`PERF-R3-03`):
/// - `bit 63`: occupied (`1`)
/// - `bit 62`: `1` (`PunchedP2p`) / `0` (`MeteredRelay`)
/// - `bits [61:32]`: 30-bit `rtt_us` (`0` = `None`, `1..=0x3FFF_FFFF` us)
/// - `bits [31:0]`: `peer_id`
#[repr(align(64))]
pub struct AtomicPeerLinkCache {
    slots: [AtomicU64; ATOMIC_LINK_SLOTS],
    /// SeqLock state word (`(gen << 2) | (overflow << 1) | writing`):
    /// eliminates ABA slot-shift false misses when a writer starts AND completes `refresh_from`
    /// while a reader is preempted mid-scan between `slots[i]` and `slots[i + 1]`.
    seq_and_flags: AtomicU64,
}

impl Default for AtomicPeerLinkCache {
    fn default() -> Self {
        Self::new()
    }
}

impl AtomicPeerLinkCache {
    pub const fn new() -> Self {
        Self {
            slots: [const { AtomicU64::new(0) }; ATOMIC_LINK_SLOTS],
            seq_and_flags: AtomicU64::new(0),
        }
    }

    #[inline]
    fn pack(peer_id: u32, kind: RawPeerLinkKind, rtt_us: Option<u64>) -> u64 {
        let p2p_bit = u64::from(kind == RawPeerLinkKind::PunchedP2p) << 62;
        let rtt30 = rtt_us.map_or(0u64, |us| us.clamp(1, RTT_30BIT_MAX_US)) << 32;
        (1u64 << 63) | p2p_bit | rtt30 | u64::from(peer_id)
    }

    fn write_entries_seqlock<F>(&self, total_len: usize, mut entry_at: F)
    where
        F: FnMut(usize) -> u64,
    {
        let prev = self.seq_and_flags.load(Ordering::Relaxed);
        let next_gen = (prev >> 2).wrapping_add(1);
        self.seq_and_flags
            .store((next_gen << 2) | (prev & 2) | 1, Ordering::Release);
        std::sync::atomic::fence(Ordering::AcqRel);
        for (i, slot) in self.slots.iter().enumerate() {
            slot.store(entry_at(i), Ordering::Release);
        }
        let ovf_bit = if total_len > ATOMIC_LINK_SLOTS { 2 } else { 0 };
        self.seq_and_flags
            .store((next_gen << 2) | ovf_bit, Ordering::Release);
    }

    pub(crate) fn refresh_from(&self, topo: &TopologyCache) {
        self.write_entries_seqlock(topo.ordered.len(), |i| {
            topo.ordered.get(i).map_or(0, |snap| {
                Self::pack(snap.peer_id, snap.link_kind, snap.rtt_us)
            })
        });
    }

    pub fn store_test_entries(&self, entries: &[(u32, RawPeerLinkKind)]) {
        self.write_entries_seqlock(entries.len(), |i| {
            entries
                .get(i)
                .map_or(0, |&(pid, kind)| Self::pack(pid, kind, None))
        });
    }

    pub fn store_test_entries_with_rtt(&self, entries: &[(u32, RawPeerLinkKind, Option<u64>)]) {
        self.write_entries_seqlock(entries.len(), |i| {
            entries
                .get(i)
                .map_or(0, |&(pid, kind, rtt)| Self::pack(pid, kind, rtt))
        });
    }

    /// Lock-free SeqLock O(1) lookup returning `(Some((link_kind, rtt_us)), false)` on hit,
    /// or `(None, need_slow_fallback)` on miss (`PERF-R3-03` & `[R6-D7]` ABA-proof SeqLock).
    #[inline]
    pub fn lookup_fast_with_rtt(
        &self,
        peer_id: u32,
    ) -> (Option<(RawPeerLinkKind, Option<u64>)>, bool) {
        for _attempt in 0..3 {
            let s1 = self.seq_and_flags.load(Ordering::Acquire);
            for slot in &self.slots {
                let v = slot.load(Ordering::Acquire);
                if (v >> 63) == 0 {
                    continue;
                }
                if (v as u32) == peer_id {
                    let kind = if ((v >> 62) & 1) != 0 {
                        RawPeerLinkKind::PunchedP2p
                    } else {
                        RawPeerLinkKind::MeteredRelay
                    };
                    let rtt_raw = (v >> 32) & RTT_30BIT_MAX_US;
                    let rtt_opt = (rtt_raw != 0).then_some(rtt_raw);
                    return (Some((kind, rtt_opt)), false);
                }
            }
            std::sync::atomic::fence(Ordering::Acquire);
            let s2 = self.seq_and_flags.load(Ordering::Acquire);
            if (s1 & 1) == 0 && s1 == s2 {
                return (None, (s2 & 2) != 0);
            }
        }
        (None, true)
    }

    #[inline]
    pub fn lookup_fast(&self, peer_id: u32) -> (Option<RawPeerLinkKind>, bool) {
        let (hit, ovf) = self.lookup_fast_with_rtt(peer_id);
        (hit.map(|(k, _)| k), ovf)
    }
}

fn is_direct_udp_tunnel(tunnel_type: &str, remote_url: Option<&str>) -> bool {
    tunnel_type.eq_ignore_ascii_case("udp")
        || remote_url
            .and_then(|r| Url::parse(r).ok())
            .is_some_and(|u| u.scheme().eq_ignore_ascii_case("udp"))
}

pub(crate) async fn build_topology_snapshot(
    peer_manager: &PeerManager,
    configured: &[PeerConfig],
    has_bootstrap_peers: bool,
) -> TopologyCache {
    let my_peer_id = peer_manager.my_peer_id();
    let local_vip = synthetic_mesh_ipv4_for_peer(my_peer_id);
    let stun_nat_type = format_nat_type_label(peer_manager.udp_nat_type());
    let routes = peer_manager.list_route_snapshots().await;
    let peer_map = peer_manager.get_peer_map();
    let foreign_peer_map = peer_manager.get_foreign_network_client().get_peer_map();
    let direct_peers = peer_map.list_peers();
    let foreign_public: HashSet<u32> = peer_manager
        .get_foreign_network_client()
        .list_public_peers()
        .await
        .into_iter()
        .collect();

    let mut server_rtt_us = HashMap::new();
    let mut record_seed = |uri: Option<&str>, sample: Option<u64>| {
        let Some(url) = uri.and_then(|s| {
            configured
                .iter()
                .find(|p| p.uri.as_str() == s)
                .map(|p| &p.uri)
        }) else {
            return;
        };
        // Status is visible via local IPC. Never echo credentials or query strings.
        if !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return;
        }
        let key = crate::pipe_config::status_key(url.as_str());
        let us = sample.unwrap_or(0);
        server_rtt_us
            .entry(key)
            .and_modify(|prev: &mut u64| {
                if *prev == 0 || (us != 0 && us < *prev) {
                    *prev = us;
                }
            })
            .or_insert(us);
    };
    let mut connected_server_count = foreign_public.len();
    let mut bootstrap_rtt_us = None::<u64>;
    for &fpid in &foreign_public {
        if let Some(fconns) = foreign_peer_map.list_peer_conns(fpid).await {
            for fc in fconns.into_iter().filter(|c| !c.is_closed) {
                if fc.is_client {
                    record_seed(
                        fc.tunnel
                            .as_ref()
                            .and_then(|t| t.remote_addr.as_ref())
                            .map(|a| a.url.as_str()),
                        fc.stats.as_ref().map(|s| s.latency_us),
                    );
                }
                if let Some(us) = fc.stats.as_ref().map(|s| s.latency_us).filter(|&u| u > 0) {
                    bootstrap_rtt_us = Some(bootstrap_rtt_us.map_or(us, |cur| cur.min(us)));
                }
            }
        }
    }
    let mut pending_bootstrap = false;
    let mut synchronized_bootstrap = false;
    let mut pending_seeds = Vec::new();

    let mut route_map = HashMap::with_capacity(routes.len());
    let mut candidate_ids = Vec::with_capacity(routes.len() + direct_peers.len());
    let mut seen = HashSet::with_capacity(routes.len() + direct_peers.len());
    let mut excluded_public = HashSet::new();

    for r in routes {
        if r.peer_id != 0 && r.peer_id != my_peer_id {
            if foreign_public.contains(&r.peer_id)
                || r.feature_flag.is_some_and(|f| f.is_public_server)
                || r.hostname.starts_with("PublicServer")
            {
                excluded_public.insert(r.peer_id);
                if !foreign_public.contains(&r.peer_id) && direct_peers.contains(&r.peer_id) {
                    connected_server_count += 1;
                }
                continue;
            }
            if seen.insert(r.peer_id) {
                candidate_ids.push(r.peer_id);
            }
            route_map.insert(r.peer_id, r);
        }
    }
    for &epid in &excluded_public {
        if !foreign_public.contains(&epid)
            && let Some(econns) = peer_map.list_peer_conns(epid).await
        {
            for ec in econns.into_iter().filter(|c| !c.is_closed) {
                let remote = ec
                    .tunnel
                    .as_ref()
                    .and_then(|t| t.remote_addr.as_ref())
                    .map(|a| a.url.as_str());
                let rtt = ec.stats.as_ref().map(|s| s.latency_us).filter(|&u| u > 0);
                if ec.is_client && configured.iter().any(|p| Some(p.uri.as_str()) == remote) {
                    record_seed(remote, rtt);
                    if let Some(us) = rtt {
                        bootstrap_rtt_us = Some(bootstrap_rtt_us.map_or(us, |cur| cur.min(us)));
                    }
                }
            }
        }
    }

    for pid in direct_peers {
        if pid != 0
            && pid != my_peer_id
            && !foreign_public.contains(&pid)
            && !excluded_public.contains(&pid)
            && seen.insert(pid)
        {
            candidate_ids.push(pid);
        }
    }
    candidate_ids.sort_unstable();

    let mut by_peer = HashMap::with_capacity(candidate_ids.len());
    let mut ip_to_peer = HashMap::with_capacity(candidate_ids.len() * 2);
    let mut used_v4 = HashSet::with_capacity(candidate_ids.len() + 1);
    used_v4.insert(local_vip);
    let mut ordered = Vec::with_capacity(candidate_ids.len());

    for peer_id in candidate_ids {
        let route_opt = route_map.get(&peer_id);
        let mut connected = false;
        let mut seed_link = false;
        let mut websocket_seed = false;
        let mut has_active_direct_udp = false;
        let mut best_non_udp_proto = String::new();
        let (mut best_udp_rtt_us, mut best_any_rtt_us) = (None::<u64>, None::<u64>);
        let mut best_direct_lan_ipv4: Option<Ipv4Addr> = None;
        if let Some(conns) = peer_map.list_peer_conns(peer_id).await {
            for conn in conns.into_iter().filter(|c| !c.is_closed) {
                connected = true;
                let rtt = conn.stats.as_ref().map(|s| s.latency_us).filter(|&u| u > 0);
                let Some(tunnel) = conn.tunnel.as_ref() else {
                    if let Some(us) = rtt {
                        best_any_rtt_us = Some(best_any_rtt_us.map_or(us, |cur| cur.min(us)));
                    }
                    continue;
                };
                let is_better_any =
                    rtt.is_some_and(|us| best_any_rtt_us.is_none_or(|cur| us < cur));
                if let Some(us) = rtt {
                    best_any_rtt_us = Some(best_any_rtt_us.map_or(us, |cur| cur.min(us)));
                }
                let remote = tunnel.remote_addr.as_ref().map(|u| u.url.as_str());
                if conn.is_client && configured.iter().any(|p| Some(p.uri.as_str()) == remote) {
                    seed_link = true;
                    record_seed(remote, rtt);
                    websocket_seed |= matches!(tunnel.tunnel_type.as_str(), "ws" | "wss");
                    if route_opt.is_none()
                        && !is_direct_udp_tunnel(&tunnel.tunnel_type, remote)
                        && let Ok(id) = conn.conn_id.parse::<uuid::Uuid>()
                    {
                        pending_seeds.push((peer_id, id));
                    }
                    if let Some(us) = rtt {
                        bootstrap_rtt_us = Some(bootstrap_rtt_us.map_or(us, |cur| cur.min(us)));
                    }
                }
                if is_direct_udp_tunnel(&tunnel.tunnel_type, remote) {
                    let is_better_udp = best_udp_rtt_us.is_none()
                        || rtt.is_some_and(|us| best_udp_rtt_us.is_none_or(|cur| us <= cur));
                    has_active_direct_udp = true;
                    if let Some(us) = rtt {
                        best_udp_rtt_us = Some(best_udp_rtt_us.map_or(us, |cur| cur.min(us)));
                    }
                    if (best_direct_lan_ipv4.is_none() || is_better_udp)
                        && let Some(raw_url) = remote
                        && let Ok(parsed_url) = Url::parse(raw_url)
                        && let Some(host_str) = parsed_url.host_str()
                    {
                        let trimmed = host_str.trim_matches(['[', ']']);
                        let v4_opt = trimmed.parse::<Ipv4Addr>().ok().or_else(|| {
                            match trimmed.parse::<IpAddr>().ok()? {
                                IpAddr::V4(v4) => Some(v4),
                                IpAddr::V6(v6) => v6.to_ipv4_mapped(),
                            }
                        });
                        if let Some(v4) = v4_opt
                            && vibe_quic_core::nat_candidates::is_rfc1918_private_ipv4(v4)
                            && !vibe_quic_core::transport_ula::is_easytier_virtual_ipv4(IpAddr::V4(
                                v4,
                            ))
                        {
                            best_direct_lan_ipv4 = Some(v4);
                        }
                    }
                } else if !tunnel.tunnel_type.is_empty()
                    && (best_non_udp_proto.is_empty() || is_better_any)
                {
                    best_non_udp_proto = tunnel.tunnel_type.to_ascii_lowercase();
                }
            }
        }
        if seed_link {
            connected_server_count += 1;
            pending_bootstrap |= route_opt.is_none();
            synchronized_bootstrap |= route_opt.is_some();
        }
        // A connected WSS seed is a bootstrap/relay server rather than a desktop host,
        // and any non-UDP peer without a synchronized route must not mint a computer address yet.
        if (!has_active_direct_udp && route_opt.is_none()) || websocket_seed {
            continue;
        }
        let hostname = route_opt
            .map(|r| r.hostname.clone())
            .filter(|h| !h.is_empty())
            .unwrap_or_else(|| format!("peer-{}", peer_id));

        let route_v4 = route_opt
            .and_then(|r| r.ipv4_addr)
            .and_then(|inet| inet.address)
            .map(|a| Ipv4Addr::from(a.addr))
            .filter(|ip| {
                !ip.is_unspecified()
                    && !ip.is_loopback()
                    && !ip.is_multicast()
                    && ip.octets()[3] != 0
                    && ip.octets()[3] != 255
            });
        let mut chosen_v4 = route_v4.unwrap_or_else(|| synthetic_mesh_ipv4_for_peer(peer_id));
        if used_v4.contains(&chosen_v4) {
            let octs = chosen_v4.octets();
            for step in 1u8..=253 {
                let b3 = ((u16::from(octs[3] - 1) + u16::from(step)) % 254 + 1) as u8;
                let cand = Ipv4Addr::new(10, 144, octs[2], b3);
                if !used_v4.contains(&cand) {
                    chosen_v4 = cand;
                    break;
                }
            }
        }
        used_v4.insert(chosen_v4);
        ip_to_peer.insert(IpAddr::V4(chosen_v4), peer_id);
        if let Some(rv4) = route_v4 {
            ip_to_peer.insert(IpAddr::V4(rv4), peer_id);
        }
        let ula_sa = encode_stateless_tunnel_ula(peer_id, 1);
        ip_to_peer.insert(ula_sa.ip(), peer_id);

        let route_is_multihop = route_opt.is_some_and(|r| {
            r.cost >= 2 || (r.next_hop_peer_id != 0 && r.next_hop_peer_id != peer_id)
        });
        // Only verified single-hop UDP tunnels qualify for unmetered PunchedP2p video.
        // Non-UDP tunnels (e.g. TCP/WS/WSS) suffer head-of-line blocking under QUIC.
        let link_kind = if has_active_direct_udp && !route_is_multihop {
            RawPeerLinkKind::PunchedP2p
        } else {
            RawPeerLinkKind::MeteredRelay
        };
        let mut tunnel_proto = if has_active_direct_udp && !route_is_multihop {
            "udp".to_string()
        } else if !best_non_udp_proto.is_empty() && !route_is_multihop {
            best_non_udp_proto
        } else if has_active_direct_udp {
            "udp".to_string()
        } else {
            best_non_udp_proto
        };
        if tunnel_proto.is_empty()
            && let Some(nh) = route_opt
                .map(|r| r.next_hop_peer_id)
                .filter(|&id| id != 0 && id != peer_id)
        {
            let nh_conns = match peer_map.list_peer_conns(nh).await {
                Some(c) if !c.is_empty() => Some(c),
                _ => foreign_peer_map.list_peer_conns(nh).await,
            };
            if let Some(nh_conns) = nh_conns {
                for c in nh_conns.into_iter().filter(|c| !c.is_closed) {
                    if let Some(t) = c.tunnel.as_ref().filter(|t| !t.tunnel_type.is_empty()) {
                        let proto = t.tunnel_type.to_ascii_lowercase();
                        let is_udp = proto == "udp";
                        tunnel_proto = proto;
                        if is_udp {
                            break;
                        }
                    }
                }
            }
        }
        let cost = match link_kind {
            RawPeerLinkKind::PunchedP2p => 1,
            RawPeerLinkKind::MeteredRelay => 2,
        };
        let route_rtt_us =
            route_opt.and_then(|r| (r.path_latency > 0).then_some((r.path_latency as u64) * 1000));
        let rtt_us = match link_kind {
            RawPeerLinkKind::PunchedP2p => best_udp_rtt_us.or(best_any_rtt_us).or(route_rtt_us),
            RawPeerLinkKind::MeteredRelay => best_any_rtt_us.or(route_rtt_us),
        };
        let snap = RawPeerPathSnapshot {
            peer_id,
            hostname,
            virtual_ipv4: chosen_v4.to_string(),
            ula_endpoint: ula_sa.to_string(),
            link_kind,
            route_kind: display_route(
                connected,
                if route_is_multihop {
                    Some(2)
                } else if has_active_direct_udp {
                    Some(1)
                } else {
                    Some(2)
                },
            ),
            cost,
            overlay_cost: route_opt
                .and_then(|r| u32::try_from(r.cost).ok())
                .filter(|&n| n > 0),
            rtt_us,
            tunnel_proto,
            underlay_lan_ipv4: if !route_is_multihop {
                best_direct_lan_ipv4.map_or_else(String::new, |ip| ip.to_string())
            } else {
                String::new()
            },
        };
        by_peer.insert(peer_id, snap.clone());
        ordered.push(snap);
    }

    let route_sync_pending = pending_bootstrap
        && !synchronized_bootstrap
        && foreign_public.is_empty()
        && ordered.is_empty()
        && excluded_public.is_empty();
    if !route_sync_pending {
        pending_seeds.clear();
    }
    TopologyCache {
        pending_seeds,
        server_rtt_us,
        route_sync_stalled: false,
        by_peer,
        ip_to_peer,
        ordered,
        local_virtual_ipv4: local_vip.to_string(),
        stun_nat_type,
        bootstrap_connected: !has_bootstrap_peers || connected_server_count > 0,
        connected_server_count,
        bootstrap_rtt_us: bootstrap_rtt_us.unwrap_or(0),
        route_sync_pending,
    }
}

pub(crate) fn detect_bound_udp_port(instance: &NativeCoreInstance, fallback_port: u16) -> u16 {
    for url in instance.running_listeners() {
        if url.scheme().eq_ignore_ascii_case("udp")
            && let Some(port) = url.port()
            && port != 0
            && (url.host_str() == Some("0.0.0.0") || fallback_port == 0)
        {
            return port;
        }
    }
    fallback_port
}

pub(crate) struct TopologyLoopArgs {
    pub inbound: Arc<InboundVspQueue>,
    pub outbound: Arc<DualPriorityCoDelQueue>,
    pub inst_name: String,
    pub has_bootstrap_peers: bool,
    pub peer_manager: Arc<PeerManager>,
    pub instance: Arc<NativeCoreInstance>,
    pub seeds: crate::pipe_servers::Seeds,
    pub bound_udp_port: Arc<AtomicU16>,
    pub event_rx: EventBusSubscriber,
    pub topology_cache: Arc<RwLock<Arc<TopologyCache>>>,
    pub atomic_link_cache: Arc<AtomicPeerLinkCache>,
    pub last_conn_error: Arc<RwLock<String>>,
    pub refresh_notify: Arc<tokio::sync::Notify>,
    pub stop_rx: tokio::sync::watch::Receiver<bool>,
}

pub(crate) async fn run_topology_and_event_loop(mut args: TopologyLoopArgs) {
    let mut retry = BootstrapRetry::default();
    let mut ticker = tokio::time::interval(TOPOLOGY_REFRESH_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    #[cfg(not(target_os = "android"))]
    let mut last_os_route_sig: u64 = 0;
    #[cfg(not(target_os = "android"))]
    let mut last_os_route_check = Instant::now();

    loop {
        let should_refresh = tokio::select! {
            _ = args.stop_rx.changed() => {
                if *args.stop_rx.borrow() { break; }
                false
            }
            _ = ticker.tick() => true,
            _ = args.refresh_notify.notified() => true,
            ev = args.event_rx.recv() => match ev {
                Ok(GlobalCtxEvent::ListenerAdded(url)) => {
                    if url.scheme().eq_ignore_ascii_case("udp")
                        && let Some(p) = url.port()
                        && p != 0
                        && (args.bound_udp_port.load(Ordering::Acquire) == 0 || url.host_str() == Some("0.0.0.0"))
                    {
                        args.bound_udp_port.store(p, Ordering::Release);
                    }
                    false
                }
                // A connection can be replaced without the peer leaving the
                // table. Refresh its socket ID before making a retry decision.
                Ok(GlobalCtxEvent::PeerConnAdded(_) | GlobalCtxEvent::PeerConnRemoved(_)) => true,
                Ok(GlobalCtxEvent::PeerAdded(pid)) => {
                    push_pipe_diag(DIAG_LEVEL_INFO, "INFO", 2201, "ET_PIPE_PEER_ADDED", "EasyTierRawPipe", &args.inst_name, &format!("peer_id={}", pid));
                    true
                }
                Ok(GlobalCtxEvent::PeerRemoved(pid)) => {
                    push_pipe_diag(DIAG_LEVEL_INFO, "INFO", 2202, "ET_PIPE_PEER_REMOVED", "EasyTierRawPipe", &args.inst_name, &format!("peer_id={}", pid));
                    true
                }
                Ok(GlobalCtxEvent::ConnectionError(local, remote, err)) => {
                    let msg = SecretRedactor::redact(&format!("{} ({})", err, remote));
                    *args.last_conn_error.write().unwrap_or_else(|p| p.into_inner()) = msg;
                    push_pipe_diag(DIAG_LEVEL_WARN, "WARN", 2203, "ET_PIPE_CONN_ERROR", "EasyTierRawPipe", &args.inst_name, &format!("local={} remote={} err={}", local, remote, err));
                    true
                }
                Ok(_) => false,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => true,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        };

        if args.bound_udp_port.load(Ordering::Acquire) == 0 {
            let detected = detect_bound_udp_port(&args.instance, 0);
            if detected != 0 {
                args.bound_udp_port.store(detected, Ordering::Release);
            }
        }
        if should_refresh {
            #[cfg(not(target_os = "android"))]
            if last_os_route_check.elapsed() >= Duration::from_millis(1_800) {
                last_os_route_check = Instant::now();
                let cur_sig = tokio::task::spawn_blocking(
                    vibe_quic_core::lan_discovery::outbound_route_signature,
                )
                .await
                .unwrap_or(0);
                if last_os_route_sig != 0 && cur_sig != 0 && cur_sig != last_os_route_sig {
                    let _ = tokio::task::spawn_blocking(
                        crate::android_events::refresh_network_routes_internal,
                    )
                    .await;
                    let p2p_flags = args.peer_manager.p2p_policy_flags();
                    if p2p_flags.need_p2p && !p2p_flags.disable_p2p {
                        args.peer_manager.p2p_demand_notify().notify();
                    }
                }
                if cur_sig != 0 {
                    last_os_route_sig = cur_sig;
                }
            }
            let active = args.seeds.load_full();
            let mut snapshot =
                build_topology_snapshot(&args.peer_manager, &active, args.has_bootstrap_peers)
                    .await;
            if !Arc::ptr_eq(&active, &args.seeds.load_full()) {
                continue;
            }
            let now = Instant::now();
            let ready = !snapshot.ordered.is_empty()
                || (snapshot.bootstrap_connected && !snapshot.route_sync_pending);
            snapshot.route_sync_stalled = retry.stalled(now, snapshot.route_sync_pending, ready);
            let candidate = retry.candidate(&snapshot.pending_seeds);
            let next = Arc::new(snapshot);
            if next.bootstrap_connected {
                let mut eg = args
                    .last_conn_error
                    .write()
                    .unwrap_or_else(|p| p.into_inner());
                if !eg.is_empty() {
                    eg.clear();
                }
            }
            let previous = {
                let mut cache = args
                    .topology_cache
                    .write()
                    .unwrap_or_else(|p| p.into_inner());
                std::mem::replace(&mut *cache, next.clone())
            };
            args.atomic_link_cache.refresh_from(&next);
            let flags = args.peer_manager.p2p_policy_flags();
            if flags.need_p2p && !flags.disable_p2p && needs_direct_attempt(&previous, &next) {
                args.peer_manager.p2p_demand_notify().notify();
            }
            let traffic = || {
                (
                    args.inbound.rx_frames.load(Ordering::Relaxed),
                    args.outbound.tx_frames(),
                )
            };
            let counts = traffic();
            if let Some((peer_id, conn_id)) =
                retry.observe(now, candidate, ready, args.inbound.has_client(), counts)
            {
                // Target exactly the stalled socket. Never stop the entire pipe,
                // reset the UDP listener, or close a session while repairing a seed.
                let peers = args.peer_manager.get_peer_map();
                if peers.get_route_peer_info(peer_id).await.is_none()
                    && !args.inbound.has_client()
                    && counts == traffic()
                    && !*args.stop_rx.borrow()
                    && peers.close_peer_conn(peer_id, &conn_id).await.is_ok()
                {
                    push_pipe_diag(
                        DIAG_LEVEL_WARN,
                        "WARN",
                        2204,
                        "ET_ROUTE_SYNC_RETRY",
                        "EasyTierRawPipe",
                        &args.inst_name,
                        "Retrying idle bootstrap connection after route synchronization timeout",
                    );
                }
            }
        }
    }
}
