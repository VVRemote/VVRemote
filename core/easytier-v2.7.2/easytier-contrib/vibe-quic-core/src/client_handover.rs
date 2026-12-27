//! Unified Client Network Path Handover, RFC 9000 §8.1 `3x` Anti-Amplification Probe Dispatcher,
//! `quinn-proto` Two-Slot `PathData` Rotation Coalescer, and `<= 32` Unconfirmed Epoch Guard.
//!
//! ## Architectural Invariants
//! 1. **RFC 9000 §8.1 `3x` Anti-Amplification Compliance (`376 B` Weak-Net Probe & Packet-#1 Ordering)**:
//!    When migrating to an unvalidated address, the server may send at most `3 * bytes_received`
//!    before `PATH_RESPONSE` completes. Because `quinn` pads `PATH_CHALLENGE` to `1,200 B` PMTU,
//!    `VspMigrationPolicy::WEAK_NET_MIGRATION_PROBE_BYTES = 376` (`27 B` min overhead -> `403..408 B`) produces a `>= 403 B` 1-RTT
//!    UDP datagram (`3 * 401 = 1,203 B >= 1,200 B`). Crucially (`[R6-D9]`), `send_datagram(probe)`
//!    MUST be queued into `quinn::Connection` **before** `Endpoint::rebind_abstract` triggers
//!    `local_address_changed() -> Connection::ping()`, guaranteeing Packet #1 on the new path is
//!    always `>= 401 B` (coalescing `PING` or preceding it) rather than a bare `30 B` `PING` (`90 B` credit).
//! 2. **`quinn-proto` `PathData` (`path` / `prev_path`) Coalescing**:
//!    `quinn-proto` tracks only `path` and `prev_path`. Rotating a 3rd client source `SocketAddr`
//!    before `prev_path` finishes `PATH_CHALLENGE -> PATH_RESPONSE` evicts unvalidated in-flight
//!    state. `try_acquire_source_rotation_slot` coalesces rapid Android `ConnectivityManager`
//!    link-property bursts while still allowing an immediate probe on the active socket.
//! 3. **Single Unified Handover Pipeline**:
//!    `notify_path_handover_with_addr`, `bump_tunnel_epoch`, and `migrate_to_addr` all share
//!    `apply_route_override_target`, `execute_source_and_epoch_rotation`, and
//!    `dispatch_migration_probe_train`.

use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use bytes::Bytes;

use crate::client::VibeQuicClient;
use crate::net_policy::{ProbePlan, VspEpochRingPolicy, VspMigrationPolicy};
use crate::protocol::{
    DGRAM_PATH_MIGRATION_PROBE, FRAME_SESSION_CONTROL, NOTICE_PATH_MIGRATED, SessionControlNotice,
};
use crate::transport::{
    TransportLinkClass, decode_stateless_tunnel_ula, encode_stateless_tunnel_ula,
};

const MIGRATE_CONTROL_NOTICE_TIMEOUT: Duration = Duration::from_millis(800);

pub const WEAK_NET_MIGRATION_PROBE_BYTES: usize =
    VspMigrationPolicy::WEAK_NET_MIGRATION_PROBE_BYTES;
pub const MAX_UNCONFIRMED_EPOCH_ADVANCE: u8 = VspMigrationPolicy::MAX_UNCONFIRMED_EPOCH_DRIFT;

#[inline]
pub const fn epoch253_forward_distance(from_ep: u8, to_ep: u8) -> u8 {
    VspEpochRingPolicy::epoch253_distance(from_ep, to_ep)
}

/// Canonical `DGRAM_PATH_MIGRATION_PROBE (0x09)` wire builder (`[0x09, wire_epoch, 0x00...]`),
/// fast-pathing `<= 384 B` (`376 B` weak-net probe) via stack buffer without vector growth/reallocation.
#[inline]
pub(crate) fn build_migration_probe_datagram(probe_len: usize, wire_epoch: u8) -> Bytes {
    let len = probe_len.max(2);
    if len <= 384 {
        let mut stack_probe = [0u8; 384];
        stack_probe[0] = DGRAM_PATH_MIGRATION_PROBE;
        stack_probe[1] = wire_epoch;
        return Bytes::copy_from_slice(&stack_probe[..len]);
    }
    let mut probe = vec![0u8; len];
    probe[0] = DGRAM_PATH_MIGRATION_PROBE;
    probe[1] = wire_epoch;
    Bytes::from(probe)
}

impl VibeQuicClient {
    pub const NETWORK_HINT_CELLULAR_OR_METERED: u64 =
        VspMigrationPolicy::NETWORK_HINT_CELLULAR_OR_METERED;
    pub const WEAK_NET_PROBE_PAYLOAD_BYTES: usize =
        VspMigrationPolicy::WEAK_NET_MIGRATION_PROBE_BYTES;

    pub fn notify_path_handover(&self, network_generation_hint: u64) -> Result<u8, String> {
        self.notify_path_handover_with_addr(network_generation_hint, 0, None)
    }

    /// Coalesces rapid source-port rotations so `quinn-proto`'s 2-slot `(path, prev_path)` tracker
    /// never evicts an unvalidated path before `PATH_RESPONSE` or `(4 * SRTT).clamp(55ms, 250ms)`.
    pub(crate) fn try_acquire_source_rotation_slot(&self) -> bool {
        let now = Instant::now();
        let cur_srv_gen = self.last_path_generation.load(Ordering::Acquire);
        let srtt = self.connection.rtt();
        let validated_min = (srtt * 2).max(Duration::from_millis(20));
        let unvalidated_hold =
            (srtt * 4).clamp(Duration::from_millis(55), Duration::from_millis(250));
        let mut guard = self.last_source_rotation.lock().unwrap();
        if let Some((prev_at, prev_gen)) = *guard {
            let elapsed = now.saturating_duration_since(prev_at);
            let server_confirmed = cur_srv_gen > prev_gen && elapsed >= validated_min;
            if !server_confirmed && elapsed < unvalidated_hold {
                return false;
            }
        }
        *guard = Some((now, cur_srv_gen));
        true
    }

    #[inline]
    pub(crate) fn can_advance_unconfirmed_epoch(&self) -> bool {
        let confirmed = self.confirmed_tunnel_epoch.load(Ordering::Acquire);
        let current = self.hybrid_socket.current_tunnel_epoch();
        VspEpochRingPolicy::epoch253_distance(confirmed, current)
            < VspMigrationPolicy::MAX_UNCONFIRMED_EPOCH_DRIFT
    }

    /// Selects the authoritative `ProbePlan` for `server_peer_id` from `net_policy::ProbePlan`.
    pub(crate) fn select_migration_probe_plan(&self, server_peer_id: u32) -> ProbePlan {
        let est_kbps = self.pacing_handle.recommended_kbps();
        let is_cellular_hint = (self.last_network_hint.load(Ordering::Acquire)
            & VspMigrationPolicy::NETWORK_HINT_CELLULAR_OR_METERED)
            != 0;
        let is_metered_link = self
            .hybrid_socket
            .tunnel_endpoint()
            .and_then(|t| t.classify_peer_link(server_peer_id))
            .is_some_and(|(lc, _)| matches!(lc, TransportLinkClass::MeteredRelay { .. }));
        ProbePlan::select_with_max_dgram(
            est_kbps,
            is_cellular_hint,
            is_metered_link,
            self.connection.rtt(),
            self.connection.max_datagram_size(),
        )
    }

    /// Shared route-override & ULA peer updater used by both `notify_path_handover_with_addr` and `migrate_to_addr`.
    fn apply_route_override_target(
        &self,
        new_server_addr: Option<SocketAddr>,
        hint_is_cellular: bool,
    ) {
        // The first packet on the replacement path may arrive immediately.
        self.reassembler
            .lock()
            .unwrap()
            .arm_cross_path_reorder_window(Instant::now());
        if let Some(sa) = new_server_addr {
            let was_overlay = self.is_currently_overlay_routed();
            // The underlay may have been rebuilt after losing Wi-Fi. The
            // socket created on the previous network still owns the old pipe.
            if let Some(pipe) = crate::transport_ula::default_client_tunnel()
                && pipe.resolve_virtual_ip(sa.ip().to_canonical()).is_some()
                && !self.hybrid_socket.tunnel_endpoint().is_some_and(|t| std::sync::Arc::ptr_eq(&pipe, &t))
            {
                self.hybrid_socket.attach_tunnel(Some(pipe));
            }
            let peer = decode_stateless_tunnel_ula(sa).map(|(peer, _)| peer)
                .or_else(|| self.hybrid_socket.tunnel_endpoint()
                    .and_then(|t| t.resolve_virtual_ip(sa.ip().to_canonical())));
            if let Some(id) = peer {
                self.tunnel_server_peer_id.store(id, Ordering::Release);
            } else if was_overlay && self.can_advance_unconfirmed_epoch() {
                let cur_pid = self.tunnel_server_peer_id.load(Ordering::Acquire);
                if cur_pid != 0 {
                    let _ = self.hybrid_socket.bump_tunnel_epoch(cur_pid);
                }
            }
            // Switching from a physical launch to a tunnel must install the
            // tunnel destination too. Clearing the override restores the old LAN IP.
            let override_opt = (sa != self.logical_server_addr).then_some(sa);
            self.hybrid_socket
                .set_peer_route_override(self.logical_server_addr, override_opt);
        } else if hint_is_cellular {
            if decode_stateless_tunnel_ula(self.logical_server_addr).is_some()
                || crate::transport_ula::is_easytier_virtual_ipv4(self.logical_server_addr.ip())
            {
                self.hybrid_socket
                    .set_peer_route_override(self.logical_server_addr, None);
            } else {
                let peer_id = self.tunnel_server_peer_id.load(Ordering::Acquire);
                if peer_id != 0 {
                    if let Some(pipe) = crate::transport_ula::default_client_tunnel()
                        && pipe.reachable_peers().contains(&peer_id)
                        && !self
                            .hybrid_socket
                            .tunnel_endpoint()
                            .is_some_and(|t| std::sync::Arc::ptr_eq(&pipe, &t))
                    {
                        self.hybrid_socket.attach_tunnel(Some(pipe));
                    }
                    if self.hybrid_socket.tunnel_endpoint().is_some() {
                        let ula = encode_stateless_tunnel_ula(
                            peer_id,
                            self.hybrid_socket.current_tunnel_epoch(),
                        );
                        self.hybrid_socket
                            .set_peer_route_override(self.logical_server_addr, Some(ula));
                    }
                }
            }
        }
    }

    /// Emits probe #1 immediately and spawns the generation-guarded, server-confirmation-cancelled
    /// follow-up train from `ProbePlan`.
    fn dispatch_migration_probe_train(&self, active_gen: u64, plan: ProbePlan) {
        let pre_path_gen = self.last_path_generation.load(Ordering::Acquire);
        let probe_bytes = build_migration_probe_datagram(
            plan.probe_payload_bytes,
            self.hybrid_socket.current_tunnel_epoch(),
        );
        let _ = self.connection.send_datagram(probe_bytes.clone());
        if plan.follow_up_delays_ms.is_empty() {
            return;
        }
        let conn_bg = self.connection.clone();
        let gen_bg = self.handover_gen.clone();
        let srv_path_gen = self.last_path_generation.clone();
        let delays = plan.follow_up_delays_ms;
        let train_fut = async move {
            for delay_ms in delays {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                if gen_bg.load(Ordering::Acquire) != active_gen
                    || srv_path_gen.load(Ordering::Acquire) > pre_path_gen
                {
                    break;
                }
                if conn_bg.send_datagram(probe_bytes.clone()).is_err() {
                    break;
                }
            }
        };
        if let Ok(h) = tokio::runtime::Handle::try_current() {
            h.spawn(train_fut);
        } else {
            crate::vibe_runtime().spawn(train_fut);
        }
    }

    /// Unified socket rebind, `wire_path_epoch` advance (capped at `<= 32` unconfirmed drift),
    /// single `ProbePlan` train enqueue (queued BEFORE `rebind_abstract` per `[R6-D9]` so Packet #1
    /// on the new path always carries `>= 376 B` payload rather than a bare `30 B` `PING`), and
    /// `quinn::Endpoint::rebind_abstract` trigger.
    fn execute_source_and_epoch_rotation(
        &self,
        server_peer_id: u32,
        rotate_physical_if_direct: bool,
        bump_overlay_epoch: bool,
    ) -> Result<SocketAddr, String> {
        let active_gen = self.handover_gen.fetch_add(1, Ordering::AcqRel) + 1;
        let mut need_rebind_abstract = false;
        if rotate_physical_if_direct
            && (self.hybrid_socket.tunnel_endpoint().is_none()
                || decode_stateless_tunnel_ula(self.effective_server_addr()).is_none())
        {
            let _ = self.hybrid_socket.rebind_physical_sockets();
            need_rebind_abstract = true;
        }
        let new_synth = if bump_overlay_epoch && self.can_advance_unconfirmed_epoch() {
            let s = self
                .hybrid_socket
                .bump_tunnel_epoch(server_peer_id)
                .map_err(|e| e.to_string())?;
            need_rebind_abstract = true;
            s
        } else {
            encode_stateless_tunnel_ula(server_peer_id, self.hybrid_socket.current_tunnel_epoch())
        };
        let plan = self.select_migration_probe_plan(server_peer_id);
        self.dispatch_migration_probe_train(active_gen, plan);
        if need_rebind_abstract {
            self.endpoint
                .rebind_abstract(self.hybrid_socket.clone())
                .map_err(|e| format!("rebind_abstract path handover failed: {}", e))?;
        }
        Ok(new_synth)
    }

    pub fn notify_path_handover_with_addr(
        &self,
        network_generation_hint: u64,
        handover_epoch: u32,
        new_server_addr: Option<SocketAddr>,
    ) -> Result<u8, String> {
        self.apply_handover(network_generation_hint, handover_epoch, new_server_addr, false)
    }

    pub(crate) fn apply_handover(
        &self,
        network_generation_hint: u64,
        handover_epoch: u32,
        new_server_addr: Option<SocketAddr>,
        desktop_repair: bool,
    ) -> Result<u8, String> {
        let _rt_enter = if tokio::runtime::Handle::try_current().is_err() {
            Some(crate::vibe_runtime().enter())
        } else {
            None
        };
        let _transition = if desktop_repair {
            self.hybrid_socket.route_change.try_lock().map_err(|_| "path transition busy")?
        } else {
            self.hybrid_socket.route_change.lock().unwrap()
        };
        // Check before changing the platform binding, address, socket or
        // probe generation. Zero is reserved for an unnumbered notification.
        // Stage tickets are validated against their own per-session sequence.
        let previous = self.last_handover_epoch.load(Ordering::Acquire);
        if !desktop_repair && handover_epoch != 0 && previous != 0
            && !crate::seq_arith::seq_gt_u32(handover_epoch, previous)
        {
            return Err("stale handover epoch".into());
        }
        if desktop_repair && (!self.is_currently_overlay_routed()
            || self.dual_path_race.pending_overlay_repair(Some(handover_epoch)) == 0)
        {
            return Err("obsolete desktop route repair".into());
        }
        let effective_hint = if network_generation_hint != 0 {
            self.last_network_hint
                .store(network_generation_hint, Ordering::Release);
            crate::phys_net::set_android_active_network_handle(
                network_generation_hint & !Self::NETWORK_HINT_CELLULAR_OR_METERED,
            );
            network_generation_hint
        } else {
            self.last_network_hint.load(Ordering::Acquire)
        };
        if !desktop_repair && handover_epoch != 0 {
            self.last_handover_epoch
                .store(handover_epoch, Ordering::Release);
        }
        let hint_is_cellular = (effective_hint & Self::NETWORK_HINT_CELLULAR_OR_METERED) != 0;
        self.apply_route_override_target(new_server_addr, hint_is_cellular);

        let peer_id = self.tunnel_server_peer_id.load(Ordering::Acquire);
        if self.can_advance_unconfirmed_epoch() && self.try_acquire_source_rotation_slot() {
            let _ = self.execute_source_and_epoch_rotation(peer_id, !desktop_repair, true)?;
        } else {
            // Coalescing socket rotations must still invalidate stale background probes.
            self.handover_gen.fetch_add(1, Ordering::AcqRel);
            let plan = self.select_migration_probe_plan(peer_id);
            let probe = build_migration_probe_datagram(
                plan.probe_payload_bytes,
                self.hybrid_socket.current_tunnel_epoch(),
            );
            let _ = self.connection.send_datagram(probe);
        }
        self.rx_wakeup_notify.notify_one();
        self.tw_arrival_tracker.lock().unwrap().reset_media_stats();
        let rtt_us = self.connection.rtt().as_micros() as u32;
        if let Ok(mut analyzer) = self.e2e_analyzer.try_lock() {
            analyzer.on_path_changed(rtt_us);
        }
        if network_generation_hint != 0 || new_server_addr.is_some() {
            crate::nat_rendezvous::invalidate_observations();
            self.dual_path_race.reset_anti_flap_for_network_change();
        }
        // The topology monitor already drives any direct-path retry and
        // owns its backoff. A tunnel repair must not start a second race.
        if !desktop_repair {
            self.spawn_overlay_physical_breakout_if_needed();
        }
        Ok(self.hybrid_socket.current_tunnel_epoch())
    }

    pub fn bump_tunnel_epoch(&self, server_peer_id: u32) -> Result<SocketAddr, String> {
        let _rt_enter = if tokio::runtime::Handle::try_current().is_err() {
            Some(crate::vibe_runtime().enter())
        } else {
            None
        };
        let _transition = self.hybrid_socket.route_change.lock().unwrap();
        self.execute_source_and_epoch_rotation(server_peer_id, false, true)
    }

    fn apply_address_change(&self, new_server_addr: SocketAddr) -> Result<(), String> {
        let _transition = self.hybrid_socket.route_change.lock().unwrap();
        let hint_is_cellular = (self.last_network_hint.load(Ordering::Acquire)
            & Self::NETWORK_HINT_CELLULAR_OR_METERED)
            != 0;
        self.apply_route_override_target(Some(new_server_addr), hint_is_cellular);

        let peer_id = self.tunnel_server_peer_id.load(Ordering::Acquire);
        let is_direct_physical = self.hybrid_socket.tunnel_endpoint().is_none()
            || decode_stateless_tunnel_ula(self.effective_server_addr()).is_none();
        if self.try_acquire_source_rotation_slot() {
            let _ = self.execute_source_and_epoch_rotation(
                peer_id,
                is_direct_physical,
                !is_direct_physical,
            )?;
        } else {
            let active_gen = self.handover_gen.fetch_add(1, Ordering::AcqRel) + 1;
            let plan = self.select_migration_probe_plan(peer_id);
            self.dispatch_migration_probe_train(active_gen, plan);
        }

        self.rx_wakeup_notify.notify_one();
        self.tw_arrival_tracker.lock().unwrap().reset_media_stats();
        let rtt_us = self.connection.rtt().as_micros() as u32;
        if let Ok(mut analyzer) = self.e2e_analyzer.lock() {
            analyzer.on_path_changed(rtt_us);
        }

        Ok(())
    }

    pub async fn migrate_to_addr(&self, new_server_addr: SocketAddr) -> Result<(), String> {
        self.apply_address_change(new_server_addr)?;
        let notice = SessionControlNotice {
            kind: NOTICE_PATH_MIGRATED,
            target_max_bitrate_kbps: 0,
            ltr_slot_id: 0,
            corrupted_frame_id: 0,
            extra_payload: Vec::new(),
        };
        tokio::time::timeout(
            MIGRATE_CONTROL_NOTICE_TIMEOUT,
            self.send_control_one_way(FRAME_SESSION_CONTROL, &notice),
        )
        .await
        .map_err(|_| "migrate_to_addr control notice timed out".to_string())??;
        Ok(())
    }

    /// Atomically adopts a pre-punched physical `std::net::UdpSocket` (preserving its exact local
    /// NAT pinhole port without rebinding to a fresh `0.0.0.0:0` port!) and migrates the live QUIC
    /// connection onto `new_server_addr` with Packet-#1 RFC 9000 `3x` anti-amplification probing.
    pub async fn migrate_with_adopted_socket(
        &self,
        punched_socket: std::net::UdpSocket,
        new_server_addr: SocketAddr,
    ) -> Result<(), String> {
        migrate_handles_with_adopted_socket(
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
            self.tunnel_server_peer_id.load(Ordering::Acquire),
            self.last_network_hint.load(Ordering::Acquire),
            Some(punched_socket),
            new_server_addr,
            SocketAdoption::Explicit,
        )
        .await
    }
}

pub(crate) enum SocketAdoption {
    Explicit,
    Breakout(u64),
    Lan(crate::lan_handover::LanAttempt),
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn migrate_handles_with_adopted_socket(
    endpoint: &quinn::Endpoint,
    hybrid_socket: &std::sync::Arc<crate::transport::VibeHybridUdpSocket>,
    logical_server_addr: SocketAddr,
    connection: &quinn::Connection,
    pacing_handle: &std::sync::Arc<crate::congestion::SharedGccPacingHandle>,
    reassembler: Option<&std::sync::Arc<std::sync::Mutex<crate::reassembler::VideoFrameReassembler>>>,
    rx_wakeup_notify: Option<&std::sync::Arc<tokio::sync::Notify>>,
    tw_arrival_tracker: &std::sync::Arc<std::sync::Mutex<crate::tw_arrival_tracker::TwSeqArrivalTracker>>,
    e2e_analyzer: &std::sync::Arc<std::sync::Mutex<crate::observability::E2eBottleneckAnalyzer>>,
    last_path_generation: &std::sync::Arc<std::sync::atomic::AtomicU64>,
    handover_gen: &std::sync::Arc<std::sync::atomic::AtomicU64>,
    tunnel_server_peer_id: u32,
    last_network_hint: u64,
    punched_socket: Option<std::net::UdpSocket>,
    new_server_addr: SocketAddr,
    adoption: SocketAdoption,
) -> Result<(), String> {
    let transition = hybrid_socket.route_change.lock().unwrap();
    let generation = handover_gen.load(Ordering::Acquire);
    let current = match adoption {
        SocketAdoption::Explicit => true,
        SocketAdoption::Breakout(g) => generation == g
            && hybrid_socket.active_client_physical_peer().is_none()
            && hybrid_socket.needs_physical_upgrade(tunnel_server_peer_id),
        SocketAdoption::Lan(attempt) => {
            attempt.current(generation, hybrid_socket.active_client_physical_peer(), connection)
        }
    };
    if !current || connection.close_reason().is_some() {
        return Err("obsolete network transition".into());
    }
    let replace_socket = punched_socket.is_some();
    if let Some(socket) = punched_socket {
        hybrid_socket.adopt_physical_socket(socket)
            .map_err(|e| format!("adopt_physical_socket failed: {}", e))?;
    }
    if tunnel_server_peer_id != 0
        && hybrid_socket.active_client_physical_peer().is_none()
        && decode_stateless_tunnel_ula(new_server_addr).is_none()
    {
        let _ = hybrid_socket.bump_tunnel_epoch(tunnel_server_peer_id);
    }
    let override_opt = (new_server_addr != logical_server_addr).then_some(new_server_addr);
    if let Some(reasm) = reassembler {
        reasm
            .lock()
            .unwrap()
            .arm_cross_path_reorder_window(Instant::now());
    }
    hybrid_socket.set_peer_route_override(logical_server_addr, override_opt);
    if let Some(notify) = rx_wakeup_notify {
        notify.notify_one();
    }

    let active_gen = handover_gen.fetch_add(1, Ordering::AcqRel) + 1;
    let is_cellular_hint =
        (last_network_hint & VspMigrationPolicy::NETWORK_HINT_CELLULAR_OR_METERED) != 0;
    let is_metered_link = hybrid_socket
        .tunnel_endpoint()
        .and_then(|t| t.classify_peer_link(tunnel_server_peer_id))
        .is_some_and(|(lc, _)| matches!(lc, TransportLinkClass::MeteredRelay { .. }));
    let plan = ProbePlan::select_with_max_dgram(
        pacing_handle.recommended_kbps(),
        is_cellular_hint,
        is_metered_link,
        connection.rtt(),
        connection.max_datagram_size(),
    );

    let pre_path_gen = last_path_generation.load(Ordering::Acquire);
    let probe_bytes =
        build_migration_probe_datagram(plan.probe_payload_bytes, hybrid_socket.current_tunnel_epoch());
    // Queue Packet #1 (`>= 376 B` `0x09` probe) BEFORE `rebind_abstract` per `[R6-D9]`!
    let _ = connection.send_datagram(probe_bytes.clone());
    if replace_socket {
        endpoint.rebind_abstract(hybrid_socket.clone())
            .map_err(|e| format!("rebind_abstract adopted socket failed: {}", e))?;
    }

    if !plan.follow_up_delays_ms.is_empty() {
        let conn_bg = connection.clone();
        let gen_bg = handover_gen.clone();
        let srv_path_gen = last_path_generation.clone();
        let delays = plan.follow_up_delays_ms;
        let train_fut = async move {
            for delay_ms in delays {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                if gen_bg.load(Ordering::Acquire) != active_gen
                    || srv_path_gen.load(Ordering::Acquire) > pre_path_gen
                {
                    break;
                }
                if conn_bg.send_datagram(probe_bytes.clone()).is_err() {
                    break;
                }
            }
        };
        if let Ok(h) = tokio::runtime::Handle::try_current() {
            h.spawn(train_fut);
        } else {
            crate::vibe_runtime().spawn(train_fut);
        }
    }

    tw_arrival_tracker.lock().unwrap().reset_media_stats();
    let rtt_us = connection.rtt().as_micros() as u32;
    if let Ok(mut analyzer) = e2e_analyzer.lock() {
        analyzer.on_path_changed(rtt_us);
    }

    drop(transition);
    let notice = SessionControlNotice {
        kind: NOTICE_PATH_MIGRATED,
        target_max_bitrate_kbps: 0,
        ltr_slot_id: 0,
        corrupted_frame_id: 0,
        extra_payload: Vec::new(),
    };
    if let Ok(Ok((mut send, _recv))) =
        tokio::time::timeout(MIGRATE_CONTROL_NOTICE_TIMEOUT, connection.open_bi()).await
    {
        let _ = crate::protocol::write_control_frame(&mut send, FRAME_SESSION_CONTROL, &notice).await;
        let _ = send.finish();
    }
    Ok(())
}
