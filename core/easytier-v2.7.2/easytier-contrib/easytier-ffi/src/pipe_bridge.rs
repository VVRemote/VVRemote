//! Zero-Pointer In-Process Capability Bridge binding `EasyTierRawPipe` into `vibe-quic-core`'s
//! `InProcessTunnelEndpoint` trait (`easytier_pipe_bind_vsp_server`).
//!
//! Uses `AtomicPeerLinkCache` (`Ordering::Acquire` single-`AtomicU64` read) for O(1) lock-free
//! `PunchedP2p` vs `MeteredRelay` classification and delegates the default relay ceiling
//! (`12,000 kbps`) to `vibe_quic_core::net_policy::VspMigrationPolicy::DEFAULT_RELAY_CEILING_KBPS`.

use std::ffi::c_int;
use std::io;
use std::net::IpAddr;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use vibe_quic_core::ffi_abr::attach_tunnel_to_server_handle;
use vibe_quic_core::net_policy::VspMigrationPolicy;
use vibe_quic_core::peer_rendezvous::{PeerRendezvousHandler, RpcFuture};
use vibe_quic_core::transport::{
    InProcessTunnelEndpoint, TransportLinkClass, TunnelTrafficClass,
};

use crate::android_diagnostics::guard_ffi_int;
use crate::pipe_endpoint::{
    EasyTierRawPipe, RawPeerLinkKind, active_default_raw_pipe, get_raw_pipe,
};

/// Strong-typed Rust adapter binding `EasyTierRawPipe` into `vibe-quic-core`'s
/// `InProcessTunnelEndpoint` capability trait inside a single Rust compilation graph.
pub struct EasyTierRawPipeBridge {
    pipe: Arc<EasyTierRawPipe>,
}

impl EasyTierRawPipeBridge {
    pub fn new(pipe: Arc<EasyTierRawPipe>) -> Arc<Self> {
        Arc::new(Self { pipe })
    }
}

impl InProcessTunnelEndpoint for EasyTierRawPipeBridge {
    fn install_peer_rendezvous(&self, handler: Arc<dyn PeerRendezvousHandler>) -> bool {
        crate::pipe_peer_rpc::install(&self.pipe, handler)
    }

    fn peer_rendezvous(&self, peer: u32, request: Vec<u8>) -> RpcFuture {
        crate::pipe_peer_rpc::exchange(self.pipe.clone(), peer, request)
    }

    fn supports_peer_rendezvous(&self) -> bool { true }

    fn record_rendezvous(&self, result:vibe_quic_core::peer_rendezvous::Startup) {
        *self.pipe.last_rendezvous.lock().unwrap_or_else(|e| e.into_inner())=Some(result);
    }

    fn traversal_scope(&self) -> (u64, bool) { self.pipe.updates.scope() }

    #[cfg(test)]
    fn loopback_mesh(&self) -> bool { self.pipe.isolated_mesh() }

    fn direct_only(&self) -> bool { self.pipe.strict_p2p_only() }

    fn allows_physical_breakout(&self) -> bool {
        self.pipe.allows_physical_breakout()
    }

    fn overlay_cost(&self, peer: u32) -> Option<u32> { self.pipe.overlay_cost(peer) }

    fn peer_underlay_lan_ipv4(&self, peer: u32) -> Option<std::net::Ipv4Addr> {
        self.pipe.peer_underlay_lan_ipv4(peer)
    }

    fn local_peer_id(&self) -> u32 {
        self.pipe.my_peer_id()
    }

    fn try_send_datagram(
        &self,
        dst_peer_id: u32,
        wire_path_epoch: u8,
        traffic_class: TunnelTrafficClass,
        payload: Bytes,
    ) -> io::Result<()> {
        self.pipe
            .try_send_vsp_frame_ex(dst_peer_id, wire_path_epoch, traffic_class, payload)
    }

    fn try_send_datagram_slice(
        &self,
        dst_peer_id: u32,
        wire_path_epoch: u8,
        traffic_class: TunnelTrafficClass,
        payload: &[u8],
    ) -> io::Result<()> {
        self.pipe
            .try_send_vsp_frame_slice(dst_peer_id, wire_path_epoch, traffic_class, payload)
    }

    fn poll_recv_datagram(&self, cx: &mut Context<'_>) -> Poll<Option<(u32, u8, Bytes)>> {
        self.pipe.poll_recv_vsp_frame_with_epoch(cx)
    }

    /// Lock-free O(1) atomic lookup via `EasyTierRawPipe::classify_peer_path_with_rtt`
    /// (zero `RwLock` read, zero `Vec<RawPeerPathSnapshot>` clone, zero `String` hostname clone).
    fn classify_peer_link(
        &self,
        dst_peer_id: u32,
    ) -> Option<(TransportLinkClass, Option<Duration>)> {
        let (kind, rtt_us) = self.pipe.classify_peer_path_with_rtt(dst_peer_id)?;
        let cls = match kind {
            RawPeerLinkKind::PunchedP2p => TransportLinkClass::PunchedP2p,
            RawPeerLinkKind::MeteredRelay => TransportLinkClass::MeteredRelay {
                ceiling_kbps: NonZeroU32::new(VspMigrationPolicy::DEFAULT_RELAY_CEILING_KBPS),
            },
        };
        Some((cls, rtt_us.map(Duration::from_micros)))
    }

    fn reachable_peers(&self) -> Vec<u32> {
        self.pipe.reachable_peer_ids()
    }

    fn resolve_virtual_ip(&self, ip: IpAddr) -> Option<u32> {
        self.pipe.resolve_virtual_ip(ip)
    }

    fn open_client_subscriber(&self) -> u64 {
        self.pipe.open_client_subscriber()
    }

    fn bind_client_subscriber_peer(&self, sub_id: u64, peer_id: u32) {
        self.pipe.bind_client_subscriber_peer(sub_id, peer_id);
    }

    fn close_client_subscriber(&self, sub_id: u64) {
        self.pipe.close_client_subscriber(sub_id);
    }

    fn poll_recv_client_datagram(
        &self,
        sub_id: u64,
        cx: &mut Context<'_>,
    ) -> Poll<Option<(u32, u8, Bytes)>> {
        self.pipe.poll_recv_client_vsp_frame_with_epoch(sub_id, cx)
    }

    fn probe_stun_roundtrip(
        &self,
        dst_peer_id: u32,
        tx_id: [u8; 12],
        req: Bytes,
        timeout: Duration,
    ) -> Option<(Bytes, u64)> {
        self.pipe
            .probe_stun_roundtrip(dst_peer_id, tx_id, req, timeout)
    }
}

/// Binds an active `EasyTierRawPipe` (`pipe_handle`, or `0` for active default pipe) directly
/// into a `VibeQuicServer` (`server_handle`) inside Rust memory with zero raw C pointers.
#[unsafe(no_mangle)]
pub extern "C" fn easytier_pipe_bind_vsp_server(
    server_handle: u64,
    pipe_handle: u64,
) -> c_int {
    guard_ffi_int("easytier_pipe_bind_vsp_server", || {
        if server_handle == 0 {
            return -1;
        }
        let pipe_opt = if pipe_handle == 0 {
            active_default_raw_pipe()
        } else {
            get_raw_pipe(pipe_handle)
        };
        let tunnel: Option<Arc<dyn InProcessTunnelEndpoint>> =
            pipe_opt.map(|p| EasyTierRawPipeBridge::new(p) as Arc<dyn InProcessTunnelEndpoint>);
        if attach_tunnel_to_server_handle(server_handle, tunnel) {
            0
        } else {
            -1
        }
    })
}
