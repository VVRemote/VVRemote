//! Bidirectional `P2P <-> Physical LAN` and `External A -> External B` path coordinator:
//! 1. Pre-binds the Ed25519-verified backup EasyTier `peer_id` on LAN-launched sessions so walking
//!    out of Wi-Fi onto 5G/hotspot cuts over to the overlay tunnel in `~250 ms` without dropping;
//! 2. Detects controller OS interface/route changes (`outbound_route_signature`), probing LAN first
//!    and rebinding physical UDP sockets immediately when switching between external networks.

use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use crate::client_handover::migrate_handles_with_adopted_socket;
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
    current_phys: Option<SocketAddr>,
    allow_same_addr_rebind: bool,
    force_lan_probe: bool,
) {
    bind_backup_tunnel_peer_if_needed(&ctrl).await;

    let initial_gen = ctrl.handover_gen.load(Ordering::Acquire);
    let pinned = ctrl.pinned_server_ed25519;
    let token = ctrl.probe_punch_token();
    let prev_sig = ctrl.known_lan_signature();
    let on_healthy_lan = current_phys.is_some_and(is_physical_lan_peer) && !allow_same_addr_rebind;

    let blocking_res = tokio::task::spawn_blocking(move || {
        let sig = outbound_route_signature();
        if sig == 0 {
            return (0, false, None);
        }
        let route_changed = prev_sig != 0 && sig != prev_sig;
        if !route_changed && (!force_lan_probe || on_healthy_lan) {
            return (sig, false, None);
        }
        let hit = probe_verified_lan_socket(
            pinned,
            token,
            current_phys,
            allow_same_addr_rebind || route_changed,
        );
        (sig, route_changed, hit)
    })
    .await
    .ok();

    let Some((observed_sig, route_changed, hit_opt)) = blocking_res else {
        return;
    };
    ctrl.record_lan_signature(observed_sig);

    if route_changed {
        crate::nat_rendezvous::invalidate_observations();
    }

    let Some((verified_sock, lan_addr, rtt_us, physical_if_index)) = hit_opt else {
        if route_changed
            && observed_sig != 0
            && ctrl.connection.close_reason().is_none()
            && ctrl.handover_gen.load(Ordering::Acquire) == initial_gen
        {
            ctrl.rebind_for_external_route_change();
        }
        return;
    };
    if ctrl.connection.close_reason().is_some()
        || ctrl.handover_gen.load(Ordering::Acquire) != initial_gen
    {
        return;
    }
    if !allow_same_addr_rebind
        && !route_changed
        && ctrl
            .hybrid_socket
            .active_client_physical_peer()
            .is_some_and(is_physical_lan_peer)
    {
        return;
    }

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
        None,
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

    #[test]
    fn outbound_route_signature_is_deterministic_and_rejects_zero_token() {
        let s1 = outbound_route_signature();
        let s2 = outbound_route_signature();
        assert_eq!(s1, s2);
        assert!(probe_verified_lan_socket([0x55; 32], 0, None, false).is_none());
    }
}
