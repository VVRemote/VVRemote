//! Bidirectional `P2P <-> Physical LAN` and `External A -> External B` path coordinator:
//! 1. Pre-binds the Ed25519-verified backup EasyTier `peer_id` on LAN-launched sessions so walking
//!    out of Wi-Fi onto 5G/hotspot cuts over to the overlay tunnel in `~250 ms` without dropping;
//! 2. Detects controller OS interface/route changes (`outbound_route_signature`), probing LAN first
//!    and rebinding physical UDP sockets immediately when switching between external networks.

use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use crate::client_handover::{SocketAdoption, migrate_handles_with_adopted_socket};
use crate::controller_route::ControllerRoute;
use crate::crypto_pair::{constant_time_eq_32, hex_decode_32};
use crate::dual_path_race::DualPathRaceController;
use crate::ffi_vsp_ext::is_physical_lan_peer;
use crate::lan_discovery::{
    discover_lan_hosts, enumerate_local_lan_ipv4s, outbound_route_signature,
};
use crate::nat_candidates::{CandidateKind, DirectCandidate};
use crate::net_policy::VspTraversalPolicy;
use crate::phys_net::bind_physical_udp_socket;
use crate::stun_mux::probe_stun_on_bound_socket;
use crate::transport::default_client_tunnel;

pub(crate) const LAN_SIG_POLL_INTERVAL_NS: u64 = 2_000 * 1_000_000;
pub(crate) const LAN_STALL_RETRY_INTERVAL_NS: u64 = 1_500 * 1_000_000;
pub(crate) const LAN_INITIAL_CHECK_DELAY_NS: u64 = 400 * 1_000_000;

// An idle desktop can be silent for much longer than the watchdog's first
// threshold. Only replace the existing LAN socket if it fails a round trip.
#[derive(Clone, Copy)]
pub(crate) struct LanAttempt {
    generation: u64,
    physical: Option<SocketAddr>,
    acks_before: Option<u64>,
}

impl LanAttempt {
    pub(crate) fn new(ctrl: &DualPathRaceController, physical: Option<SocketAddr>) -> Self {
        Self {
            generation: ctrl.handover_gen.load(Ordering::Acquire),
            physical,
            acks_before: None,
        }
    }

    pub(crate) fn current(
        &self,
        generation: u64,
        physical: Option<SocketAddr>,
        connection: &quinn::Connection,
    ) -> bool {
        generation == self.generation
            && physical == self.physical
            && self
                .acks_before
                .is_none_or(|acks| connection.stats().frame_rx.acks == acks)
    }

    pub(crate) fn still_current(&self, ctrl: &DualPathRaceController) -> bool {
        ctrl.connection.close_reason().is_none()
            && self.current(
                ctrl.handover_gen.load(Ordering::Acquire),
                ctrl.hybrid_socket.active_client_physical_peer(),
                &ctrl.connection,
            )
    }

    async fn needs_repair(&mut self, ctrl: &DualPathRaceController) -> bool {
        let conn = &ctrl.connection;
        self.acks_before = Some(conn.stats().frame_rx.acks);
        let wait_ms = (conn.rtt().as_millis() + 30).clamp(45, 120) as u64;
        // Empty QUIC datagrams elicit an ACK without changing the path, input
        // sequence, or media loss counters. A downlink packet alone cannot
        // rule out a broken uplink. Retry once for an isolated lost probe.
        for _ in 0..2 {
            if conn.send_datagram(bytes::Bytes::new()).is_err() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(wait_ms)).await;
            if !self.still_current(ctrl) {
                return false;
            }
        }
        self.still_current(ctrl)
    }
}

/// Scans the local physical LAN via `47998/udp` `VSPD1` beacon for the exact Ed25519-pinned host,
/// strictly rejecting loopback, virtual tunnel, and Clash Fake-IP addresses.
pub(crate) fn discover_pinned_lan_socket_addr(
    pinned_server_ed25519: [u8; 32],
    timeout: Duration,
) -> Option<SocketAddr> {
    if enumerate_local_lan_ipv4s().is_empty() {
        return None;
    }
    for found in discover_lan_hosts(timeout) {
        if found.source_ip.is_loopback() {
            continue;
        }
        let Ok(ann_pk) = hex_decode_32(&found.announcement.ed25519_pubkey_hex) else {
            continue;
        };
        if !constant_time_eq_32(&ann_pk, &pinned_server_ed25519) {
            continue;
        }
        let candidate = SocketAddr::new(found.source_ip, found.announcement.quic_port);
        if is_physical_lan_peer(candidate) {
            return Some(candidate);
        }
    }
    None
}

/// Discovers the pinned host on LAN and proves bidirectional reachability on its QUIC UDP port
/// (`47999/udp`) using a freshly bound physical NIC socket and an authenticated `76 B` `VP01` probe.
pub(crate) fn probe_verified_lan_socket(
    pinned_server_ed25519: [u8; 32],
    punch_token: u64,
    current_phys: Option<SocketAddr>,
    allow_same_addr_rebind: bool,
) -> Option<(UdpSocket, SocketAddr, u64, Option<u32>)> {
    if punch_token == 0 {
        return None;
    }
    let route = ControllerRoute::current().unwrap_or_default();
    if matches!(route, ControllerRoute::Socks5 { .. }) {
        return None;
    }
    let physical_if_index = match route {
        ControllerRoute::Direct { interface_index } => Some(interface_index),
        _ => None,
    };
    let lan_sa =
        discover_pinned_lan_socket_addr(pinned_server_ed25519, Duration::from_millis(180))?;
    if !allow_same_addr_rebind
        && current_phys.is_some_and(|cur| {
            cur.ip().to_canonical() == lan_sa.ip().to_canonical() && cur.port() == lan_sa.port()
        })
    {
        return None;
    }
    let sock = bind_physical_udp_socket(lan_sa.is_ipv6(), physical_if_index).ok()?;
    let reply =
        probe_stun_on_bound_socket(&sock, lan_sa, punch_token, Duration::from_millis(150)).ok()?;
    if !reply
        .prflx_echo
        .is_some_and(|echo| echo.punch_token == punch_token && (echo.flags & 0x80) != 0)
    {
        return None;
    }
    if reply
        .host_ed25519
        .is_some_and(|pk| !constant_time_eq_32(&pk, &pinned_server_ed25519))
    {
        return None;
    }
    let _ = sock.set_read_timeout(None);
    let _ = sock.set_write_timeout(None);
    Some((sock, lan_sa, reply.rtt_us, physical_if_index))
}

/// When a session started on physical LAN (`tunnel_server_peer_id == 0`), pre-resolves the host's
/// EasyTier `peer_id` via signed `VVD1` Peer RPC challenge-response so an abrupt Wi-Fi loss can
/// cut over atomically to the overlay tunnel in `~250 ms` instead of waiting for a 10s disconnect.
async fn bind_backup_tunnel_peer_if_needed(ctrl: &Arc<DualPathRaceController>) {
    if ctrl.tunnel_server_peer_id.load(Ordering::Acquire) != 0 {
        return;
    }
    let Some(pipe) = default_client_tunnel() else {
        return;
    };
    if !pipe.supports_peer_rendezvous() {
        return;
    }
    for pid in pipe.reachable_peers().into_iter().take(12) {
        if ctrl.connection.close_reason().is_some()
            || ctrl.tunnel_server_peer_id.load(Ordering::Acquire) != 0
        {
            return;
        }
        if let Ok(host_pk) = crate::peer_rendezvous::presence::discover(&*pipe, pid).await
            && constant_time_eq_32(&host_pk, &ctrl.pinned_server_ed25519)
        {
            if !ctrl
                .hybrid_socket
                .tunnel_endpoint()
                .is_some_and(|t| Arc::ptr_eq(&pipe, &t))
            {
                ctrl.hybrid_socket.attach_tunnel(Some(pipe.clone()));
            }
            ctrl.hybrid_socket.bind_client_tunnel_peer(pid);
            let _ = ctrl.tunnel_server_peer_id.compare_exchange(
                0,
                pid,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
            return;
        }
    }
}

pub(crate) async fn run_lan_direct_upgrade_attempt(
    ctrl: Arc<DualPathRaceController>,
    mut attempt: LanAttempt,
    allow_same_addr_rebind: bool,
    force_lan_probe: bool,
) {
    bind_backup_tunnel_peer_if_needed(&ctrl).await;

    let current_phys = attempt.physical;
    let prev_sig = ctrl.known_lan_signature();
    let Ok(observed_sig) = tokio::task::spawn_blocking(outbound_route_signature).await else {
        return;
    };
    if !attempt.still_current(&ctrl) || observed_sig == 0 {
        return;
    }
    let route_changed = prev_sig != 0 && observed_sig != prev_sig;
    if route_changed {
        crate::nat_rendezvous::invalidate_observations();
        // Route/address changes often arrive in a burst. Confirm the actual
        // outbound route off the media thread, and ignore a transient NIC.
        tokio::time::sleep(Duration::from_millis(100)).await;
        if tokio::task::spawn_blocking(outbound_route_signature)
            .await
            .ok()
            != Some(observed_sig)
            || !attempt.still_current(&ctrl)
        {
            return;
        }
    }
    ctrl.record_lan_signature(observed_sig);
    if !route_changed && !force_lan_probe {
        return;
    }
    // A second adapter changing the default route does not invalidate a
    // working LAN or hotspot. Check both directions before replacing it.
    if current_phys.is_some_and(is_physical_lan_peer)
        && (!(route_changed || allow_same_addr_rebind) || !attempt.needs_repair(&ctrl).await)
    {
        return;
    }

    let pinned = ctrl.pinned_server_ed25519;
    let token = ctrl.probe_punch_token();
    let Ok(hit_opt) = tokio::task::spawn_blocking(move || {
        probe_verified_lan_socket(
            pinned,
            token,
            current_phys,
            allow_same_addr_rebind || route_changed,
        )
    })
    .await
    else {
        return;
    };
    // A late ACK may arrive while discovery or endpoint verification runs.
    // Recheck here and under route_change before committing the socket.
    if !attempt.still_current(&ctrl) {
        return;
    }
    let Some((verified_sock, lan_addr, rtt_us, physical_if_index)) = hit_opt else {
        if route_changed && (attempt.acks_before.is_some() || attempt.needs_repair(&ctrl).await) {
            ctrl.rebind_for_external_route_change(attempt);
        }
        return;
    };

    crate::nat_rendezvous::invalidate_observations();
    let hint = ctrl.last_network_hint.load(Ordering::Acquire);
    if migrate_handles_with_adopted_socket(
        &ctrl.endpoint,
        &ctrl.hybrid_socket,
        ctrl.logical_server_addr,
        &ctrl.connection,
        &ctrl.pacing_handle,
        Some(&ctrl.reassembler),
        Some(&ctrl.rx_wakeup_notify),
        &ctrl.tw_arrival_tracker,
        &ctrl.e2e_analyzer,
        &ctrl.last_path_generation,
        &ctrl.handover_gen,
        ctrl.tunnel_server_peer_id.load(Ordering::Acquire),
        hint,
        Some(verified_sock),
        lan_addr,
        SocketAdoption::Lan(attempt),
    )
    .await
    .is_ok()
    {
        ctrl.note_lan_cutover_succeeded();
        let scope = tokio::task::spawn_blocking(move || {
            crate::nat_rendezvous::route_hint_scope(physical_if_index, hint)
        })
        .await
        .unwrap_or(1);
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.as_millis() as u64);
        crate::nat_rendezvous::GLOBAL_BREAKOUT_COORDINATOR
            .route_cache
            .remember(
                pinned,
                DirectCandidate {
                    addr: lan_addr,
                    kind: CandidateKind::LanDirect,
                    route_cost: 0,
                    probe_budget_ms: VspTraversalPolicy::DIRECT_RACE_DEFAULT_TIMEOUT_MS,
                },
                rtt_us,
                now_ms,
                scope,
            );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto_pair::VibeIdentity;
    use crate::endpoint::{VibeQuicClient, VibeQuicServer};
    use crate::protocol::PERM_ALL_DEFAULT;

    #[test]
    fn outbound_route_signature_is_deterministic_and_rejects_zero_token() {
        let s1 = outbound_route_signature();
        let s2 = outbound_route_signature();
        assert_eq!(s1, s2);
        assert!(probe_verified_lan_socket([0x55; 32], 0, None, false).is_none());
    }

    #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn desktop_overlay_repairs_once_per_current_os_change_without_rebinding_the_nic() {
        use crate::congestion::KeepAliveTier;
        use crate::ffi::{
            vibe_client_notify_path_handover_ex, vibe_client_pending_network_handover,
        };
        use crate::transport::{InMemoryTunnelPair, TransportLinkClass};

        let host = VibeIdentity::generate("overlay-host").unwrap();
        let viewer = VibeIdentity::generate("overlay-client").unwrap();
        let (server_tun, client_tun) =
            InMemoryTunnelPair::new_pair(7, 8, TransportLinkClass::PunchedP2p);
        let server = VibeQuicServer::bind_with_tunnel(
            "127.0.0.1:0".parse().unwrap(),
            host.clone(),
            crate::tests::build_test_bootstrap(),
            Some(server_tun),
        )
        .unwrap();
        server.authorize_ed25519_pubkey(viewer.ed25519_pubkey, PERM_ALL_DEFAULT);
        let client = Arc::new(
            VibeQuicClient::connect_pinned_over_tunnel(
                client_tun.clone(),
                7,
                &viewer,
                host.ed25519_pubkey,
                KeepAliveTier::ActiveStream,
            )
            .await
            .unwrap(),
        );
        let handle = crate::NEXT_HANDLE_ID.fetch_add(1, Ordering::Relaxed);
        crate::CLIENTS.insert(handle, client.clone());
        let ctrl = &client.dual_path_race;
        let poll = || vibe_client_pending_network_handover(handle);
        let notify = |epoch| unsafe {
            vibe_client_notify_path_handover_ex(handle, 0, epoch, std::ptr::null())
        };
        let rebinds = ctrl.hybrid_socket.physical_rebind_count();
        let before = ctrl.hybrid_socket.current_tunnel_epoch();
        assert_eq!(poll(), 0);
        let mut active = LanAttempt::new(ctrl, None);
        assert!(!active.needs_repair(ctrl).await);
        ctrl.rebind_for_external_route_change(active);
        assert_eq!(poll(), 0);
        // Drop the in-memory tunnel's packets without changing its P2P tier.
        client_tun.set_simulated_path_mtu(Some(0));
        tokio::time::sleep(Duration::from_millis(50)).await;
        let mut attempt = LanAttempt::new(ctrl, None);
        assert!(attempt.needs_repair(ctrl).await);
        ctrl.configure_stream(true);
        ctrl.rebind_for_external_route_change(attempt);
        let stale = poll();
        assert_ne!(stale, 0);
        ctrl.record_lan_signature(11);
        assert_eq!(poll(), 0);
        ctrl.rebind_for_external_route_change(attempt);
        let current = poll();
        assert_ne!(current, 0);
        assert_ne!(current, stale);
        assert_eq!(notify(stale), -1);
        assert_eq!(ctrl.hybrid_socket.current_tunnel_epoch(), before);
        assert_eq!(poll(), current);
        {
            let _busy = ctrl.hybrid_socket.route_change.lock().unwrap();
            assert_eq!(notify(current), -1);
            assert_eq!(poll(), current);
        }
        ctrl.breakout_in_flight.store(true, Ordering::Release);
        assert_eq!(poll(), 0);
        ctrl.breakout_in_flight.store(false, Ordering::Release);
        assert_eq!(poll(), current);
        assert_eq!(notify(current), 0);
        client_tun.set_simulated_path_mtu(None);
        let after = ctrl.hybrid_socket.current_tunnel_epoch();
        assert_ne!(after, before);
        assert_eq!(poll(), 0);
        assert_eq!(notify(current), -1);
        assert_eq!(ctrl.hybrid_socket.current_tunnel_epoch(), after);
        assert_eq!(ctrl.hybrid_socket.physical_rebind_count(), rebinds);
        assert_eq!(client.last_network_hint.load(Ordering::Acquire), 0);
        crate::CLIENTS.remove(&handle);
        assert_eq!(poll(), 0);
        assert_eq!(notify(current + 1), -1);
        client.close();
        server.shutdown();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn idle_lan_ack_cancels_same_address_repair_without_rotating_the_port() {
        let host = VibeIdentity::generate("lan-host").unwrap();
        let viewer = VibeIdentity::generate("lan-client").unwrap();
        let server = VibeQuicServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            host.clone(),
            crate::tests::build_test_bootstrap(),
        )
        .unwrap();
        server.authorize_ed25519_pubkey(viewer.ed25519_pubkey, PERM_ALL_DEFAULT);
        let client =
            VibeQuicClient::connect_pinned(server.local_addr(), &viewer, host.ed25519_pubkey)
                .await
                .unwrap();
        let ctrl = &client.dual_path_race;
        let peer = ctrl.hybrid_socket.active_client_physical_peer();
        assert!(peer.is_some_and(is_physical_lan_peer));
        let initial = LanAttempt::new(ctrl, peer);
        let rebinds = ctrl.hybrid_socket.physical_rebind_count();
        for _ in 0..3 {
            // Longer than the 110 ms LAN watchdog threshold, shorter than
            // QUIC's five-second keepalive. Do not require a video frame.
            tokio::time::sleep(Duration::from_millis(140)).await;
            let mut attempt = LanAttempt::new(ctrl, peer);
            assert!(!attempt.needs_repair(ctrl).await);
            assert!(ctrl.connection.stats().frame_rx.acks > attempt.acks_before.unwrap());
            assert!(!attempt.still_current(ctrl));
            assert!(initial.still_current(ctrl));
            ctrl.rebind_for_external_route_change(attempt);
            assert_eq!(ctrl.pending_overlay_repair(None), 0);
            assert_eq!(ctrl.hybrid_socket.physical_rebind_count(), rebinds);
        }
        // Stale discovery results cannot override a more recent handover,
        // even when the address happens to be the same after reconnection.
        assert!(!initial.current(initial.generation + 1, peer, &ctrl.connection));
        assert!(!initial.current(initial.generation, None, &ctrl.connection));
    }
}
