//! Physical UDP sockets live on the endpoint reactor. Preserve the active
//! dual-stack bundle and up to three old bundles for 3 s during migration.
//! Single-port STUN demux drains filtered batches to preserve readiness.
//! Keep synthetic addresses out of physical sockets. Suppress IP_PKTINFO
//! on unicast-bound sockets and retry without src_ip if an address leaves.
//! The controller video receive buffer follows an adopted socket.

use std::future::Future;
use std::io::{self, IoSliceMut};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use arc_swap::ArcSwap;
use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, Runtime as QuinnRuntime, default_runtime};

use crate::hop_sampler::HopSampler;
use crate::media_receive_window::ReceiveWindow;
use crate::net_policy::VspTraversalPolicy;
use crate::phys_net::suppress_windows_udp_connreset;
use crate::stun_mux::{PrflxProbeFilter, StunRateLimiter, try_handle_inbound_stun_packet_ex};
use crate::transport_overlay::{
    ClientOsRxGate, filter_and_normalize_os_recv_batch_ex, filter_mono_ns,
};
pub(crate) use crate::transport_poller::{DualBundlePoller, IoPollerWakers};
use crate::transport_ula::{
    ensure_v6_socket_addr, is_os_forbidden_synthetic_ip, unmap_v4_socket_addr,
};

pub const MAX_HISTORICAL_OS_BUNDLES: usize = 3;
pub const HISTORICAL_OS_SOCKET_TTL: Duration = Duration::from_secs(3);
pub const ACTIVE_SOCKET_MAX_SYNC_ERR_DRAIN: usize = 4;
pub const ACTIVE_SOCKET_ERR_BACKOFF: Duration = Duration::from_millis(10);
pub const BLOCKED_TX_NONE: u8 = 0;
pub const BLOCKED_TX_IPV4: u8 = 4;
pub const BLOCKED_TX_IPV6: u8 = 6;
const MAX_FILTERED_BATCH_DRAINS_PER_POLL: usize = 64;

#[inline]
pub(crate) fn is_transient_udp_recv_error(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::HostUnreachable
            | io::ErrorKind::Interrupted
    ) || matches!(
        err.raw_os_error(),
        Some(111 | 61 | 104 | 54 | 113 | 65 | 10054 | 10052 | 10061 | 10065)
    )
}

#[inline]
fn configure_server_udp_buffers(std_sock: &std::net::UdpSocket) {
    #[cfg(any(
        windows,
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple"
    ))]
    {
        let sr = socket2::SockRef::from(std_sock);
        for target in [1024 * 1024usize, 512 * 1024] {
            if sr.send_buffer_size().unwrap_or(0) < target
                && sr.set_send_buffer_size(target).is_ok()
            {
                break;
            }
        }
        for target in [1024 * 1024usize, 512 * 1024] {
            if sr.recv_buffer_size().unwrap_or(0) < target
                && sr.set_recv_buffer_size(target).is_ok()
            {
                break;
            }
        }
    }
    #[cfg(not(any(
        windows,
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple"
    )))]
    let _ = std_sock;
}

fn bind_only_v6_udp_socket(port: u16) -> io::Result<std::net::UdpSocket> {
    #[cfg(any(
        windows,
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple"
    ))]
    {
        let sock = socket2::Socket::new(
            socket2::Domain::IPV6,
            socket2::Type::DGRAM,
            Some(socket2::Protocol::UDP),
        )?;
        let _ = sock.set_only_v6(true);
        let addr = SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), port);
        sock.bind(&addr.into())?;
        Ok(sock.into())
    }
    #[cfg(not(any(
        windows,
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple"
    )))]
    {
        std::net::UdpSocket::bind(SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), port))
    }
}

#[inline]
fn wrap_std_udp_socket(
    runtime: &dyn QuinnRuntime,
    std_sock: std::net::UdpSocket,
    window: Option<&ReceiveWindow>,
    hops: &mut HopSampler,
    pairing_network: Option<u64>,
) -> io::Result<(Arc<dyn AsyncUdpSocket>, SocketAddr)> {
    suppress_windows_udp_connreset(&std_sock);
    if let Some(network) = pairing_network {
        crate::phys_net::bind_pairing_socket(&std_sock, network)?;
    } else {
        crate::phys_net::bind_socket_to_android_active_network(&std_sock);
    }
    std_sock.set_nonblocking(true)?;
    let addr = std_sock.local_addr()?;
    if let Some(window) = window {
        window.attach(&std_sock);
    } else {
        configure_server_udp_buffers(&std_sock);
    }
    hops.attach(&std_sock, addr);
    Ok((runtime.wrap_udp_socket(std_sock)?, addr))
}

fn arm_active_err_backoff_waker(
    in_backoff: &AtomicBool,
    backoff_slot: &Mutex<Option<Pin<Box<tokio::time::Sleep>>>>,
    cx: &mut Context<'_>,
) {
    let _rt_enter = tokio::runtime::Handle::try_current()
        .err()
        .map(|_| crate::vibe_runtime().enter());
    let mut guard = backoff_slot.lock().unwrap();
    let deadline = tokio::time::Instant::now() + ACTIVE_SOCKET_ERR_BACKOFF;
    let timer = guard.get_or_insert_with(|| Box::pin(tokio::time::sleep_until(deadline)));
    timer.as_mut().reset(deadline);
    in_backoff.store(timer.as_mut().poll(cx).is_pending(), Ordering::Release);
}

fn refresh_active_err_backoff_waker(
    in_backoff: &AtomicBool,
    backoff_slot: &Mutex<Option<Pin<Box<tokio::time::Sleep>>>>,
    cx: &mut Context<'_>,
) -> bool {
    let _rt_enter = tokio::runtime::Handle::try_current()
        .err()
        .map(|_| crate::vibe_runtime().enter());
    let mut guard = backoff_slot.lock().unwrap();
    if let Some(ref mut timer) = *guard {
        if timer.as_mut().poll(cx).is_pending() {
            return true;
        }
        *guard = None;
    }
    in_backoff.store(false, Ordering::Release);
    false
}

pub(crate) struct DualOsUdpBundle {
    pub hops: Arc<HopSampler>,
    pub v4_sock: Option<(Arc<dyn AsyncUdpSocket>, SocketAddr)>,
    pub v6_sock: Option<(Arc<dyn AsyncUdpSocket>, SocketAddr)>,
    pub primary_local_addr: SocketAddr,
    pub created_at: Instant,
    pub v4_dead: AtomicBool,
    pub v6_dead: AtomicBool,
    pub blocked_tx_family: AtomicU8,
    pub v4_in_backoff: AtomicBool,
    pub v6_in_backoff: AtomicBool,
    v4_err_backoff: Mutex<Option<Pin<Box<tokio::time::Sleep>>>>,
    v6_err_backoff: Mutex<Option<Pin<Box<tokio::time::Sleep>>>>,
}

impl DualOsUdpBundle {
    fn new_bundle(
        v4_sock: Option<(Arc<dyn AsyncUdpSocket>, SocketAddr)>,
        v6_sock: Option<(Arc<dyn AsyncUdpSocket>, SocketAddr)>,
        primary_local_addr: SocketAddr,
        created_at: Instant,
        hops: HopSampler,
    ) -> Arc<Self> {
        Arc::new(Self {
            hops: Arc::new(hops),
            v4_sock,
            v6_sock,
            primary_local_addr,
            created_at,
            v4_dead: AtomicBool::new(false),
            v6_dead: AtomicBool::new(false),
            blocked_tx_family: AtomicU8::new(BLOCKED_TX_NONE),
            v4_in_backoff: AtomicBool::new(false),
            v6_in_backoff: AtomicBool::new(false),
            v4_err_backoff: Mutex::new(None),
            v6_err_backoff: Mutex::new(None),
        })
    }

    #[cfg(test)]
    pub fn bind(bind_addr: SocketAddr) -> io::Result<Arc<Self>> {
        let h = tokio::runtime::Handle::try_current()
            .unwrap_or_else(|_| crate::vibe_runtime().handle().clone());
        Self::bind_on(&h, bind_addr, None)
    }

    pub fn bind_on(
        io_runtime: &tokio::runtime::Handle,
        bind_addr: SocketAddr,
        window: Option<&ReceiveWindow>,
    ) -> io::Result<Arc<Self>> {
        Self::bind_on_network(io_runtime, bind_addr, window, None)
    }

    pub fn bind_on_network(
        io_runtime: &tokio::runtime::Handle,
        bind_addr: SocketAddr,
        window: Option<&ReceiveWindow>,
        pairing_network: Option<u64>,
    ) -> io::Result<Arc<Self>> {
        let _rt_enter = io_runtime.enter();
        let mut hops = HopSampler::default();
        let runtime = default_runtime()
            .ok_or_else(|| io::Error::other("no active tokio runtime for quinn"))?;
        let now = Instant::now();

        if bind_addr.ip().is_unspecified() {
            let req_port = bind_addr.port();
            let v4_res = std::net::UdpSocket::bind(SocketAddr::new(
                IpAddr::V4(Ipv4Addr::UNSPECIFIED),
                req_port,
            ))
            .and_then(|s| {
                wrap_std_udp_socket(runtime.as_ref(), s, window, &mut hops, pairing_network)
            });
            let preferred_v6_port = match (&v4_res, req_port) {
                (Ok((_, a4)), 0) => a4.port(),
                _ => req_port,
            };
            let v6_res = bind_only_v6_udp_socket(preferred_v6_port)
                .or_else(|e| {
                    if req_port == 0 && preferred_v6_port != 0 {
                        bind_only_v6_udp_socket(0)
                    } else {
                        Err(e)
                    }
                })
                .and_then(|s| {
                    wrap_std_udp_socket(runtime.as_ref(), s, window, &mut hops, pairing_network)
                });
            let (v4_sock, v6_sock) = match (v4_res, v6_res) {
                (Ok(v4), Ok(v6)) => (Some(v4), Some(v6)),
                (Ok(v4), Err(_)) if !bind_addr.is_ipv6() => (Some(v4), None),
                (Err(_), Ok(v6)) if bind_addr.is_ipv6() => (None, Some(v6)),
                (Err(e), _) => return Err(e),
                (_, Err(e)) => return Err(e),
            };
            let primary = if bind_addr.is_ipv6() {
                v6_sock.as_ref().or(v4_sock.as_ref()).unwrap().1
            } else {
                v4_sock.as_ref().or(v6_sock.as_ref()).unwrap().1
            };
            return Ok(Self::new_bundle(v4_sock, v6_sock, primary, now, hops));
        }

        let (wrapped, os_local_addr) = wrap_std_udp_socket(
            runtime.as_ref(),
            std::net::UdpSocket::bind(bind_addr)?,
            window,
            &mut hops,
            pairing_network,
        )?;
        let (v4_sock, v6_sock) = if os_local_addr.is_ipv4() {
            (Some((wrapped, os_local_addr)), None)
        } else {
            (None, Some((wrapped, os_local_addr)))
        };
        Ok(Self::new_bundle(v4_sock, v6_sock, os_local_addr, now, hops))
    }

    /// Adopts a pre-punched physical `std::net::UdpSocket` onto `io_runtime` (preserving its exact
    /// NAT pinhole port) and pairs it with an auxiliary sibling-family socket for dual-stack handover.
    pub fn from_adopted_socket_on(
        io_runtime: &tokio::runtime::Handle,
        std_sock: std::net::UdpSocket,
        window: Option<&ReceiveWindow>,
    ) -> io::Result<Arc<Self>> {
        let _rt_enter = io_runtime.enter();
        let mut hops = HopSampler::default();
        let runtime = default_runtime()
            .ok_or_else(|| io::Error::other("no active tokio runtime for quinn"))?;
        let (wrapped, adopted_addr) =
            wrap_std_udp_socket(runtime.as_ref(), std_sock, window, &mut hops, None)?;
        let now = Instant::now();
        if adopted_addr.is_ipv4() {
            let sibling_v6 = bind_only_v6_udp_socket(0)
                .and_then(|s| wrap_std_udp_socket(runtime.as_ref(), s, window, &mut hops, None))
                .ok();
            Ok(Self::new_bundle(
                Some((wrapped, adopted_addr)),
                sibling_v6,
                adopted_addr,
                now,
                hops,
            ))
        } else {
            let sibling_v4 =
                std::net::UdpSocket::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0))
                    .and_then(|s| wrap_std_udp_socket(runtime.as_ref(), s, window, &mut hops, None))
                    .ok();
            Ok(Self::new_bundle(
                sibling_v4,
                Some((wrapped, adopted_addr)),
                adopted_addr,
                now,
                hops,
            ))
        }
    }

    #[cfg(test)]
    pub(crate) fn from_custom_sockets_for_test(
        v4_sock: Option<(Arc<dyn AsyncUdpSocket>, SocketAddr)>,
        v6_sock: Option<(Arc<dyn AsyncUdpSocket>, SocketAddr)>,
        primary_local_addr: SocketAddr,
        created_at: Instant,
    ) -> Arc<Self> {
        Self::new_bundle(
            v4_sock,
            v6_sock,
            primary_local_addr,
            created_at,
            HopSampler::default(),
        )
    }

    #[inline]
    pub fn try_send_os(
        &self,
        transmit: &Transmit,
        actual_dst_v6: SocketAddr,
        actual_unmapped: SocketAddr,
    ) -> io::Result<()> {
        if is_os_forbidden_synthetic_ip(actual_unmapped.ip())
            || is_os_forbidden_synthetic_ip(actual_dst_v6.ip())
        {
            return Err(io::Error::new(
                io::ErrorKind::AddrNotAvailable,
                "synthetic overlay/tunnel ULA address forbidden on OS kernel socket",
            ));
        }
        let (target_sock, bound_ip, os_dst, is_v4_sock) = match actual_unmapped {
            SocketAddr::V4(v4_dst) => {
                if let Some((ref s4, b4)) = self.v4_sock {
                    (s4, b4.ip(), SocketAddr::V4(v4_dst), true)
                } else if let Some((ref s6, b6)) = self.v6_sock {
                    (s6, b6.ip(), actual_dst_v6, false)
                } else {
                    return Err(io::Error::new(
                        io::ErrorKind::AddrNotAvailable,
                        "no UDP socket",
                    ));
                }
            }
            SocketAddr::V6(v6_dst) => {
                if let Some((ref s6, b6)) = self.v6_sock {
                    (s6, b6.ip(), SocketAddr::V6(v6_dst), false)
                } else {
                    return Err(io::Error::new(
                        io::ErrorKind::AddrNotAvailable,
                        "IPv6 destination requires IPv6 socket",
                    ));
                }
            }
        };
        let clean_src_ip = if !bound_ip.is_unspecified() {
            None
        } else {
            transmit
                .src_ip
                .filter(|&ip| !is_os_forbidden_synthetic_ip(ip))
                .and_then(|ip| match (is_v4_sock, ip) {
                    (true, IpAddr::V4(v4)) => Some(IpAddr::V4(v4)),
                    (true, IpAddr::V6(v6)) => v6.to_ipv4_mapped().map(IpAddr::V4),
                    (false, IpAddr::V6(v6))
                        if v6.to_ipv4_mapped().is_none()
                            && !v6.is_loopback()
                            && !v6.is_unicast_link_local() =>
                    {
                        Some(IpAddr::V6(v6))
                    }
                    (false, _) => None,
                })
        };
        let family_tag = if is_v4_sock {
            BLOCKED_TX_IPV4
        } else {
            BLOCKED_TX_IPV6
        };
        let mut res = target_sock.try_send(&Transmit {
            destination: os_dst,
            ecn: transmit.ecn,
            contents: transmit.contents,
            segment_size: transmit.segment_size,
            src_ip: clean_src_ip,
        });
        if let Err(ref e) = res
            && clean_src_ip.is_some()
            && e.kind() != io::ErrorKind::WouldBlock
        {
            res = target_sock.try_send(&Transmit {
                destination: os_dst,
                ecn: transmit.ecn,
                contents: transmit.contents,
                segment_size: transmit.segment_size,
                src_ip: None,
            });
        }
        match res {
            Ok(()) => {
                let _ = self.blocked_tx_family.compare_exchange(
                    family_tag,
                    BLOCKED_TX_NONE,
                    Ordering::AcqRel,
                    Ordering::Relaxed,
                );
                Ok(())
            }
            Err(e) => {
                if e.kind() == io::ErrorKind::WouldBlock {
                    self.blocked_tx_family.store(family_tag, Ordering::Release);
                }
                Err(e)
            }
        }
    }

    #[inline]
    pub fn all_sub_sockets_dead(&self) -> bool {
        (self.v4_sock.is_none() || self.v4_dead.load(Ordering::Acquire))
            && (self.v6_sock.is_none() || self.v6_dead.load(Ordering::Acquire))
    }

    #[inline]
    pub fn is_dead_or_expired_historical(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.created_at) > HISTORICAL_OS_SOCKET_TTL
            || self.all_sub_sockets_dead()
    }

    fn poll_sub_socket(
        sock: &dyn AsyncUdpSocket,
        cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
        is_historical: bool,
        sub_dead_flag: &AtomicBool,
        in_backoff: &AtomicBool,
        err_backoff: &Mutex<Option<Pin<Box<tokio::time::Sleep>>>>,
    ) -> Poll<io::Result<usize>> {
        if !is_historical
            && in_backoff.load(Ordering::Acquire)
            && refresh_active_err_backoff_waker(in_backoff, err_backoff, cx)
        {
            return Poll::Pending;
        }
        let mut sync_fatal_errs = 0usize;
        let mut transient_drains = 0usize;
        loop {
            match sock.poll_recv(cx, bufs, meta) {
                Poll::Ready(Ok(0)) => {
                    transient_drains += 1;
                    if transient_drains >= 64 {
                        arm_active_err_backoff_waker(in_backoff, err_backoff, cx);
                        return Poll::Pending;
                    }
                }
                Poll::Ready(Ok(n)) => return Poll::Ready(Ok(n)),
                Poll::Ready(Err(e)) if is_transient_udp_recv_error(&e) => {
                    transient_drains += 1;
                    if transient_drains >= 64 {
                        arm_active_err_backoff_waker(in_backoff, err_backoff, cx);
                        return Poll::Pending;
                    }
                }
                Poll::Ready(Err(_)) if is_historical => {
                    sub_dead_flag.store(true, Ordering::Release);
                    return Poll::Pending;
                }
                Poll::Ready(Err(_)) => {
                    sync_fatal_errs += 1;
                    if sync_fatal_errs >= ACTIVE_SOCKET_MAX_SYNC_ERR_DRAIN {
                        arm_active_err_backoff_waker(in_backoff, err_backoff, cx);
                        return Poll::Pending;
                    }
                }
                Poll::Pending => return Poll::Pending,
            }
        }
    }

    pub fn poll_recv_ex(
        &self,
        cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
        is_historical: bool,
        now: Instant,
    ) -> Poll<io::Result<usize>> {
        if is_historical {
            if now.saturating_duration_since(self.created_at) > HISTORICAL_OS_SOCKET_TTL {
                self.v4_dead.store(true, Ordering::Release);
                self.v6_dead.store(true, Ordering::Release);
                return Poll::Pending;
            }
            if self.all_sub_sockets_dead() {
                return Poll::Pending;
            }
        }
        if !is_historical {
            self.hops.before_receive();
        }
        if let Some((ref s4, _)) = self.v4_sock
            && (!is_historical || !self.v4_dead.load(Ordering::Acquire))
            && let Poll::Ready(Ok(n)) = Self::poll_sub_socket(
                s4.as_ref(),
                cx,
                bufs,
                meta,
                is_historical,
                &self.v4_dead,
                &self.v4_in_backoff,
                &self.v4_err_backoff,
            )
        {
            return Poll::Ready(Ok(n));
        }
        if let Some((ref s6, _)) = self.v6_sock
            && (!is_historical || !self.v6_dead.load(Ordering::Acquire))
            && let Poll::Ready(Ok(n)) = Self::poll_sub_socket(
                s6.as_ref(),
                cx,
                bufs,
                meta,
                is_historical,
                &self.v6_dead,
                &self.v6_in_backoff,
                &self.v6_err_backoff,
            )
        {
            return Poll::Ready(Ok(n));
        }
        Poll::Pending
    }
}

pub(crate) struct OsBundleSnapshot {
    pub active: Arc<DualOsUdpBundle>,
    pub history: [Option<Arc<DualOsUdpBundle>>; MAX_HISTORICAL_OS_BUNDLES],
    pub rebind_gen: u64,
}

impl OsBundleSnapshot {
    pub fn new(initial: Arc<DualOsUdpBundle>) -> Self {
        Self {
            active: initial,
            history: [None, None, None],
            rebind_gen: 0,
        }
    }

    pub fn rebind_with(
        &self,
        prev_active: Arc<DualOsUdpBundle>,
        fresh: Arc<DualOsUdpBundle>,
        now: Instant,
    ) -> Self {
        prev_active.hops.cancel();
        let retired = Arc::new(DualOsUdpBundle {
            hops: prev_active.hops.clone(),
            v4_sock: prev_active.v4_sock.clone(),
            v6_sock: prev_active.v6_sock.clone(),
            primary_local_addr: prev_active.primary_local_addr,
            created_at: now,
            v4_dead: AtomicBool::new(prev_active.v4_dead.load(Ordering::Acquire)),
            v6_dead: AtomicBool::new(prev_active.v6_dead.load(Ordering::Acquire)),
            blocked_tx_family: AtomicU8::new(BLOCKED_TX_NONE),
            v4_in_backoff: AtomicBool::new(false),
            v6_in_backoff: AtomicBool::new(false),
            v4_err_backoff: Mutex::new(None),
            v6_err_backoff: Mutex::new(None),
        });
        let mut next_hist: [Option<Arc<DualOsUdpBundle>>; MAX_HISTORICAL_OS_BUNDLES] =
            [None, None, None];
        let mut slot = 0usize;
        if !retired.is_dead_or_expired_historical(now) {
            next_hist[slot] = Some(retired);
            slot += 1;
        }
        for h in self.history.iter().flatten() {
            if slot >= MAX_HISTORICAL_OS_BUNDLES {
                break;
            }
            if !h.is_dead_or_expired_historical(now) {
                next_hist[slot] = Some(h.clone());
                slot += 1;
            }
        }
        Self {
            active: fresh,
            history: next_hist,
            rebind_gen: self.rebind_gen.wrapping_add(1),
        }
    }

    #[inline]
    pub fn has_dead_or_expired_history(&self, now: Instant) -> bool {
        self.history
            .iter()
            .flatten()
            .any(|b| b.is_dead_or_expired_historical(now))
    }

    pub fn pruned(&self, now: Instant) -> Self {
        let mut next_hist: [Option<Arc<DualOsUdpBundle>>; MAX_HISTORICAL_OS_BUNDLES] =
            [None, None, None];
        let mut slot = 0usize;
        for h in self.history.iter().flatten() {
            if !h.is_dead_or_expired_historical(now) && slot < MAX_HISTORICAL_OS_BUNDLES {
                next_hist[slot] = Some(h.clone());
                slot += 1;
            }
        }
        Self {
            active: self.active.clone(),
            history: next_hist,
            rebind_gen: self.rebind_gen,
        }
    }
}

/// Intercepts RFC 5389 STUN packets (`(pkt[0] & 0xC0) == 0x00`) in-place on physical OS receive batches,
/// responding with zero-alloc stack `0x0101` packets (`<= 200 pps`) and compacting out STUN frames before QUIC.
#[allow(clippy::too_many_arguments)]
fn process_os_recv_batch(
    tx_bundle: &DualOsUdpBundle,
    stun_limiter: &StunRateLimiter,
    prflx_filter: &PrflxProbeFilter,
    canonical: Option<SocketAddr>,
    override_pair: Option<(SocketAddr, SocketAddr)>,
    client_gate: Option<ClientOsRxGate>,
    last_physical_rx_ns: &AtomicU64,
    bufs: &mut [IoSliceMut<'_>],
    meta: &mut [RecvMeta],
    n: usize,
) -> usize {
    let mut stun_resp = [0u8; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
    let mut write_idx = 0usize;
    for read_idx in 0..n {
        let mut pkt_len = meta[read_idx].len.min(bufs[read_idx].len());
        let peer_unmapped = unmap_v4_socket_addr(meta[read_idx].addr);
        let stride = meta[read_idx].stride;
        if stride > 0 && pkt_len > stride {
            let mut seg_start = 0usize;
            let mut kept_len = 0usize;
            while seg_start < pkt_len {
                let seg_end = (seg_start + stride).min(pkt_len);
                let seg_len = seg_end - seg_start;
                let mut matched_outbound_stun = false;
                if seg_len >= VspTraversalPolicy::STUN_HEADER_BYTES
                    && (bufs[read_idx][seg_start] & 0xC0) == 0x00
                    && let Some(resp_opt) = try_handle_inbound_stun_packet_ex(
                        &bufs[read_idx][seg_start..seg_end],
                        peer_unmapped,
                        stun_limiter,
                        prflx_filter,
                        &mut stun_resp,
                        &mut matched_outbound_stun,
                    )
                {
                    if matched_outbound_stun {
                        let peer_v6 = ensure_v6_socket_addr(peer_unmapped);
                        let matches_active_host = match client_gate {
                            Some(g) => g.active_phys_v6 == Some(peer_v6),
                            None => true,
                        };
                        if matches_active_host {
                            last_physical_rx_ns.store(filter_mono_ns(), Ordering::Release);
                        }
                    }
                    if let Some(resp_len) = resp_opt {
                        let dst_v6 = ensure_v6_socket_addr(peer_unmapped);
                        let _ = tx_bundle.try_send_os(
                            &Transmit {
                                destination: dst_v6,
                                ecn: None,
                                contents: &stun_resp[..resp_len],
                                segment_size: None,
                                src_ip: meta[read_idx].dst_ip,
                            },
                            dst_v6,
                            peer_unmapped,
                        );
                    }
                } else {
                    if kept_len != seg_start {
                        bufs[read_idx].copy_within(seg_start..seg_end, kept_len);
                    }
                    kept_len += seg_len;
                }
                seg_start = seg_end;
            }
            if kept_len == 0 {
                continue;
            }
            pkt_len = kept_len;
            meta[read_idx].len = kept_len;
            if kept_len <= stride {
                meta[read_idx].stride = kept_len;
            }
        } else {
            let mut matched_outbound_stun = false;
            if pkt_len >= VspTraversalPolicy::STUN_HEADER_BYTES
                && (bufs[read_idx][0] & 0xC0) == 0x00
                && let Some(resp_opt) = try_handle_inbound_stun_packet_ex(
                    &bufs[read_idx][..pkt_len],
                    peer_unmapped,
                    stun_limiter,
                    prflx_filter,
                    &mut stun_resp,
                    &mut matched_outbound_stun,
                )
            {
                if matched_outbound_stun {
                    let peer_v6 = ensure_v6_socket_addr(peer_unmapped);
                    let matches_active_host = match client_gate {
                        Some(g) => g.active_phys_v6 == Some(peer_v6),
                        None => true,
                    };
                    if matches_active_host {
                        last_physical_rx_ns.store(filter_mono_ns(), Ordering::Release);
                    }
                }
                if let Some(resp_len) = resp_opt {
                    let dst_v6 = ensure_v6_socket_addr(peer_unmapped);
                    let _ = tx_bundle.try_send_os(
                        &Transmit {
                            destination: dst_v6,
                            ecn: None,
                            contents: &stun_resp[..resp_len],
                            segment_size: None,
                            src_ip: meta[read_idx].dst_ip,
                        },
                        dst_v6,
                        peer_unmapped,
                    );
                }
                continue;
            }
        }
        if write_idx != read_idx {
            let copy_len = pkt_len.min(bufs[write_idx].len());
            let (left, right) = bufs.split_at_mut(read_idx);
            left[write_idx][..copy_len].copy_from_slice(&right[0][..copy_len]);
            meta[write_idx] = meta[read_idx];
            meta[write_idx].len = copy_len;
        }
        write_idx += 1;
    }
    if write_idx == 0 {
        0
    } else {
        filter_and_normalize_os_recv_batch_ex(
            bufs,
            meta,
            write_idx,
            canonical,
            override_pair,
            client_gate,
            Some(last_physical_rx_ns),
        )
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn poll_recv_os_bundles(
    os_bundles: &ArcSwap<OsBundleSnapshot>,
    stun_limiter: &StunRateLimiter,
    prflx_filter: &PrflxProbeFilter,
    canonical: Option<SocketAddr>,
    override_pair: Option<(SocketAddr, SocketAddr)>,
    client_gate: Option<ClientOsRxGate>,
    last_physical_rx_ns: &AtomicU64,
    cx: &mut Context,
    bufs: &mut [IoSliceMut<'_>],
    meta: &mut [RecvMeta],
) -> Poll<io::Result<usize>> {
    let now = Instant::now();
    let snap = os_bundles.load();
    let mut filtered_drains = 0usize;
    loop {
        match snap.active.poll_recv_ex(cx, bufs, meta, false, now) {
            Poll::Ready(Ok(n)) if n > 0 => {
                let kept = process_os_recv_batch(
                    &snap.active,
                    stun_limiter,
                    prflx_filter,
                    canonical,
                    override_pair,
                    client_gate,
                    last_physical_rx_ns,
                    bufs,
                    meta,
                    n,
                );
                if kept > 0 {
                    return Poll::Ready(Ok(kept));
                }
                filtered_drains += 1;
                if filtered_drains >= MAX_FILTERED_BATCH_DRAINS_PER_POLL {
                    cx.waker().wake_by_ref();
                    return Poll::Pending;
                }
            }
            Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
            _ => break,
        }
    }
    for prev in snap.history.iter().flatten() {
        while let Poll::Ready(Ok(n)) = prev.poll_recv_ex(cx, bufs, meta, true, now) {
            if n == 0 {
                break;
            }
            let kept = process_os_recv_batch(
                prev,
                stun_limiter,
                prflx_filter,
                canonical,
                override_pair,
                client_gate,
                last_physical_rx_ns,
                bufs,
                meta,
                n,
            );
            if kept > 0 {
                return Poll::Ready(Ok(kept));
            }
            filtered_drains += 1;
            if filtered_drains >= MAX_FILTERED_BATCH_DRAINS_PER_POLL {
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
        }
    }
    let needs_prune = snap.has_dead_or_expired_history(now);
    drop(snap);
    if needs_prune {
        os_bundles.rcu(|cur| cur.pruned(now));
    }
    Poll::Pending
}
