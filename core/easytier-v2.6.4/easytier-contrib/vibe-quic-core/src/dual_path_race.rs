//! Probe the active physical path and its tunnel backup without duplicating media.
//! A validated path switch uses an epoch fence and keeps a short RX grace period.
//! Delays scale with measured RTT. Retry deadlines remain bounded under flapping.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use quinn::{Connection, Endpoint};

use crate::client_handover::build_migration_probe_datagram;
use crate::congestion::SharedGccPacingHandle;
use crate::nat_rendezvous::ClientBreakoutHandle;
use crate::net_policy::{ProbePlan, VspEpochRingPolicy, VspMigrationPolicy};
use crate::observability::E2eBottleneckAnalyzer;
use crate::reassembler::VideoFrameReassembler;
use crate::stun_mux::derive_current_prflx_punch_token;
use crate::transport::{
    TransportLinkClass, VibeHybridUdpSocket, decode_stateless_tunnel_ula, default_client_tunnel,
    encode_stateless_tunnel_ula,
};
use crate::tw_arrival_tracker::TwSeqArrivalTracker;

const DUAL_RACE_MONITOR_TICK: Duration = Duration::from_millis(32);

#[derive(Debug)]
struct ProbeTiming {
    first_ms: u64,
    spacing_ms: u64,
    cutover_ms: u64,
    hard_ms: u64,
}

impl ProbeTiming {
    fn for_rtt(rtt: Duration) -> Self {
        let ms = rtt.as_millis().clamp(1, 350) as u64;
        let first_ms = (ms * 3 + 30).clamp(110, 420);
        let spacing_ms = (ms + ms / 2 + 10).clamp(40, 240);
        let cutover_ms = first_ms + 2 * spacing_ms;
        Self { first_ms, spacing_ms, cutover_ms, hard_ms: (cutover_ms + 3 * ms).clamp(500, 1500) }
    }
}

const BREAKOUT_STABLE_RESET_NS: u64 = 15_000 * 1_000_000;
const REBREAKOUT_BASE_BACKOFF_MS: u64 = 350;
const REBREAKOUT_MAX_BACKOFF_MS: u64 = 15_000;

#[derive(Default)]
struct DualPathRaceInner {
    probed_phys_addr: Option<SocketAddr>,
    physical_entered_ns: u64,
    hint_refreshed_ns: u64,
    race_started_ns: u64,
    last_wave_sent_ns: u64,
    waves_sent: u8,
    wave_seq: u16,
    pending_tx_ids: Vec<[u8; 12]>,
    consecutive_fallbacks: u32,
    missed_attempts: u8,
    next_breakout_allowed_ns: u64,
    observed_direct_overlay: bool,
    cutovers_executed: u64,
}

impl DualPathRaceInner {
    fn note_miss(&mut self, now: u64) {
        let delay = (1_000u64 << self.missed_attempts.min(4)).min(REBREAKOUT_MAX_BACKOFF_MS);
        self.next_breakout_allowed_ns = now.saturating_add(delay * 1_000_000);
        self.missed_attempts = self.missed_attempts.saturating_add(1);
    }
}

pub(crate) struct DualPathRaceController {
    pub endpoint: Endpoint,
    pub hybrid_socket: Arc<VibeHybridUdpSocket>,
    pub logical_server_addr: SocketAddr,
    pub connection: Connection,
    pub via_socks5: bool,
    pub pinned_server_ed25519: [u8; 32],
    pub pair_punch_secret: Option<[u8; 32]>,
    pub pacing_handle: Arc<SharedGccPacingHandle>,
    pub reassembler: Arc<Mutex<VideoFrameReassembler>>,
    pub rx_wakeup_notify: Arc<tokio::sync::Notify>,
    pub tw_arrival_tracker: Arc<Mutex<TwSeqArrivalTracker>>,
    pub e2e_analyzer: Arc<Mutex<E2eBottleneckAnalyzer>>,
    pub last_path_generation: Arc<AtomicU64>,
    pub handover_gen: Arc<AtomicU64>,
    pub confirmed_tunnel_epoch: Arc<AtomicU8>,
    pub tunnel_server_peer_id: Arc<AtomicU32>,
    pub last_network_hint: Arc<AtomicU64>,
    pub breakout_in_flight: Arc<AtomicBool>,
    rendezvous_enabled: AtomicBool,
    monitor_started: AtomicBool,
    inner: Mutex<DualPathRaceInner>,
}

impl DualPathRaceController {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        endpoint: Endpoint,
        hybrid_socket: Arc<VibeHybridUdpSocket>,
        logical_server_addr: SocketAddr,
        connection: Connection,
        via_socks5: bool,
        pinned_server_ed25519: [u8; 32],
        pair_punch_secret: Option<[u8; 32]>,
        pacing_handle: Arc<SharedGccPacingHandle>,
        reassembler: Arc<Mutex<VideoFrameReassembler>>,
        rx_wakeup_notify: Arc<tokio::sync::Notify>,
        tw_arrival_tracker: Arc<Mutex<TwSeqArrivalTracker>>,
        e2e_analyzer: Arc<Mutex<E2eBottleneckAnalyzer>>,
        last_path_generation: Arc<AtomicU64>,
        handover_gen: Arc<AtomicU64>,
        confirmed_tunnel_epoch: Arc<AtomicU8>,
        tunnel_server_peer_id: Arc<AtomicU32>,
        last_network_hint: Arc<AtomicU64>,
        breakout_in_flight: Arc<AtomicBool>,
    ) -> Arc<Self> {
        Arc::new(Self {
            endpoint,
            hybrid_socket,
            logical_server_addr,
            connection,
            via_socks5,
            pinned_server_ed25519,
            pair_punch_secret,
            pacing_handle,
            reassembler,
            rx_wakeup_notify,
            tw_arrival_tracker,
            e2e_analyzer,
            last_path_generation,
            handover_gen,
            confirmed_tunnel_epoch,
            tunnel_server_peer_id,
            last_network_hint,
            breakout_in_flight,
            rendezvous_enabled: AtomicBool::new(false),
            monitor_started: AtomicBool::new(false),
            inner: Mutex::new(DualPathRaceInner::default()),
        })
    }

    pub fn configure_stream(self: &Arc<Self>, enabled: bool) {
        let enabled = enabled && !self.via_socks5;
        self.rendezvous_enabled.store(enabled, Ordering::Release);
        // Status, file transfer and prewarmed connections need no periodic watchdog.
        if enabled && !self.monitor_started.swap(true, Ordering::AcqRel) {
            Self::spawn_monitor_task(Arc::downgrade(self), self.connection.clone());
        }
    }

    pub fn allows_breakout(&self) -> bool {
        self.rendezvous_enabled.load(Ordering::Acquire)
            && self.hybrid_socket.needs_physical_upgrade(self.tunnel_server_peer_id.load(Ordering::Acquire))
    }

    fn spawn_monitor_task(weak: Weak<Self>, conn: Connection) {
        let fut = async move {
            loop {
                tokio::select! {
                    biased;
                    _ = conn.closed() => break,
                    _ = tokio::time::sleep(DUAL_RACE_MONITOR_TICK) => {}
                }
                let Some(ctrl) = weak.upgrade() else {
                    break;
                };
                ctrl.step_tick();
            }
        };
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(fut);
        } else {
            crate::vibe_runtime().spawn(fut);
        }
    }

    #[inline]
    pub fn cutovers_executed(&self) -> u64 {
        self.inner.lock().unwrap().cutovers_executed
    }

    /// Clears anti-flap backoff on explicit OS/user network change so a fresh Wi-Fi/cellular link
    /// can break out to native UDP immediately without waiting for a prior link's backoff timer.
    pub fn reset_anti_flap_for_network_change(&self) {
        let mut g = self.inner.lock().unwrap();
        g.consecutive_fallbacks = 0;
        g.missed_attempts = 0;
        g.next_breakout_allowed_ns = 0;
    }

    pub fn allow_background_breakout_now(&self) -> bool {
        let allowed_at = self.inner.lock().unwrap().next_breakout_allowed_ns;
        allowed_at == 0 || VibeHybridUdpSocket::now_mono_ns() >= allowed_at
    }

    fn cancel_pending_probes(&self, inner: &mut DualPathRaceInner) {
        for tx_id in inner.pending_tx_ids.drain(..) {
            self.hybrid_socket.cancel_oob_stun_probe(&tx_id);
        }
    }

    pub(crate) fn warm_token(&self) -> Option<u64> {
        let armed = self.hybrid_socket.armed_prflx_punch_token();
        if armed != 0 { Some(armed) } else {
            self.pair_punch_secret.as_ref().map(derive_current_prflx_punch_token)
        }
    }

    fn resolve_probe_punch_token(&self) -> u64 {
        let armed = self.hybrid_socket.armed_prflx_punch_token();
        if armed != 0 {
            return armed;
        }
        if let Some(ref sec) = self.pair_punch_secret {
            return derive_current_prflx_punch_token(sec);
        }
        derive_current_prflx_punch_token(&self.pinned_server_ed25519)
    }

    fn resolve_backup_tunnel_peer_id(&self) -> Option<u32> {
        let mut peer_id = self.tunnel_server_peer_id.load(Ordering::Acquire);
        if peer_id == 0 {
            peer_id = decode_stateless_tunnel_ula(self.logical_server_addr)
                .map(|(p, _)| p)
                .or_else(|| {
                    self.hybrid_socket
                        .tunnel_endpoint()
                        .and_then(|t| t.resolve_virtual_ip(self.logical_server_addr.ip().to_canonical()))
                })
                .unwrap_or(0);
            if peer_id != 0 {
                self.tunnel_server_peer_id.store(peer_id, Ordering::Release);
            }
        }
        if peer_id == 0 {
            return None;
        }
        if let Some(pipe) = default_client_tunnel()
            && !self.hybrid_socket.tunnel_endpoint().is_some_and(|t| Arc::ptr_eq(&pipe, &t))
            && pipe.classify_peer_link(peer_id).is_some()
        {
            self.hybrid_socket.attach_tunnel(Some(pipe));
        }
        self.hybrid_socket.tunnel_endpoint().map(|_| peer_id)
    }

    fn fire_simultaneous_dual_probes(
        &self,
        inner: &mut DualPathRaceInner,
        phys_dst: SocketAddr,
        peer_id: u32,
        now_ns: u64,
    ) {
        inner.wave_seq = inner.wave_seq.wrapping_add(1);
        let seq = inner.wave_seq;
        let tok = self.resolve_probe_punch_token();
        if let Some(tx_phys) = self
            .hybrid_socket
            .fire_oob_physical_stun_probe(phys_dst, tok, seq)
        {
            inner.pending_tx_ids.push(tx_phys);
        }
        if let Some(tx_tun) = self
            .hybrid_socket
            .fire_oob_tunnel_stun_probe(peer_id, tok, seq)
        {
            inner.pending_tx_ids.push(tx_tun);
        }
        inner.last_wave_sent_ns = now_ns;
    }

    pub(crate) fn start_attempt(self: &Arc<Self>, handle: ClientBreakoutHandle) {
        let weak = Arc::downgrade(self);
        let fut = async move {
            let won = matches!(handle.run_breakout_inner(false, false).await, Ok(Some(_)));
            if let Some(race) = weak.upgrade() {
                let mut inner = race.inner.lock().unwrap();
                if won {
                    inner.missed_attempts = 0;
                    inner.next_breakout_allowed_ns = 0;
                } else if race.connection.close_reason().is_none() {
                    // A failed race must not leave the session permanently on relay.
                    inner.note_miss(VibeHybridUdpSocket::now_mono_ns());
                }
            }
            handle.breakout_in_flight.store(false, Ordering::Release);
        };
        if let Ok(rt) = tokio::runtime::Handle::try_current() { rt.spawn(fut); }
        else { crate::vibe_runtime().spawn(fut); }
    }

    fn maybe_spawn_scheduled_rebreakout(self: &Arc<Self>, now_ns: u64) {
        if !default_client_tunnel().is_some_and(|p| p.allows_physical_breakout())
            || self.via_socks5
            || self.connection.close_reason().is_some()
        {
            return;
        }
        let peer = self.tunnel_server_peer_id.load(Ordering::Acquire);
        let link = self.hybrid_socket.tunnel_endpoint()
            .filter(|pipe| pipe.allows_physical_breakout())
            .and_then(|pipe| pipe.classify_peer_link(peer));
        {
            let mut g = self.inner.lock().unwrap();
            self.cancel_pending_probes(&mut g);
            g.probed_phys_addr = None;
            g.waves_sent = 0;
            g.race_started_ns = 0;
            match link {
                Some((TransportLinkClass::PunchedP2p | TransportLinkClass::DirectPhysical, _)) => {
                    g.observed_direct_overlay = true;
                    g.missed_attempts = 0;
                    g.next_breakout_allowed_ns = 0;
                    return;
                }
                Some((TransportLinkClass::MeteredRelay { .. }, _)) => {
                    if std::mem::take(&mut g.observed_direct_overlay) {
                        g.next_breakout_allowed_ns = now_ns + REBREAKOUT_BASE_BACKOFF_MS * 1_000_000;
                    }
                }
                None => return,
            }
            if g.next_breakout_allowed_ns == 0 || now_ns < g.next_breakout_allowed_ns {
                return;
            }
            if self.breakout_in_flight.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() {
                return;
            }
            g.next_breakout_allowed_ns = 0;
        }
        let handle = ClientBreakoutHandle {
            endpoint: self.endpoint.clone(),
            hybrid_socket: self.hybrid_socket.clone(),
            logical_server_addr: self.logical_server_addr,
            connection: self.connection.clone(),
            pinned_server_ed25519: self.pinned_server_ed25519,
            pacing_handle: self.pacing_handle.clone(),
            reassembler: self.reassembler.clone(),
            rx_wakeup_notify: self.rx_wakeup_notify.clone(),
            tw_arrival_tracker: self.tw_arrival_tracker.clone(),
            e2e_analyzer: self.e2e_analyzer.clone(),
            last_path_generation: self.last_path_generation.clone(),
            handover_gen: self.handover_gen.clone(),
            initial_generation: self.handover_gen.load(Ordering::Acquire),
            warm_token: self.warm_token(),
            tunnel_server_peer_id: self.tunnel_server_peer_id.load(Ordering::Acquire),
            last_network_hint: self.last_network_hint.load(Ordering::Acquire),
            breakout_in_flight: self.breakout_in_flight.clone(),
        };
        self.start_attempt(handle);
    }

    /// Executes one non-blocking watchdog step (invoked by the background monitor
    /// task and synchronously on `VibeQuicClient::check_peer_liveness()`).
    pub fn step_tick(self: &Arc<Self>) {
        if !self.rendezvous_enabled.load(Ordering::Acquire) { return; }
        if self.via_socks5 || self.connection.close_reason().is_some() {
            let mut g = self.inner.lock().unwrap();
            self.cancel_pending_probes(&mut g);
            return;
        }
        let now_ns = VibeHybridUdpSocket::now_mono_ns();
        let Some(active_phys) = self.hybrid_socket.active_client_physical_peer() else {
            self.maybe_spawn_scheduled_rebreakout(now_ns);
            return;
        };
        let Some(peer_id) = self.resolve_backup_tunnel_peer_id() else {
            let mut g = self.inner.lock().unwrap();
            self.cancel_pending_probes(&mut g);
            g.probed_phys_addr = None;
            g.waves_sent = 0;
            g.race_started_ns = 0;
            return;
        };

        let observed_generation = self.handover_gen.load(Ordering::Acquire);
        let timing = ProbeTiming::for_rtt(self.connection.rtt());
        let should_cutover = {
            let mut g = self.inner.lock().unwrap();
            if g.probed_phys_addr != Some(active_phys) {
                self.cancel_pending_probes(&mut g);
                g.probed_phys_addr = Some(active_phys);
                g.physical_entered_ns = now_ns;
                g.hint_refreshed_ns = now_ns;
                g.race_started_ns = 0;
                g.last_wave_sent_ns = 0;
                g.waves_sent = 0;
            }
            let last_phys_ns = self.hybrid_socket.last_physical_rx_ns();
            let silent_ms = now_ns.saturating_sub(last_phys_ns) / 1_000_000;
            if now_ns.saturating_sub(g.physical_entered_ns) >= BREAKOUT_STABLE_RESET_NS
                && silent_ms < timing.first_ms
            {
                g.consecutive_fallbacks = 0;
                g.next_breakout_allowed_ns = 0;
            }
            if silent_ms < timing.first_ms {
                if now_ns.saturating_sub(g.hint_refreshed_ns) > BREAKOUT_STABLE_RESET_NS {
                    crate::nat_rendezvous::GLOBAL_BREAKOUT_COORDINATOR.route_cache
                        .touch_active_route(&self.pinned_server_ed25519, active_phys);
                    g.hint_refreshed_ns = now_ns;
                }
                if g.waves_sent > 0 {
                    self.cancel_pending_probes(&mut g);
                    g.waves_sent = 0;
                    g.race_started_ns = 0;
                }
                return;
            }
            if g.waves_sent == 0 {
                g.race_started_ns = now_ns;
                g.waves_sent = 1;
                self.fire_simultaneous_dual_probes(&mut g, active_phys, peer_id, now_ns);
                return;
            }
            if g.waves_sent == 1
                && silent_ms >= timing.first_ms + timing.spacing_ms
                && now_ns.saturating_sub(g.last_wave_sent_ns) >= timing.spacing_ms * 1_000_000
            {
                g.waves_sent = 2;
                self.fire_simultaneous_dual_probes(&mut g, active_phys, peer_id, now_ns);
                return;
            }
            let wave2_settled =
                g.waves_sent >= 2 && now_ns.saturating_sub(g.last_wave_sent_ns) >= timing.spacing_ms * 1_000_000;
            let tunnel_proven_alive = self.hybrid_socket.last_tunnel_probe_reply_ns() >= g.race_started_ns;
            if !tunnel_proven_alive && wave2_settled
                && now_ns.saturating_sub(g.race_started_ns) >= timing.hard_ms * 1_000_000
            {
                // A silent primary and an unresponsive backup are not a
                // usable migration. Retry both without changing the epoch.
                self.cancel_pending_probes(&mut g);
                g.waves_sent = 0;
                g.race_started_ns = 0;
                return;
            }
            if !wave2_settled || silent_ms < timing.cutover_ms || !tunnel_proven_alive
                || self.breakout_in_flight.load(Ordering::Acquire)
                || self.hybrid_socket.active_client_physical_peer() != Some(active_phys)
            {
                false
            } else {
                self.cancel_pending_probes(&mut g);
                g.consecutive_fallbacks = g.consecutive_fallbacks.saturating_add(1).min(8);
                let shift = (g.consecutive_fallbacks - 1).min(4);
                let backoff_ms =
                    (REBREAKOUT_BASE_BACKOFF_MS << shift).min(REBREAKOUT_MAX_BACKOFF_MS);
                g.next_breakout_allowed_ns = now_ns.saturating_add(backoff_ms * 1_000_000);
                g.probed_phys_addr = None;
                g.waves_sent = 0;
                g.race_started_ns = 0;
                true
            }
        };

        if should_cutover {
            let _transition = self.hybrid_socket.route_change.lock().unwrap();
            if self.handover_gen.load(Ordering::Acquire) == observed_generation
                && self.hybrid_socket.active_client_physical_peer() == Some(active_phys)
                && self.hybrid_socket.last_physical_rx_ns() <= now_ns {
                self.execute_atomic_tunnel_cutover(peer_id);
                let mut g = self.inner.lock().unwrap();
                g.cutovers_executed = g.cutovers_executed.saturating_add(1);
            }
        }
    }

    fn execute_atomic_tunnel_cutover(&self, peer_id: u32) {
        let confirmed = self.confirmed_tunnel_epoch.load(Ordering::Acquire);
        let cur_ep = self.hybrid_socket.current_tunnel_epoch();
        if VspEpochRingPolicy::epoch253_distance(confirmed, cur_ep)
            < VspMigrationPolicy::MAX_UNCONFIRMED_EPOCH_DRIFT
        {
            let _ = self.hybrid_socket.bump_tunnel_epoch(peer_id);
        }

        let logical_is_tunnel = decode_stateless_tunnel_ula(self.logical_server_addr).is_some()
            || self
                .hybrid_socket
                .tunnel_endpoint()
                .and_then(|t| t.resolve_virtual_ip(self.logical_server_addr.ip().to_canonical()))
                .is_some();

        let switched = if logical_is_tunnel {
            self.hybrid_socket
                .set_peer_route_override(self.logical_server_addr, None);
            true
        } else if self.hybrid_socket.tunnel_endpoint().is_some() {
            let ula = encode_stateless_tunnel_ula(peer_id, self.hybrid_socket.current_tunnel_epoch());
            self.hybrid_socket
                .set_peer_route_override(self.logical_server_addr, Some(ula));
            true
        } else {
            false
        };
        if !switched {
            return;
        }

        self.reassembler
            .lock()
            .unwrap()
            .arm_cross_path_reorder_window(Instant::now());
        self.rx_wakeup_notify.notify_one();
        self.tw_arrival_tracker.lock().unwrap().reset_media_stats();
        let rtt_us = self.connection.rtt().as_micros() as u32;
        if let Ok(mut analyzer) = self.e2e_analyzer.try_lock() {
            analyzer.on_path_changed(rtt_us);
        }

        let active_gen = self.handover_gen.fetch_add(1, Ordering::AcqRel) + 1;
        let is_cellular = (self.last_network_hint.load(Ordering::Acquire)
            & VspMigrationPolicy::NETWORK_HINT_CELLULAR_OR_METERED)
            != 0;
        let is_metered = self
            .hybrid_socket
            .tunnel_endpoint()
            .and_then(|t| t.classify_peer_link(peer_id))
            .is_some_and(|(lc, _)| matches!(lc, TransportLinkClass::MeteredRelay { .. }));
        let plan = ProbePlan::select_with_max_dgram(
            self.pacing_handle.recommended_kbps(),
            is_cellular,
            is_metered,
            self.connection.rtt(),
            self.connection.max_datagram_size(),
        );
        let pre_path_gen = self.last_path_generation.load(Ordering::Acquire);
        let probe_bytes = build_migration_probe_datagram(
            plan.probe_payload_bytes,
            self.hybrid_socket.current_tunnel_epoch(),
        );
        let _ = self.connection.send_datagram(probe_bytes.clone());
        if !plan.follow_up_delays_ms.is_empty() {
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
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(train_fut);
            } else {
                crate::vibe_runtime().spawn(train_fut);
            }
        }
    }
}

#[test]
fn low_latency_cutover_is_quick_but_slow_links_get_two_round_trips() {
    let fast = ProbeTiming::for_rtt(Duration::from_millis(12));
    let slow = ProbeTiming::for_rtt(Duration::from_millis(150));
    assert!(fast.cutover_ms < 250 && fast.hard_ms > fast.cutover_ms);
    assert!(slow.cutover_ms >= slow.first_ms + 300 && slow.hard_ms > slow.cutover_ms);
    let mut inner = DualPathRaceInner::default();
    for wait in [1_000, 2_000, 4_000, 8_000, 15_000, 15_000] {
        inner.note_miss(15);
        assert_eq!(inner.next_breakout_allowed_ns, 15 + wait * 1_000_000);
    }
}
