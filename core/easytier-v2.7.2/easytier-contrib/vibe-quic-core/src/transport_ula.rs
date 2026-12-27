//! Stateless 128-bit IPv6 ULA Tunnel Addressing, HKDF-SHA256 Blinded Mesh Identity,
//! `InProcessTunnelEndpoint` Capability Trait, and `InMemoryTunnelPair`.
//!
//! All epoch-ring normalization (`1..=253`, `254/255` sentinels), stateless ULA bijection
//! (`[fd56:5350:0100:<epoch>::<peer_hi>:<peer_lo>]:47999`), and OS-forbidden synthetic IP
//! firewall checks (`fd56:5350:0100::/48` + `198.18.254.0/24` vs Fake-IP `198.18.0.0/15`)
//! delegate directly to `crate::net_policy::{VspEpochRingPolicy, VspSyntheticFirewallPolicy}`.

use std::collections::VecDeque;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use std::num::{NonZeroU32, NonZeroU64};
use std::sync::{Arc, Mutex, RwLock};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use bytes::Bytes;
use ring::hkdf;
use serde::{Deserialize, Serialize};

use crate::congestion::PathMtuClass;
use crate::crypto_pair::hex_encode;
use crate::net_policy::{VspEpochRingPolicy, VspSyntheticFirewallPolicy};

/// Fixed synthetic port for stateless IPv6 ULA tunnel endpoints (`fd56:5350:0100::/48`).
pub const VSP_STATELESS_ULA_PORT: u16 = VspSyntheticFirewallPolicy::STATELESS_ULA_PORT;
/// Reserved tunnel-layer keepalive sentinel (`254`); intercepted in tunnel demux before QUIC / epoch filter.
pub const VSP_TUNNEL_EPOCH_SENTINEL_KEEPALIVE: u8 = VspEpochRingPolicy::SENTINEL_KEEPALIVE;
/// Reserved tunnel-layer link-control sentinel (`255`); intercepted in tunnel demux before QUIC / epoch filter.
pub const VSP_TUNNEL_EPOCH_SENTINEL_LINK_CTRL: u8 = VspEpochRingPolicy::SENTINEL_LINK_CTRL;

#[inline]
pub const fn is_tunnel_control_sentinel_epoch(epoch: u8) -> bool {
    VspEpochRingPolicy::is_control_sentinel(epoch)
}

/// Transport-layer link classification completely decoupled from any overlay library's internal metrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransportLinkClass {
    DirectPhysical,
    PunchedP2p,
    MeteredRelay { ceiling_kbps: Option<NonZeroU32> },
}

/// Outbound traffic priority class enabling zero-HOL-blocking dual-queue scheduling on TCP/WSS relays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunnelTrafficClass {
    RealtimeControlOrAudio,
    LossyVideoBulk,
}

/// Monotonically-generational path profile transition event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathProfileChanged {
    pub generation: NonZeroU64,
    pub link_class: TransportLinkClass,
    pub rtt_hint: Option<Duration>,
}

/// Single-envelope capability handle decoupling `vibe-quic-core` from concrete user-space tunnel engines.
/// Carries `wire_path_epoch (1..=253)` directly in the 4-byte wire header `[0x56, 0x53, 0x01, epoch]`.
pub trait InProcessTunnelEndpoint: Send + Sync + 'static {
    /// An overlay must opt in to physical discovery. Relay-only transports stay opaque.
    fn allows_physical_breakout(&self) -> bool { false }
    /// Only real Peer RPC adapters opt in. A failed RPC must never grant relay.
    fn supports_peer_rendezvous(&self) -> bool { false }
    fn record_rendezvous(&self, _result:crate::peer_rendezvous::Startup) {}
    /// Generation and official STUN opt-in are read as one routing snapshot.
    fn traversal_scope(&self) -> (u64, bool) { (0, false) }
    /// For isolated in-process meshes: suppress external discovery and only
    /// exchange loopback candidates when both VSP sockets bind to loopback.
    fn loopback_mesh(&self) -> bool { false }
    fn direct_only(&self) -> bool { false }
    fn install_peer_rendezvous(&self, _handler: Arc<dyn crate::peer_rendezvous::PeerRendezvousHandler>) -> bool { false }
    fn peer_rendezvous(&self, _peer: u32, _request: Vec<u8>) -> crate::peer_rendezvous::RpcFuture {
        Box::pin(async { Err("peer rendezvous unavailable".into()) })
    }
    fn overlay_cost(&self, _peer: u32) -> Option<u32> { None }
    /// Direct RFC 1918 LAN IPv4 observed on EasyTier's single-hop UDP tunnel (e.g. same Wi-Fi hotspot).
    fn peer_underlay_lan_ipv4(&self, _peer: u32) -> Option<Ipv4Addr> { None }
    fn local_peer_id(&self) -> u32;
    fn try_send_datagram(
        &self,
        dst_peer_id: u32,
        wire_path_epoch: u8,
        traffic_class: TunnelTrafficClass,
        payload: Bytes,
    ) -> io::Result<()>;
    /// Quinn lends the transmit buffer only for the duration of this call.
    /// Adapters with their own framing can copy directly into the queued packet.
    fn try_send_datagram_slice(
        &self,
        dst_peer_id: u32,
        wire_path_epoch: u8,
        traffic_class: TunnelTrafficClass,
        payload: &[u8],
    ) -> io::Result<()> {
        self.try_send_datagram(
            dst_peer_id,
            wire_path_epoch,
            traffic_class,
            Bytes::copy_from_slice(payload),
        )
    }
    fn poll_recv_datagram(&self, cx: &mut Context<'_>) -> Poll<Option<(u32, u8, Bytes)>>;
    fn classify_peer_link(
        &self,
        dst_peer_id: u32,
    ) -> Option<(TransportLinkClass, Option<Duration>)>;
    fn reachable_peers(&self) -> Vec<u32>;

    fn resolve_virtual_ip(&self, _ip: IpAddr) -> Option<u32> {
        None
    }

    fn open_client_subscriber(&self) -> u64 {
        0
    }

    fn bind_client_subscriber_peer(&self, _sub_id: u64, _peer_id: u32) {}

    fn close_client_subscriber(&self, _sub_id: u64) {}

    fn poll_recv_client_datagram(
        &self,
        _sub_id: u64,
        cx: &mut Context<'_>,
    ) -> Poll<Option<(u32, u8, Bytes)>> {
        self.poll_recv_datagram(cx)
    }

    fn probe_stun_roundtrip(
        &self,
        _dst_peer_id: u32,
        _tx_id: [u8; 12],
        _req: Bytes,
        _timeout: Duration,
    ) -> Option<(Bytes, u64)> {
        None
    }
}

static DEFAULT_CLIENT_TUNNEL: once_cell::sync::Lazy<
    RwLock<Option<Arc<dyn InProcessTunnelEndpoint>>>,
> = once_cell::sync::Lazy::new(|| RwLock::new(None));

pub fn register_default_client_tunnel(tunnel: Option<Arc<dyn InProcessTunnelEndpoint>>) {
    if let Ok(mut guard) = DEFAULT_CLIENT_TUNNEL.write() {
        *guard = tunnel;
    }
}

#[inline]
pub fn default_client_tunnel() -> Option<Arc<dyn InProcessTunnelEndpoint>> {
    DEFAULT_CLIENT_TUNNEL.read().ok().and_then(|g| g.clone())
}

/// Derives an unlinkable, metadata-blinded `(wire_network_name, wire_network_secret)` pair using
/// RFC 5869 HKDF-SHA256 when `network_secret` is non-empty, preventing public shared bootstrap/relay
/// nodes from learning human-readable room names or raw user passphrases.
pub fn derive_hkdf_blinded_mesh_identity(
    network_name: &str,
    network_secret: &str,
) -> (String, String) {
    let trimmed_name = network_name.trim();
    let trimmed_secret = network_secret.trim();
    if trimmed_secret.is_empty() {
        return (trimmed_name.to_string(), String::new());
    }
    struct FixedLen<const N: usize>;
    impl<const N: usize> hkdf::KeyType for FixedLen<N> {
        fn len(&self) -> usize {
            N
        }
    }
    let salt = hkdf::Salt::new(hkdf::HKDF_SHA256, b"vsp1-route-a-plus-mesh-blind-v1");
    let mut ikm = Vec::with_capacity(trimmed_name.len() + 1 + trimmed_secret.len());
    ikm.extend_from_slice(trimmed_name.as_bytes());
    ikm.push(0xFF);
    ikm.extend_from_slice(trimmed_secret.as_bytes());
    let prk = salt.extract(&ikm);

    let mut name_bytes = [0u8; 12];
    prk.expand(&[b"vsp1-wire-network-name"], FixedLen::<12>)
        .expect("HKDF 12B expand")
        .fill(&mut name_bytes)
        .expect("HKDF 12B fill");

    let mut key_bytes = [0u8; 32];
    prk.expand(&[b"vsp1-wire-aes256-secret"], FixedLen::<32>)
        .expect("HKDF 32B expand")
        .fill(&mut key_bytes)
        .expect("HKDF 32B fill");

    (
        format!("vsp1-{}", hex_encode(&name_bytes)),
        hex_encode(&key_bytes),
    )
}

#[inline]
pub const fn normalize_tunnel_epoch(ep: u8) -> u8 {
    VspEpochRingPolicy::normalize_tunnel_epoch(ep)
}

#[inline]
pub const fn encode_stateless_tunnel_ula(peer_id: u32, epoch: u8) -> SocketAddr {
    VspSyntheticFirewallPolicy::encode_stateless_tunnel_ula(peer_id, epoch)
}

#[inline]
pub const fn decode_stateless_tunnel_ula(addr: SocketAddr) -> Option<(u32, u8)> {
    VspSyntheticFirewallPolicy::decode_stateless_tunnel_ula(addr)
}

#[inline]
pub(crate) fn ensure_v6_socket_addr(addr: SocketAddr) -> SocketAddr {
    match addr {
        SocketAddr::V6(v6) => SocketAddr::V6(v6),
        SocketAddr::V4(v4) => {
            SocketAddr::V6(SocketAddrV6::new(v4.ip().to_ipv6_mapped(), v4.port(), 0, 0))
        }
    }
}

#[inline]
pub(crate) fn unmap_v4_socket_addr(addr: SocketAddr) -> SocketAddr {
    match addr {
        SocketAddr::V6(v6) => match v6.ip().to_ipv4_mapped() {
            Some(v4) => SocketAddr::V4(SocketAddrV4::new(v4, v6.port())),
            None => SocketAddr::V6(v6),
        },
        SocketAddr::V4(v4) => SocketAddr::V4(v4),
    }
}

/// Zero-sized stateless facade retained for API compatibility across `easytier-ffi`.
#[derive(Debug, Default, Clone, Copy)]
pub struct PeerSlotTable;

impl PeerSlotTable {
    #[inline]
    pub const fn new() -> Self {
        Self
    }

    #[inline]
    pub const fn normalize_epoch(epoch: u8) -> u8 {
        VspEpochRingPolicy::normalize_tunnel_epoch(epoch)
    }

    #[inline]
    pub fn synthetic_addr_for_peer(&mut self, peer_id: u32, epoch: u8) -> io::Result<SocketAddr> {
        Ok(VspSyntheticFirewallPolicy::encode_stateless_tunnel_ula(
            peer_id, epoch,
        ))
    }

    #[inline]
    pub fn lookup_peer_by_addr(&self, addr: SocketAddr) -> Option<(u32, u8)> {
        VspSyntheticFirewallPolicy::decode_stateless_tunnel_ula(addr)
    }
}

struct TunnelQueueState {
    packets: VecDeque<(u32, u8, Bytes)>,
    recv_waker: Option<Waker>,
}

struct SharedLinkMeta {
    link_class: TransportLinkClass,
    rtt_hint: Option<Duration>,
    max_mtu_drop_above: Option<usize>,
}

/// Pure in-memory loopback pair implementing `InProcessTunnelEndpoint` with zero global static state.
pub struct InMemoryTunnelPair {
    local_peer: u32,
    remote_peer: u32,
    rx_queue: Arc<Mutex<TunnelQueueState>>,
    tx_queue: Arc<Mutex<TunnelQueueState>>,
    shared_meta: Arc<RwLock<SharedLinkMeta>>,
}

impl InMemoryTunnelPair {
    pub fn new_pair(
        peer_a: u32,
        peer_b: u32,
        link_class: TransportLinkClass,
    ) -> (Arc<Self>, Arc<Self>) {
        let q_a = Arc::new(Mutex::new(TunnelQueueState {
            packets: VecDeque::with_capacity(256),
            recv_waker: None,
        }));
        let q_b = Arc::new(Mutex::new(TunnelQueueState {
            packets: VecDeque::with_capacity(256),
            recv_waker: None,
        }));
        let meta = Arc::new(RwLock::new(SharedLinkMeta {
            link_class,
            rtt_hint: None,
            max_mtu_drop_above: None,
        }));
        let end_a = Arc::new(Self {
            local_peer: peer_a,
            remote_peer: peer_b,
            rx_queue: q_a.clone(),
            tx_queue: q_b.clone(),
            shared_meta: meta.clone(),
        });
        let end_b = Arc::new(Self {
            local_peer: peer_b,
            remote_peer: peer_a,
            rx_queue: q_b,
            tx_queue: q_a,
            shared_meta: meta,
        });
        (end_a, end_b)
    }

    pub fn set_link_profile(&self, link_class: TransportLinkClass, rtt_hint: Option<Duration>) {
        if let Ok(mut g) = self.shared_meta.write() {
            g.link_class = link_class;
            g.rtt_hint = rtt_hint;
        }
    }

    pub fn set_simulated_path_mtu(&self, max_bytes: Option<usize>) {
        if let Ok(mut g) = self.shared_meta.write() {
            g.max_mtu_drop_above = max_bytes;
        }
    }

    /// Test helper injecting a raw `(src_peer_id, wire_epoch, payload)` packet directly into this
    /// endpoint's RX queue (preserving raw `254/255` sentinels so `drain_tunnel_batch` intercepts them).
    pub fn inject_raw_inbound_for_test(&self, src_peer_id: u32, wire_epoch: u8, payload: Bytes) {
        let waker = {
            let mut g = self.rx_queue.lock().unwrap();
            g.packets.push_back((src_peer_id, wire_epoch, payload));
            g.recv_waker.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
    }
}

impl InProcessTunnelEndpoint for InMemoryTunnelPair {
    fn allows_physical_breakout(&self) -> bool { true }

    fn local_peer_id(&self) -> u32 {
        self.local_peer
    }

    fn try_send_datagram(
        &self,
        dst_peer_id: u32,
        wire_path_epoch: u8,
        _traffic_class: TunnelTrafficClass,
        payload: Bytes,
    ) -> io::Result<()> {
        if dst_peer_id != self.remote_peer {
            return Err(io::Error::new(
                io::ErrorKind::AddrNotAvailable,
                "unknown tunnel peer_id",
            ));
        }
        if let Ok(meta) = self.shared_meta.read()
            && let Some(limit) = meta.max_mtu_drop_above
            && payload.len() > limit
        {
            return Ok(());
        }
        let norm_ep = normalize_tunnel_epoch(wire_path_epoch);
        let waker = {
            let mut g = self.tx_queue.lock().unwrap();
            if g.packets.len() >= 2048 {
                g.packets.pop_front();
            }
            g.packets.push_back((self.local_peer, norm_ep, payload));
            g.recv_waker.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
        Ok(())
    }

    fn poll_recv_datagram(&self, cx: &mut Context<'_>) -> Poll<Option<(u32, u8, Bytes)>> {
        let mut g = self.rx_queue.lock().unwrap();
        if let Some(item) = g.packets.pop_front() {
            return Poll::Ready(Some(item));
        }
        g.recv_waker = Some(cx.waker().clone());
        Poll::Pending
    }

    fn classify_peer_link(
        &self,
        dst_peer_id: u32,
    ) -> Option<(TransportLinkClass, Option<Duration>)> {
        if dst_peer_id != self.remote_peer {
            return None;
        }
        let g = self.shared_meta.read().ok()?;
        Some((g.link_class, g.rtt_hint))
    }

    fn reachable_peers(&self) -> Vec<u32> {
        vec![self.remote_peer]
    }
}

#[inline]
pub fn is_stateless_ula_ip(ip: IpAddr) -> bool {
    VspSyntheticFirewallPolicy::is_stateless_ula_ip(ip)
}

#[inline]
pub fn is_reserved_inproc_overlay_v4(ip: IpAddr) -> bool {
    VspSyntheticFirewallPolicy::is_reserved_inproc_overlay_v4(ip)
}

#[inline]
pub fn is_os_forbidden_synthetic_ip(ip: IpAddr) -> bool {
    VspSyntheticFirewallPolicy::is_os_forbidden_synthetic_ip(ip)
}

#[inline]
pub fn is_synthetic_tunnel_ip(ip: IpAddr) -> bool {
    VspSyntheticFirewallPolicy::is_synthetic_tunnel_ip(ip)
}

#[inline]
pub fn is_inproc_overlay_addr(addr: SocketAddr) -> bool {
    VspSyntheticFirewallPolicy::is_os_forbidden_synthetic_ip(addr.ip())
}

#[inline]
pub fn is_easytier_virtual_ipv4(ip: IpAddr) -> bool {
    match VspSyntheticFirewallPolicy::canonicalize_embedded_ip(ip) {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            o[0] == 10 && (o[1] == 144 || o[1] == 126)
        }
        IpAddr::V6(_) => false,
    }
}

pub fn classify_path_mtu(peer_addr: SocketAddr) -> PathMtuClass {
    if is_inproc_overlay_addr(peer_addr) {
        return PathMtuClass::OverlayTunnel;
    }
    let canon = VspSyntheticFirewallPolicy::canonicalize_embedded_ip(peer_addr.ip());
    if is_easytier_virtual_ipv4(canon)
        || default_client_tunnel().is_some_and(|t| t.resolve_virtual_ip(canon).is_some())
    {
        return PathMtuClass::OverlayTunnel;
    }
    match canon {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            if o[0] == 100 && (o[1] & 0xC0) == 64 {
                PathMtuClass::OverlayTunnel
            } else {
                PathMtuClass::DirectLan
            }
        }
        IpAddr::V6(_) => PathMtuClass::DirectLan,
    }
}
