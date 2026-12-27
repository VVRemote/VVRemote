//! Lock-free `ArcSwap<OsBundleSnapshot>` Dual-Stack `VibeHybridUdpSocket` (`HybridDualStackUdpSocket`, `< 595` lines):
//! - Multiplexes four clean-room planes beneath a single `quinn::AsyncUdpSocket` (`47999/udp`):
//!   1. **Single-Port Zero-Alloc RFC 5389 STUN Responder (`stun_mux`)**: `(pkt[0] & 0xC0) == 0x00`
//!      rate-limited to `<= 200 pps` (`[u8; 44]` IPv4 / `[u8; 56]` IPv6 `0x0101` + `VP01` prflx echo).
//!   2. **In-Process Headless Tunnel (`InProcessTunnelEndpoint`)**: Stateless 128-bit IPv6 ULA
//!      `[fd56:5350:0100:<epoch>::<peer_hi>:<peer_lo>]:47999` (`VspSyntheticFirewallPolicy`).
//!   3. **Legacy In-Process Overlay Bus (`198.19.254.0/24`)**: Deterministic multi-client unit tests.
//!   4. **Dual-Stack Physical OS Sockets (`DualOsUdpBundle`)**: Zero-lock `ArcSwap` hot-path reads,
//!      pinned-reactor RCU physical socket rebind, `adopt_physical_socket()` zero-copy hole-punch
//!      handoff, and Dekker-ordered `IoPollerWakers` wakeup on topology hot-swap (`[R6-D8]`).

use std::collections::VecDeque;
use std::fmt::{self, Debug};
use std::io::{self, IoSliceMut};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use arc_swap::ArcSwap;
use bytes::Bytes;
use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, UdpPoller};

use crate::net_policy::{VspEpochRingPolicy, VspSyntheticFirewallPolicy};
use crate::stun_mux::{PrflxProbeFilter, StunRateLimiter};
pub use crate::transport_os_bundle::{
    ACTIVE_SOCKET_ERR_BACKOFF, ACTIVE_SOCKET_MAX_SYNC_ERR_DRAIN, BLOCKED_TX_IPV4, BLOCKED_TX_IPV6,
    BLOCKED_TX_NONE, HISTORICAL_OS_SOCKET_TTL, MAX_HISTORICAL_OS_BUNDLES,
};
use crate::transport_os_bundle::{
    DualBundlePoller, DualOsUdpBundle, IoPollerWakers, OsBundleSnapshot, poll_recv_os_bundles,
};
pub use crate::transport_overlay::{
    ExternalOverlaySink, inject_overlay_datagram, register_external_overlay_sink,
};
use crate::transport_overlay::{
    AtomicPeerEpochFilter, ClientOsRxGate, EXTERNAL_OVERLAY_SINK, EXTERNAL_SINK_ACTIVE,
    LEGACY_OVERLAY_BUS, LegacyInbox, LegacyInboxState, NEXT_OVERLAY_PORT,
    drain_legacy_inbox_batch, drain_tunnel_batch, filter_mono_ns,
};
use crate::transport_ula::{ensure_v6_socket_addr, unmap_v4_socket_addr};
pub use crate::transport_ula::{
    InMemoryTunnelPair, InProcessTunnelEndpoint, PathProfileChanged, PeerSlotTable,
    TransportLinkClass, TunnelTrafficClass, VSP_STATELESS_ULA_PORT,
    VSP_TUNNEL_EPOCH_SENTINEL_KEEPALIVE, VSP_TUNNEL_EPOCH_SENTINEL_LINK_CTRL, classify_path_mtu,
    decode_stateless_tunnel_ula, default_client_tunnel, derive_hkdf_blinded_mesh_identity,
    encode_stateless_tunnel_ula, is_inproc_overlay_addr, is_os_forbidden_synthetic_ip,
    is_reserved_inproc_overlay_v4, is_stateless_ula_ip, is_synthetic_tunnel_ip,
    is_tunnel_control_sentinel_epoch, normalize_tunnel_epoch, register_default_client_tunnel,
};

const EPOCH_TRANSITION_PRIO_BURST: u8 = 10;
const REALTIME_SMALL_PACKET_MAX_BYTES: usize = 480;
/// Asymmetric dual-receive grace window (`2,000 ms`) during which a client retiring a physical
/// UDP path continues accepting in-flight downlink QUIC frames on that physical socket while
/// transmitting 100% of uplink traffic on the newly selected tunnel/physical path.
pub const PHYSICAL_RX_GRACE_WINDOW: Duration = Duration::from_millis(2_000);

/// Canonical alias matching cross-module `HybridDualStackUdpSocket` naming.
pub type HybridDualStackUdpSocket = VibeHybridUdpSocket;

pub struct VibeHybridUdpSocket {
    pub(crate) startup: crate::peer_rendezvous::telemetry::Trace,
    pub(crate) debug_burst: crate::debug_burst::BurstMeter,
    // Only route changes take this lock. Packet I/O and STUN/QUIC waits do not.
    pub(crate) route_change: Mutex<()>,
    io_runtime: tokio::runtime::Handle,
    io_wakers: Arc<IoPollerWakers>,
    os_bundles: Arc<ArcSwap<OsBundleSnapshot>>,
    pub(crate) media_window: Option<crate::media_receive_window::ReceiveWindow>,
    os_rebind_count: AtomicU64,
    bind_template: SocketAddr,
    abstract_v6_local_addr: SocketAddr,
    overlay_addr: SocketAddr,
    legacy_inbox: Arc<LegacyInbox>,
    legacy_inbox_active: AtomicBool,
    initial_tunnel: Option<Arc<dyn InProcessTunnelEndpoint>>,
    dynamic_tunnel_attached: AtomicBool,
    dynamic_tunnel: RwLock<Option<Arc<dyn InProcessTunnelEndpoint>>>,
    client_tunnel_sub_id: AtomicU64,
    is_client_node: bool,
    tunnel_epoch: AtomicU8,
    last_seen_tx_epoch: AtomicU8,
    epoch_prio_packets_left: AtomicU8,
    is_client_uplink: AtomicBool,
    fast_canonical_v6: OnceLock<SocketAddr>,
    canonical_mutated: AtomicBool,
    canonical_remote: RwLock<Option<SocketAddr>>,
    has_peer_override: AtomicBool,
    peer_override: Mutex<Option<(SocketAddr, SocketAddr)>>,
    has_grace_physical: AtomicBool,
    grace_physical_peer: Mutex<Option<(SocketAddr, Instant)>>,
    last_physical_rx_ns: AtomicU64,
    last_tunnel_probe_reply_ns: AtomicU64,
    peer_epoch_filter: AtomicPeerEpochFilter,
    stun_limiter: StunRateLimiter,
    prflx_filter: PrflxProbeFilter,
    pacing_guard: OnceLock<Arc<crate::congestion::SharedGccPacingHandle>>,
}

impl Debug for VibeHybridUdpSocket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VibeHybridUdpSocket")
            .field("os_local_addr", &self.os_local_addr())
            .field("overlay_addr", &self.overlay_addr)
            .field("tunnel_epoch", &self.tunnel_epoch.load(Ordering::Relaxed))
            .finish()
    }
}

impl Drop for VibeHybridUdpSocket {
    fn drop(&mut self) {
        let sub_id = self.client_tunnel_sub_id.swap(0, Ordering::AcqRel);
        if sub_id != 0
            && let Some(tun) = self.tunnel_endpoint()
        {
            tun.close_client_subscriber(sub_id);
        }
        LEGACY_OVERLAY_BUS.remove(&self.overlay_addr);
    }
}

impl VibeHybridUdpSocket {
    /// Startup-only, numeric diagnostics. No endpoint or client identity is exported.
    pub fn startup_report(&self) -> Option<crate::peer_rendezvous::Startup> {
        self.startup.snapshot()
    }

    pub fn bind_hybrid(bind_addr: SocketAddr, node_octet: u8) -> io::Result<Arc<Self>> {
        Self::bind_with_tunnel(bind_addr, node_octet, None)
    }

    pub fn bind_with_tunnel(
        bind_addr: SocketAddr,
        node_octet: u8,
        tunnel: Option<Arc<dyn InProcessTunnelEndpoint>>,
    ) -> io::Result<Arc<Self>> {
        Self::bind_on_network(bind_addr, node_octet, tunnel, None)
    }

    pub(crate) fn bind_on_network(
        bind_addr: SocketAddr,
        node_octet: u8,
        tunnel: Option<Arc<dyn InProcessTunnelEndpoint>>,
        pairing_network: Option<u64>,
    ) -> io::Result<Arc<Self>> {
        let io_runtime = tokio::runtime::Handle::try_current()
            .unwrap_or_else(|_| crate::vibe_runtime().handle().clone());
        let media_window = (node_octet==2 && tunnel.is_none()).then(crate::media_receive_window::ReceiveWindow::default);
        let initial_os_bundle = DualOsUdpBundle::bind_on_network(
            &io_runtime, bind_addr, media_window.as_ref(), pairing_network,
        )?;
        let os_local_addr = initial_os_bundle.primary_local_addr;
        let abstract_v6_local_addr = ensure_v6_socket_addr(os_local_addr);
        let ov_port = if os_local_addr.port() != 0 && node_octet == 1 {
            os_local_addr.port()
        } else {
            NEXT_OVERLAY_PORT.fetch_add(1, Ordering::Relaxed)
        };
        let pfx = VspSyntheticFirewallPolicy::INPROC_OVERLAY_V4_PREFIX;
        let overlay_addr = SocketAddr::new(
            IpAddr::V4(Ipv4Addr::new(pfx[0], pfx[1], pfx[2], node_octet.max(1))),
            ov_port,
        );
        let legacy_inbox = Arc::new(LegacyInbox {
            queue: Mutex::new(LegacyInboxState {
                packets: VecDeque::with_capacity(128),
                recv_waker: None,
            }),
        });
        let legacy_active = tunnel.is_none();
        if legacy_active {
            LEGACY_OVERLAY_BUS.insert(overlay_addr, legacy_inbox.clone());
        }
        let is_client_node = node_octet == 2;
        let effective_tunnel =
            tunnel.or_else(|| is_client_node.then(default_client_tunnel).flatten());
        let client_sub_id = if is_client_node {
            effective_tunnel
                .as_ref()
                .map_or(0, |t| t.open_client_subscriber())
        } else {
            0
        };
        Ok(Arc::new(Self {
            debug_burst: Default::default(),
            startup: Default::default(),
            route_change: Mutex::new(()),
            io_runtime,
            io_wakers: Arc::new(IoPollerWakers::default()),
            media_window,
            os_bundles: Arc::new(ArcSwap::from_pointee(OsBundleSnapshot::new(
                initial_os_bundle,
            ))),
            os_rebind_count: AtomicU64::new(0),
            bind_template: bind_addr,
            abstract_v6_local_addr,
            overlay_addr,
            legacy_inbox,
            legacy_inbox_active: AtomicBool::new(legacy_active),
            initial_tunnel: effective_tunnel,
            dynamic_tunnel_attached: AtomicBool::new(false),
            dynamic_tunnel: RwLock::new(None),
            client_tunnel_sub_id: AtomicU64::new(client_sub_id),
            is_client_node,
            tunnel_epoch: AtomicU8::new(VspEpochRingPolicy::MIN_VALID_EPOCH),
            last_seen_tx_epoch: AtomicU8::new(VspEpochRingPolicy::MIN_VALID_EPOCH),
            epoch_prio_packets_left: AtomicU8::new(EPOCH_TRANSITION_PRIO_BURST),
            is_client_uplink: AtomicBool::new(false),
            fast_canonical_v6: OnceLock::new(),
            canonical_mutated: AtomicBool::new(false),
            canonical_remote: RwLock::new(None),
            has_peer_override: AtomicBool::new(false),
            peer_override: Mutex::new(None),
            has_grace_physical: AtomicBool::new(false),
            grace_physical_peer: Mutex::new(None),
            last_physical_rx_ns: AtomicU64::new(filter_mono_ns()),
            last_tunnel_probe_reply_ns: AtomicU64::new(0),
            peer_epoch_filter: AtomicPeerEpochFilter::new(),
            stun_limiter: StunRateLimiter::default(),
            prflx_filter: PrflxProbeFilter::new(),
            pacing_guard: OnceLock::new(),
        }))
    }

    #[inline]
    pub fn attach_pacing_handle(&self, pacing: Arc<crate::congestion::SharedGccPacingHandle>) {
        let _ = self.pacing_guard.set(pacing);
    }

    /// Arms an expected 64-bit `VP01` `punch_token` (`0` = open STUN responder) on the single-port STUN mux.
    #[inline]
    pub fn arm_prflx_punch_token(&self, punch_token: u64, local_role: u8) {
        self.prflx_filter.arm_token(punch_token, local_role);
    }

    #[inline]
    pub fn armed_prflx_punch_token(&self) -> u64 {
        self.prflx_filter.armed_token()
    }

    #[inline]
    pub fn now_mono_ns() -> u64 {
        filter_mono_ns()
    }

    #[inline]
    pub fn last_physical_rx_ns(&self) -> u64 {
        self.last_physical_rx_ns.load(Ordering::Acquire)
    }

    #[inline]
    pub fn last_tunnel_probe_reply_ns(&self) -> u64 {
        self.last_tunnel_probe_reply_ns.load(Ordering::Acquire)
    }

    #[inline]
    pub fn arm_prflx_host_identity(
        &self,
        host_ed25519_pubkey: [u8; 32],
        local_role: u8,
        strict_hmac_only: bool,
    ) {
        self.prflx_filter
            .arm_host_identity(host_ed25519_pubkey, local_role, strict_hmac_only);
    }

    #[inline]
    pub fn set_prflx_pairing_window_open(&self, open: bool) {
        self.prflx_filter.set_pairing_window_open(open);
    }

    #[inline]
    pub fn register_prflx_paired_secret(&self, client_ed25519_pubkey: [u8; 32], secret: [u8; 32]) {
        self.prflx_filter
            .register_paired_secret(client_ed25519_pubkey, secret);
    }

    #[inline]
    pub fn remove_prflx_paired_secrets(&self, client_ed25519_pubkey: &[u8; 32]) {
        self.prflx_filter
            .remove_paired_secrets_for(client_ed25519_pubkey);
    }

    #[inline]
    pub fn clear_prflx_paired_secrets(&self) {
        self.prflx_filter.clear_paired_secrets();
    }

    /// Atomically adopts a pre-punched physical `std::net::UdpSocket` (from `DirectRaceCoordinator`),
    /// RCU-installing it onto `self.io_runtime` and waking parked `quinn` pollers (`[R6-D8]`).
    pub fn adopt_physical_socket(&self, std_sock: std::net::UdpSocket) -> io::Result<SocketAddr> {
        let fallback_window;
        let win_ref = match self.media_window.as_ref() {
            Some(w) => Some(w),
            None if self.is_client_node => {
                fallback_window = crate::media_receive_window::ReceiveWindow::default();
                fallback_window.select(true, false);
                Some(&fallback_window)
            }
            None => None,
        };
        let adopted = DualOsUdpBundle::from_adopted_socket_on(&self.io_runtime, std_sock, win_ref)?;
        let new_local = adopted.primary_local_addr;
        let now = Instant::now();
        self.os_bundles
            .rcu(|cur| cur.rebind_with(cur.active.clone(), adopted.clone(), now));
        self.os_rebind_count.fetch_add(1, Ordering::Relaxed);
        self.io_wakers.wake_all();
        Ok(new_local)
    }

    /// Transmits a raw UDP payload (e.g., `76 B` `VP01` hole-punch or STUN Binding Request) directly
    /// out of the active bound physical OS socket (`47999/udp` on the server), preserving its exact
    /// kernel 5-tuple NAT mapping alongside `quinn`.
    pub fn send_raw_physical_datagram(&self, dst: SocketAddr, payload: &[u8]) -> io::Result<()> {
        let unmapped = unmap_v4_socket_addr(dst);
        if unmapped.port() == 0
            || VspSyntheticFirewallPolicy::is_forbidden_physical_stun_ip(unmapped.ip())
        {
            return Err(io::Error::new(
                io::ErrorKind::AddrNotAvailable,
                "forbidden synthetic or unspecified raw physical datagram target",
            ));
        }
        let dst_v6 = ensure_v6_socket_addr(unmapped);
        let transmit = Transmit {
            destination: dst_v6,
            ecn: None,
            contents: payload,
            segment_size: None,
            src_ip: None,
        };
        self.os_bundles
            .load()
            .active
            .try_send_os(&transmit, dst_v6, unmapped)
    }

    /// Recheck the last successful path on the same bound port before NAT discovery.
    /// Only a matching, fresh physical response completes this request.
    pub(crate) async fn verify_recent_peer(
        &self, peer: SocketAddr, token: u64, timeout: Duration,
    ) -> bool {
        use ring::rand::{SecureRandom, SystemRandom};
        if token == 0 { return false; }
        let mut id = [0u8; 12];
        if SystemRandom::new().fill(&mut id).is_err() { return false; }
        let mut buf = [0u8; crate::net_policy::VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
        let len = crate::stun_mux::encode_vsp_zero_amp_stun_request_stack(
            &id, crate::stun_mux::PrflxProbePayload {
                punch_token: token, role: 0, flags: 1, wave_seq: 0,
            }, &mut buf,
        );
        let rx = self.prflx_filter.register_probe(id, Some((peer, token)));
        if self.send_raw_physical_datagram(peer, &buf[..len]).is_ok() {
            self.io_wakers.wake_all();
            if matches!(tokio::time::timeout(timeout, rx).await, Ok(Ok(_))) { return true; }
        }
        self.prflx_filter.cancel_outbound_stun_waiter(&id);
        false
    }

    /// Probes an external RFC 5389 STUN server directly from this `VibeHybridUdpSocket`'s active
    /// physical socket (`47999/udp` on the host), intercepting the `0x0101` response in `PrflxProbeFilter`.
    pub async fn probe_public_stun_on_active_socket(
        &self,
        stun_server: SocketAddr,
        timeout: Duration,
    ) -> Option<SocketAddr> {
        use ring::rand::{SecureRandom, SystemRandom};
        let mut tx_id = [0u8; 12];
        SystemRandom::new().fill(&mut tx_id).ok()?;
        crate::stun_mux::ensure_physical_stun_target_allowed(stun_server).ok()?;
        let mut request = [0u8; 48];
        let n = crate::stun_mux::encode_stun_binding_request_stack(&tx_id, None, &mut request);
        let rx = self.prflx_filter.register_waiter(tx_id, Some((stun_server, None)));
        // Dropping a losing candidate must free its slot even on cancellation.
        struct Guard<'a>(&'a PrflxProbeFilter, [u8; 12]);
        impl Drop for Guard<'_> {
            fn drop(&mut self) { self.0.cancel_outbound_stun_waiter(&self.1); }
        }
        let _guard = Guard(&self.prflx_filter, tx_id);
        self.send_raw_physical_datagram(stun_server, &request[..n]).ok()?;
        self.io_wakers.wake_all();
        tokio::time::timeout(timeout, rx).await.ok()?.ok()
    }

    /// Emits a non-blocking `76 B` zero-amplification `VP01` STUN probe directly out of the active
    /// physical OS socket. Keep the reply bound to this address and token so
    /// ordinary downlink packets cannot validate a failed uplink.
    pub(crate) fn fire_oob_physical_stun_probe(
        &self,
        dst: SocketAddr,
        punch_token: u64,
        wave_seq: u16,
    ) -> Option<([u8; 12], tokio::sync::oneshot::Receiver<SocketAddr>)> {
        use ring::rand::{SecureRandom, SystemRandom};
        let mut tx_id = [0u8; 12];
        SystemRandom::new().fill(&mut tx_id).ok()?;
        let mut req_buf =
            [0u8; crate::net_policy::VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
        let req_len = crate::stun_mux::encode_vsp_zero_amp_stun_request_stack(
            &tx_id,
            crate::stun_mux::PrflxProbePayload {
                punch_token,
                role: if self.is_client_node { 0 } else { 1 },
                flags: 1,
                wave_seq,
            },
            &mut req_buf,
        );
        let reply = self.prflx_filter.register_probe(tx_id, Some((dst, punch_token)));
        if self
            .send_raw_physical_datagram(dst, &req_buf[..req_len])
            .is_err()
        {
            self.prflx_filter.cancel_outbound_stun_waiter(&tx_id);
            return None;
        }
        self.io_wakers.wake_all();
        Some((tx_id, reply))
    }

    /// Emits a non-blocking `76 B` STUN Binding Request through the attached `InProcessTunnelEndpoint`
    /// below `quinn` (`RealtimeControlOrAudio` priority, zero QUIC packet-number/address side effects).
    pub fn fire_oob_tunnel_stun_probe(
        &self,
        dst_peer_id: u32,
        punch_token: u64,
        wave_seq: u16,
    ) -> Option<[u8; 12]> {
        use ring::rand::{SecureRandom, SystemRandom};
        if dst_peer_id == 0 {
            return None;
        }
        let tun = self.tunnel_endpoint()?;
        let sub_id = self.client_tunnel_sub_id.load(Ordering::Acquire);
        if sub_id != 0 {
            tun.bind_client_subscriber_peer(sub_id, dst_peer_id);
        }
        let mut tx_id = [0u8; 12];
        SystemRandom::new().fill(&mut tx_id).ok()?;
        let mut req_buf =
            [0u8; crate::net_policy::VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
        let req_len = crate::stun_mux::encode_vsp_zero_amp_stun_request_stack(
            &tx_id,
            crate::stun_mux::PrflxProbePayload {
                punch_token,
                role: if self.is_client_node { 0 } else { 1 },
                flags: 1,
                wave_seq,
            },
            &mut req_buf,
        );
        let _rx = self.prflx_filter.register_outbound_stun_waiter(tx_id);
        let wire_epoch = normalize_tunnel_epoch(self.tunnel_epoch.load(Ordering::Relaxed));
        if tun
            .try_send_datagram(
                dst_peer_id,
                wire_epoch,
                TunnelTrafficClass::RealtimeControlOrAudio,
                Bytes::copy_from_slice(&req_buf[..req_len]),
            )
            .is_err()
        {
            self.prflx_filter.cancel_outbound_stun_waiter(&tx_id);
            return None;
        }
        self.io_wakers.wake_all();
        Some(tx_id)
    }

    #[inline]
    pub fn cancel_oob_stun_probe(&self, tx_id: &[u8; 12]) {
        self.prflx_filter.cancel_outbound_stun_waiter(tx_id);
    }

    pub fn rebind_physical_sockets(&self) -> io::Result<SocketAddr> {
        let rebind_target = if self.bind_template.port() == 0 {
            if self.bind_template.ip().is_loopback() {
                self.bind_template
            } else {
                SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0)
            }
        } else {
            return Ok(self.os_local_addr());
        };
        let fresh = if self.is_client_node
            && !rebind_target.ip().is_loopback()
            && let Ok(crate::controller_route::ControllerRoute::Direct { interface_index }) =
                crate::controller_route::ControllerRoute::current()
            && let Ok(if_sock) =
                crate::phys_net::bind_physical_udp_socket(false, Some(interface_index))
        {
            DualOsUdpBundle::from_adopted_socket_on(
                &self.io_runtime,
                if_sock,
                self.media_window.as_ref(),
            )?
        } else {
            DualOsUdpBundle::bind_on(&self.io_runtime, rebind_target, self.media_window.as_ref())?
        };
        let new_local = fresh.primary_local_addr;
        let now = Instant::now();
        self.os_bundles
            .rcu(|cur| cur.rebind_with(cur.active.clone(), fresh.clone(), now));
        self.os_rebind_count.fetch_add(1, Ordering::Relaxed);
        self.io_wakers.wake_all();
        Ok(new_local)
    }

    #[cfg(test)]
    pub(crate) fn install_bundle_for_test(&self, custom: Arc<DualOsUdpBundle>, now: Instant) {
        self.os_bundles
            .rcu(|cur| cur.rebind_with(cur.active.clone(), custom.clone(), now));
        self.os_rebind_count.fetch_add(1, Ordering::Relaxed);
        self.io_wakers.wake_all();
    }

    #[cfg(test)]
    pub(crate) fn historical_bundle_count(&self) -> usize {
        self.os_bundles
            .load()
            .history
            .iter()
            .filter(|s| s.is_some())
            .count()
    }

    #[cfg(test)]
    pub(crate) fn active_bundle_dead_flags(&self) -> (bool, bool) {
        let snap = self.os_bundles.load();
        (
            snap.active.v4_dead.load(Ordering::Acquire),
            snap.active.v6_dead.load(Ordering::Acquire),
        )
    }

    #[cfg(test)]
    pub(crate) fn active_bundle_backoff_flags(&self) -> (bool, bool) {
        let snap = self.os_bundles.load();
        (
            snap.active.v4_in_backoff.load(Ordering::Acquire),
            snap.active.v6_in_backoff.load(Ordering::Acquire),
        )
    }

    #[cfg(test)]
    pub(crate) fn active_blocked_tx_family(&self) -> u8 {
        self.os_bundles
            .load()
            .active
            .blocked_tx_family
            .load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn historical_bundle_dead_flags(&self, slot: usize) -> Option<(bool, bool)> {
        let snap = self.os_bundles.load();
        snap.history.get(slot)?.as_ref().map(|b| {
            (
                b.v4_dead.load(Ordering::Acquire),
                b.v6_dead.load(Ordering::Acquire),
            )
        })
    }

    #[inline]
    pub fn physical_rebind_count(&self) -> u64 {
        self.os_rebind_count.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn has_dual_stack_os_sockets(&self) -> bool {
        let snap = self.os_bundles.load();
        snap.active.v4_sock.is_some() && snap.active.v6_sock.is_some()
    }

    /// UI state and restored launch JSON cannot override the active mesh policy.
    pub(crate) fn mesh_requires_direct(&self) -> bool {
        self.tunnel_endpoint().is_some_and(|pipe| pipe.direct_only())
    }

    pub fn attach_tunnel(&self, tunnel: Option<Arc<dyn InProcessTunnelEndpoint>>) {
        let old_sub = self.client_tunnel_sub_id.swap(0, Ordering::AcqRel);
        if old_sub != 0
            && let Some(old_tun) = self.tunnel_endpoint()
        {
            old_tun.close_client_subscriber(old_sub);
        }
        if tunnel.is_some() {
            self.legacy_inbox_active.store(false, Ordering::Release);
            LEGACY_OVERLAY_BUS.remove(&self.overlay_addr);
        }
        let new_sub = if self.is_client_node {
            tunnel.as_ref().map_or(0, |t| t.open_client_subscriber())
        } else {
            0
        };
        if new_sub != 0
            && let Some(ref tun) = tunnel
        {
            let target_sa = self
                .load_peer_override()
                .map(|(_, t)| t)
                .or_else(|| self.load_canonical_remote());
            if let Some(sa) = target_sa {
                let peer_opt = decode_stateless_tunnel_ula(sa)
                    .map(|(p, _)| p)
                    .or_else(|| tun.resolve_virtual_ip(unmap_v4_socket_addr(sa).ip()));
                if let Some(pid) = peer_opt {
                    tun.bind_client_subscriber_peer(new_sub, pid);
                }
            }
        }
        if let Ok(mut g) = self.dynamic_tunnel.write() {
            *g = tunnel;
        }
        self.client_tunnel_sub_id.store(new_sub, Ordering::Release);
        self.dynamic_tunnel_attached.store(true, Ordering::Release);
        self.io_wakers.wake_all();
    }

    #[inline]
    pub fn tunnel_endpoint(&self) -> Option<Arc<dyn InProcessTunnelEndpoint>> {
        if !self.dynamic_tunnel_attached.load(Ordering::Acquire) {
            return self.initial_tunnel.clone();
        }
        self.dynamic_tunnel.read().ok().and_then(|g| g.clone())
    }

    #[inline]
    pub fn stale_tunnel_epoch_drops(&self) -> u64 {
        self.peer_epoch_filter.dropped_stale.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn intercepted_tunnel_sentinels(&self) -> u64 {
        self.peer_epoch_filter
            .intercepted_sentinels
            .load(Ordering::Relaxed)
    }

    #[inline]
    pub fn commit_authenticated_peer_epoch(&self, peer_id: u32, epoch: u8, force_reset: bool) {
        self.peer_epoch_filter
            .commit_authenticated_epoch(peer_id, epoch, force_reset);
    }

    #[inline]
    pub fn release_peer_lock(&self, peer_id: u32) -> bool {
        self.peer_epoch_filter.release_peer_lock(peer_id)
    }

    #[inline]
    pub fn set_tunnel_epoch(&self, epoch: u8) {
        let norm = normalize_tunnel_epoch(epoch);
        self.tunnel_epoch.store(norm, Ordering::Release);
        self.last_seen_tx_epoch.store(norm, Ordering::Release);
    }

    #[inline]
    pub fn register_tunnel_peer(&self, peer_id: u32) -> io::Result<SocketAddr> {
        Ok(encode_stateless_tunnel_ula(
            peer_id,
            self.tunnel_epoch.load(Ordering::Acquire),
        ))
    }

    pub fn bump_tunnel_epoch(&self, peer_id: u32) -> io::Result<SocketAddr> {
        let next_ep = loop {
            let cur = self.tunnel_epoch.load(Ordering::Acquire);
            let next = VspEpochRingPolicy::next_tunnel_epoch(cur);
            if self
                .tunnel_epoch
                .compare_exchange(cur, next, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                break next;
            }
        };
        self.epoch_prio_packets_left
            .store(EPOCH_TRANSITION_PRIO_BURST, Ordering::Release);
        Ok(encode_stateless_tunnel_ula(peer_id, next_ep))
    }

    pub fn current_tunnel_epoch(&self) -> u8 {
        self.tunnel_epoch.load(Ordering::Acquire)
    }

    pub fn bind_client_tunnel_peer(&self, peer_id: u32) {
        if peer_id == 0 {
            return;
        }
        let sub_id = self.client_tunnel_sub_id.load(Ordering::Acquire);
        if sub_id != 0
            && let Some(tun) = self.tunnel_endpoint()
        {
            tun.bind_client_subscriber_peer(sub_id, peer_id);
        }
    }

    pub fn set_client_canonical_remote(&self, canonical: Option<SocketAddr>) {
        if let Some(sa) = canonical
            && let Some(tun) = self.tunnel_endpoint()
        {
            let sub_id = self.client_tunnel_sub_id.load(Ordering::Acquire);
            if sub_id != 0 {
                let peer_opt = decode_stateless_tunnel_ula(sa)
                    .map(|(p, _)| p)
                    .or_else(|| tun.resolve_virtual_ip(unmap_v4_socket_addr(sa).ip()));
                if let Some(pid) = peer_opt {
                    tun.bind_client_subscriber_peer(sub_id, pid);
                }
            }
        }
        let v6_opt = canonical.map(ensure_v6_socket_addr);
        self.is_client_uplink
            .store(v6_opt.is_some(), Ordering::Release);
        if let Some(v6) = v6_opt
            && self.fast_canonical_v6.set(v6).is_ok()
        {
            if let Ok(mut g) = self.canonical_remote.write() {
                *g = Some(v6);
            }
            return;
        }
        if let Ok(mut g) = self.canonical_remote.write() {
            *g = v6_opt;
        }
        self.canonical_mutated.store(true, Ordering::Release);
    }

    #[inline]
    fn load_canonical_remote(&self) -> Option<SocketAddr> {
        if !self.is_client_uplink.load(Ordering::Acquire) {
            return None;
        }
        if !self.canonical_mutated.load(Ordering::Acquire) {
            return self.fast_canonical_v6.get().copied();
        }
        *self.canonical_remote.read().unwrap()
    }

    #[inline]
    fn load_peer_override(&self) -> Option<(SocketAddr, SocketAddr)> {
        if !self.has_peer_override.load(Ordering::Acquire) {
            return None;
        }
        *self.peer_override.lock().unwrap()
    }

    #[inline]
    pub fn current_peer_override_target(&self) -> Option<SocketAddr> {
        self.load_peer_override()
            .map(|(_, target)| unmap_v4_socket_addr(target))
    }

    #[inline]
    fn is_tunnel_or_virtual_v6(&self, addr_v6: SocketAddr) -> bool {
        let unmapped = unmap_v4_socket_addr(addr_v6);
        decode_stateless_tunnel_ula(addr_v6).is_some()
            || crate::transport_ula::is_easytier_virtual_ipv4(unmapped.ip())
            || self
                .tunnel_endpoint()
                .is_some_and(|t| t.resolve_virtual_ip(unmapped.ip()).is_some())
    }

    /// Returns the active physical remote `SocketAddr` when this client socket is currently
    /// transmitting over physical UDP (`None` when routed over ULA / EasyTier virtual IP).
    pub fn active_client_physical_peer(&self) -> Option<SocketAddr> {
        let canon = self.load_canonical_remote()?;
        let eff_v6 = self
            .load_peer_override()
            .and_then(|(l, t)| (l == canon).then_some(t))
            .unwrap_or(canon);
        (!self.is_tunnel_or_virtual_v6(eff_v6)).then(|| unmap_v4_socket_addr(eff_v6))
    }

    /// EasyTier may finish its own cross-WAN UDP punch during a rendezvous. Keep
    /// cross-WAN P2P stable, while allowing relayed links AND same-subnet LAN/hotspot
    /// EasyTier overlays to break out onto zero-encapsulation native physical LAN UDP.
    pub(crate) fn needs_physical_upgrade(&self, peer_id: u32) -> bool {
        peer_id != 0 && self.tunnel_endpoint().is_some_and(|pipe| {
            pipe.allows_physical_breakout()
                && match pipe.classify_peer_link(peer_id) {
                    Some((TransportLinkClass::MeteredRelay { .. }, _)) => true,
                    Some((TransportLinkClass::PunchedP2p, _)) => pipe
                        .peer_underlay_lan_ipv4(peer_id)
                        .is_some_and(crate::lan_discovery::local_lan_contains_ipv4),
                    _ => false,
                }
        })
    }

    #[inline]
    pub(crate) fn peer_is_same_lan_overlay(&self, peer_id: u32) -> bool {
        peer_id != 0
            && self.tunnel_endpoint().is_some_and(|pipe| {
                pipe.allows_physical_breakout()
                    && matches!(
                        pipe.classify_peer_link(peer_id),
                        Some((TransportLinkClass::PunchedP2p, _))
                    )
                    && pipe
                        .peer_underlay_lan_ipv4(peer_id)
                        .is_some_and(crate::lan_discovery::local_lan_contains_ipv4)
            })
    }

    #[inline]
    pub fn active_grace_physical_peer(&self) -> Option<SocketAddr> {
        self.load_grace_physical_v6().map(unmap_v4_socket_addr)
    }

    #[inline]
    fn load_grace_physical_v6(&self) -> Option<SocketAddr> {
        if !self.has_grace_physical.load(Ordering::Acquire) {
            return None;
        }
        let mut g = self.grace_physical_peer.lock().unwrap();
        if let Some((addr_v6, expiry)) = *g {
            if Instant::now() < expiry {
                return Some(addr_v6);
            }
            *g = None;
        }
        self.has_grace_physical.store(false, Ordering::Release);
        None
    }

    #[inline]
    fn resolve_client_os_rx_gate(
        &self,
        canonical: Option<SocketAddr>,
        override_pair: Option<(SocketAddr, SocketAddr)>,
    ) -> Option<ClientOsRxGate> {
        let canon = canonical?;
        let canon_is_tunnel = self.is_tunnel_or_virtual_v6(canon);
        let eff_v6 = override_pair
            .and_then(|(l, t)| (l == canon).then_some(t))
            .unwrap_or(canon);
        let active_phys_v6 = (!self.is_tunnel_or_virtual_v6(eff_v6)).then_some(eff_v6);
        let grace_phys_v6 = self
            .load_grace_physical_v6()
            .filter(|&gp| Some(gp) != active_phys_v6);
        Some(ClientOsRxGate {
            canon_is_tunnel,
            active_phys_v6,
            grace_phys_v6,
        })
    }

    pub fn overlay_addr(&self) -> SocketAddr {
        self.overlay_addr
    }

    pub(crate) fn sample_hops(&self, remote: Option<SocketAddr>) -> (Option<u32>,Option<u32>) {
        let bundle = self.os_bundles.load();
        if let Some(peer) = remote
            && !self.is_tunnel_or_virtual_v6(ensure_v6_socket_addr(peer)) {
            return bundle.active.hops.sample(peer);
        }
        bundle.active.hops.cancel();
        (None,None)
    }

    pub fn os_local_addr(&self) -> SocketAddr {
        self.os_bundles.load().active.primary_local_addr
    }

    pub fn set_peer_route_override(
        &self,
        logical_peer: SocketAddr,
        physical_target: Option<SocketAddr>,
    ) {
        let logical_v6 = ensure_v6_socket_addr(logical_peer);
        let canonical = self.load_canonical_remote();
        let mut g = self.peer_override.lock().unwrap();
        let prev_eff_v6 = canonical.map(|canon| {
            g.and_then(|(l, t)| (l == canon).then_some(t))
                .unwrap_or(canon)
        });
        let next = physical_target.map(ensure_v6_socket_addr)
            .filter(|&target| target != logical_v6)
            .map(|target| (logical_v6, target));
        let next_eff_v6 = canonical.map(|canon| {
            next.and_then(|(l, t)| (l == canon).then_some(t)).unwrap_or(canon)
        });

        // A reader can skip the override lock when the flag is false.
        // Publish the old RX grace address before enabling that fast path.
        if let Some(prev_v6) = prev_eff_v6
            && Some(prev_v6) != next_eff_v6
            && !self.is_tunnel_or_virtual_v6(prev_v6)
        {
            let mut grace_g = self.grace_physical_peer.lock().unwrap();
            *grace_g = Some((prev_v6, Instant::now() + PHYSICAL_RX_GRACE_WINDOW));
            self.has_grace_physical.store(true, Ordering::Release);
        }
        if let Some(next_v6) = next_eff_v6
            && Some(next_v6) != prev_eff_v6
            && !self.is_tunnel_or_virtual_v6(next_v6)
        {
            self.last_physical_rx_ns
                .store(filter_mono_ns(), Ordering::Release);
        }
        *g = next;
        self.has_peer_override.store(next.is_some(), Ordering::Release);
        drop(g);
        if let Some(eff_v6) = next_eff_v6
            && let Some(tun) = self.tunnel_endpoint()
        {
            let peer_opt = decode_stateless_tunnel_ula(eff_v6)
                .map(|(p, _)| p)
                .or_else(|| tun.resolve_virtual_ip(unmap_v4_socket_addr(eff_v6).ip()));
            if let Some(pid) = peer_opt {
                self.bind_client_tunnel_peer(pid);
            }
        }
        self.io_wakers.wake_all();
    }

    #[inline]
    fn classify_outbound_chunk(
        &self,
        is_client_uplink: bool,
        wire_epoch: u8,
        chunk: &[u8],
    ) -> TunnelTrafficClass {
        let prev_ep = self.last_seen_tx_epoch.swap(wire_epoch, Ordering::Relaxed);
        if prev_ep != wire_epoch {
            self.epoch_prio_packets_left
                .store(EPOCH_TRANSITION_PRIO_BURST, Ordering::Release);
        }
        let mut cur = self.epoch_prio_packets_left.load(Ordering::Relaxed);
        let mut prio_budget = false;
        while cur > 0 {
            match self.epoch_prio_packets_left.compare_exchange_weak(
                cur,
                cur - 1,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => {
                    prio_budget = true;
                    break;
                }
                Err(actual) => cur = actual,
            }
        }
        let track_a_reliable_active = self.pacing_guard.get().is_some_and(|p| {
            p.is_video_uni_cwnd_elevated() || p.is_video_uni_tail_ack_pending()
        });
        if prio_budget
            || is_client_uplink
            || track_a_reliable_active
            || chunk.first().is_some_and(|&b| (b & 0x80) != 0)
            || chunk.len() < REALTIME_SMALL_PACKET_MAX_BYTES
        {
            TunnelTrafficClass::RealtimeControlOrAudio
        } else {
            TunnelTrafficClass::LossyVideoBulk
        }
    }
    fn dispatch_transmit(&self, transmit: &Transmit) -> io::Result<()> {
        let dest_v6 = ensure_v6_socket_addr(transmit.destination);
        let actual_dst_v6 = match self.load_peer_override() {
            Some((logical, target)) if dest_v6 == logical => target,
            _ => dest_v6,
        };
        if let Some((dst_peer_id, dst_epoch)) = decode_stateless_tunnel_ula(actual_dst_v6) {
            let Some(tun) = self.tunnel_endpoint() else {
                return Err(io::Error::new(
                    io::ErrorKind::AddrNotAvailable,
                    "stateless tunnel ULA prohibited without attached InProcessTunnelEndpoint",
                ));
            };
            let sub_id = self.client_tunnel_sub_id.load(Ordering::Acquire);
            if sub_id != 0 {
                tun.bind_client_subscriber_peer(sub_id, dst_peer_id);
            }
            let is_client = self.is_client_uplink.load(Ordering::Acquire);
            let wire_epoch = if is_client {
                normalize_tunnel_epoch(self.tunnel_epoch.load(Ordering::Relaxed))
            } else {
                normalize_tunnel_epoch(dst_epoch)
            };
            let seg = transmit
                .segment_size
                .unwrap_or(transmit.contents.len())
                .max(1);
            for chunk in transmit.contents.chunks(seg) {
                let tc = self.classify_outbound_chunk(is_client, wire_epoch, chunk);
                tun.try_send_datagram(dst_peer_id, wire_epoch, tc, Bytes::copy_from_slice(chunk))?;
            }
            return Ok(());
        }

        let actual_unmapped = unmap_v4_socket_addr(actual_dst_v6);
        if let Some(tun) = self.tunnel_endpoint() {
            if let Some(dst_peer_id) = tun.resolve_virtual_ip(actual_unmapped.ip()) {
                let sub_id = self.client_tunnel_sub_id.load(Ordering::Acquire);
                if sub_id != 0 {
                    tun.bind_client_subscriber_peer(sub_id, dst_peer_id);
                }
                let is_client = self.is_client_uplink.load(Ordering::Acquire);
                let wire_epoch = normalize_tunnel_epoch(self.tunnel_epoch.load(Ordering::Relaxed));
                let seg = transmit
                    .segment_size
                    .unwrap_or(transmit.contents.len())
                    .max(1);
                for chunk in transmit.contents.chunks(seg) {
                    let tc = self.classify_outbound_chunk(is_client, wire_epoch, chunk);
                    tun.try_send_datagram(
                        dst_peer_id,
                        wire_epoch,
                        tc,
                        Bytes::copy_from_slice(chunk),
                    )?;
                }
                return Ok(());
            }
            if crate::transport_ula::is_easytier_virtual_ipv4(actual_unmapped.ip()) {
                return Err(io::Error::new(
                    io::ErrorKind::AddrNotAvailable,
                    "unmapped virtual mesh IPv4 prohibited on physical OS socket during route sync",
                ));
            }
        }
        if is_inproc_overlay_addr(actual_unmapped)
            && (LEGACY_OVERLAY_BUS.contains_key(&actual_unmapped)
                || EXTERNAL_SINK_ACTIVE.load(Ordering::Acquire))
        {
            let seg = transmit
                .segment_size
                .unwrap_or(transmit.contents.len())
                .max(1);
            for chunk in transmit.contents.chunks(seg) {
                let pkt = Bytes::copy_from_slice(chunk);
                if !inject_overlay_datagram(self.overlay_addr, actual_unmapped, pkt.clone())
                    && EXTERNAL_SINK_ACTIVE.load(Ordering::Acquire)
                    && let Some(sink) = EXTERNAL_OVERLAY_SINK.lock().ok().and_then(|g| g.clone())
                {
                    let _ = sink(self.overlay_addr, actual_unmapped, pkt);
                }
            }
            return Ok(());
        }

        self.os_bundles
            .load()
            .active
            .try_send_os(transmit, actual_dst_v6, actual_unmapped)
    }
}

impl AsyncUdpSocket for VibeHybridUdpSocket {
    fn max_receive_segments(&self) -> usize {
        // Quinn sizes each receive slot once, before polling. A physical
        // socket with UDP GRO may return many datagrams in one RecvMeta.
        // Forward its limit so the kernel does not truncate the batch.
        let snapshot = self.os_bundles.load();
        std::iter::once(&snapshot.active)
            .chain(snapshot.history.iter().flatten())
            .flat_map(|bundle| bundle.v4_sock.iter().chain(&bundle.v6_sock))
            .map(|(socket, _)| socket.max_receive_segments())
            .max()
            .unwrap_or(1)
            .max(1)
    }

    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        DualBundlePoller::new(self.os_bundles.clone(), self.io_wakers.clone())
    }

    fn try_send(&self, transmit: &Transmit) -> io::Result<()> {
        self.dispatch_transmit(transmit)?;
        self.debug_burst.record(transmit.destination,transmit.contents.len(),transmit.segment_size);
        Ok(())
    }

    fn poll_recv(
        &self,
        cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        if bufs.is_empty() || meta.is_empty() {
            return Poll::Ready(Ok(0));
        }
        self.io_wakers.register_recv(cx);
        let canonical = self.load_canonical_remote();
        let override_pair = self.load_peer_override();
        let client_gate = self.resolve_client_os_rx_gate(canonical, override_pair);
        let max_batch = bufs.len().min(meta.len());
        if let Some(tun) = self.tunnel_endpoint() {
            let n = drain_tunnel_batch(
                tun.as_ref(),
                self.client_tunnel_sub_id.load(Ordering::Acquire),
                &self.peer_epoch_filter,
                &self.prflx_filter,
                &self.last_tunnel_probe_reply_ns,
                canonical,
                cx,
                bufs,
                meta,
                max_batch,
            );
            if n > 0 {
                return Poll::Ready(Ok(n));
            }
        }
        if self.legacy_inbox_active.load(Ordering::Acquire) {
            let n = drain_legacy_inbox_batch(
                &self.legacy_inbox,
                canonical,
                override_pair,
                cx,
                bufs,
                meta,
                max_batch,
            );
            if n > 0 {
                return Poll::Ready(Ok(n));
            }
        }
        poll_recv_os_bundles(
            &self.os_bundles,
            &self.stun_limiter,
            &self.prflx_filter,
            canonical,
            override_pair,
            client_gate,
            &self.last_physical_rx_ns,
            cx,
            bufs,
            meta,
        )
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        let os_v6 = ensure_v6_socket_addr(self.os_local_addr());
        Ok(if os_v6.ip().is_unspecified() {
            self.abstract_v6_local_addr
        } else {
            os_v6
        })
    }

    fn may_fragment(&self) -> bool {
        false
    }
}
