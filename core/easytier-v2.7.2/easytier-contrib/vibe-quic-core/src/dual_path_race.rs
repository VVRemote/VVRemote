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

// QUIC retransmits and ACK-only traffic can keep arriving on a broken
// uplink. Only ACK progress or a matched reply proves both directions.
#[derive(Default)]
struct RoundTripProgress {
    acks: u64,
    sampled_ns: u64,
    confirmed_ns: u64,
}

impl RoundTripProgress {
    fn observe(&mut self, now: u64, acks: u64, probe_reply: bool) {
        if self.sampled_ns == 0 || acks != self.acks || probe_reply {
            self.confirmed_ns = now;
        }
        self.sampled_ns = now;
        self.acks = acks;
    }

    fn unanswered_ms(&self, now: u64) -> u64 {
        now.saturating_sub(self.confirmed_ns) / 1_000_000
    }
}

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
    physical_replies: Vec<tokio::sync::oneshot::Receiver<SocketAddr>>,
    round_trip: RoundTripProgress,
    consecutive_fallbacks: u32,
    missed_attempts: u8,
    next_breakout_allowed_ns: u64,
    relay_seen: bool,
    cutovers_executed: u64,
    stream_armed_ns: u64,
    last_lan_check_ns: u64,
    known_lan_sig: u64,
    initial_lan_probed: bool,
}

impl DualPathRaceInner {
    // The initial stream response may precede the first topology snapshot.
    // Arm on the first usable relay observation as well as a P2P downgrade.
    // Missing samples never cancel a retry already subject to backoff.
    fn observe_overlay(&mut self, link: Option<TransportLinkClass>, same_lan_overlay: bool, now: u64, busy: bool) -> bool {
        match link {
            Some(TransportLinkClass::PunchedP2p) if same_lan_overlay => {
                if !self.relay_seen && !busy && self.next_breakout_allowed_ns == 0 {
                    self.next_breakout_allowed_ns = now.saturating_add(120 * 1_000_000);
                }
                if !busy {
                    self.relay_seen = true;
                }
                !busy && self.next_breakout_allowed_ns != 0 && now >= self.next_breakout_allowed_ns
            }
            Some(TransportLinkClass::PunchedP2p | TransportLinkClass::DirectPhysical) => {
                self.relay_seen = false;
                self.missed_attempts = 0;
                self.next_breakout_allowed_ns = 0;
                false
            }
            Some(TransportLinkClass::MeteredRelay { .. }) => {
                if !self.relay_seen && !busy && self.next_breakout_allowed_ns == 0 {
                    self.next_breakout_allowed_ns = now.saturating_add(REBREAKOUT_BASE_BACKOFF_MS * 1_000_000);
                }
                if !busy {
                    self.relay_seen = true;
                }
                !busy && self.next_breakout_allowed_ns != 0 && now >= self.next_breakout_allowed_ns
            }
            None => {
                self.relay_seen = false;
                false
            }
        }
    }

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
    lan_upgrade_in_flight: AtomicBool,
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
            lan_upgrade_in_flight: AtomicBool::new(false),
            rendezvous_enabled: AtomicBool::new(false),
            monitor_started: AtomicBool::new(false),
            inner: Mutex::new(DualPathRaceInner::default()),
        })
    }

    pub fn configure_stream(self: &Arc<Self>, enabled: bool) {
        let enabled = enabled && !self.via_socks5;
        self.rendezvous_enabled.store(enabled, Ordering::Release);
        if enabled {
            let mut g = self.inner.lock().unwrap();
            if g.stream_armed_ns == 0 {
                g.stream_armed_ns = VibeHybridUdpSocket::now_mono_ns();
            }
        }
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
        crate::lan_discovery::invalidate_local_lan_subnet_cache();
        let mut g = self.inner.lock().unwrap();
        self.cancel_pending_probes(&mut g);
        g.probed_phys_addr = None;
        g.waves_sent = 0;
        g.race_started_ns = 0;
        g.relay_seen = false;
        g.consecutive_fallbacks = 0;
        g.missed_attempts = 0;
        g.next_breakout_allowed_ns = 0;
        g.last_lan_check_ns = 0;
        g.known_lan_sig = 0;
        g.initial_lan_probed = false;
    }

    pub fn allow_background_breakout_now(&self) -> bool {
        let allowed_at = self.inner.lock().unwrap().next_breakout_allowed_ns;
        allowed_at == 0 || VibeHybridUdpSocket::now_mono_ns() >= allowed_at
    }

    fn cancel_pending_probes(&self, inner: &mut DualPathRaceInner) {
        inner.physical_replies.clear();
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

    pub(crate) fn probe_punch_token(&self) -> u64 {
        self.resolve_probe_punch_token()
    }

    pub(crate) fn known_lan_signature(&self) -> u64 {
        self.inner.lock().unwrap().known_lan_sig
    }

    pub(crate) fn record_lan_signature(&self, sig: u64) {
        self.inner.lock().unwrap().known_lan_sig = sig;
    }

    pub(crate) fn note_lan_cutover_succeeded(&self) {
        let mut g = self.inner.lock().unwrap();
        self.cancel_pending_probes(&mut g);
        g.probed_phys_addr = None;
        g.waves_sent = 0;
        g.race_started_ns = 0;
        g.consecutive_fallbacks = 0;
        g.missed_attempts = 0;
        g.next_breakout_allowed_ns = 0;
        g.cutovers_executed = g.cutovers_executed.saturating_add(1);
    }

    /// Rebinds local physical UDP sockets onto the new OS default interface when switching between
    /// two external networks (`Hotspot A -> Wi-Fi B`) and fires an anti-amplification QUIC probe.
    pub(crate) fn rebind_for_external_route_change(&self, attempt: crate::lan_handover::LanAttempt) {
        let _transition = self.hybrid_socket.route_change.lock().unwrap();
        if !attempt.still_current(self) {
            return;
        }
        {
            let mut g = self.inner.lock().unwrap();
            self.cancel_pending_probes(&mut g);
            g.probed_phys_addr = None;
            g.waves_sent = 0;
            g.race_started_ns = 0;
            g.consecutive_fallbacks = 0;
            g.missed_attempts = 0;
            g.next_breakout_allowed_ns = 0;
        }
        if self.hybrid_socket.active_client_physical_peer().is_some() {
            let _ = self.hybrid_socket.rebind_physical_sockets();
            self.reassembler
                .lock()
                .unwrap()
                .arm_cross_path_reorder_window(Instant::now());
            let _ = self.handover_gen.fetch_add(1, Ordering::AcqRel);
            let probe = build_migration_probe_datagram(
                VspMigrationPolicy::WEAK_NET_MIGRATION_PROBE_BYTES,
                self.hybrid_socket.current_tunnel_epoch(),
            );
            let _ = self.connection.send_datagram(probe);
            let _ = self.endpoint.rebind_abstract(self.hybrid_socket.clone());
        }
    }

    fn maybe_spawn_lan_direct_upgrade(
        self: &Arc<Self>,
        now_ns: u64,
        active_phys: Option<SocketAddr>,
        link_stalled: bool,
    ) {
        if self.via_socks5
            || self.connection.close_reason().is_some()
            || self.lan_upgrade_in_flight.load(Ordering::Acquire)
            || self.breakout_in_flight.load(Ordering::Acquire)
        {
            return;
        }
        let force_probe = {
            let mut g = self.inner.lock().unwrap();
            let armed_ns = if g.stream_armed_ns == 0 {
                g.stream_armed_ns = now_ns;
                now_ns
            } else {
                g.stream_armed_ns
            };
            let settle_elapsed = now_ns.saturating_sub(armed_ns);
            if !link_stalled && settle_elapsed < crate::lan_handover::LAN_INITIAL_CHECK_DELAY_NS {
                return;
            }
            let interval = if link_stalled {
                crate::lan_handover::LAN_STALL_RETRY_INTERVAL_NS
            } else {
                crate::lan_handover::LAN_SIG_POLL_INTERVAL_NS
            };
            if g.last_lan_check_ns != 0 && now_ns.saturating_sub(g.last_lan_check_ns) < interval {
                return;
            }
            if self
                .lan_upgrade_in_flight
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                return;
            }
            let force = !g.initial_lan_probed || link_stalled;
            g.initial_lan_probed = true;
            g.last_lan_check_ns = now_ns;
            force
        };
        let attempt = crate::lan_handover::LanAttempt::new(self, active_phys);
        let ctrl = Arc::clone(self);
        let fut = async move {
            crate::lan_handover::run_lan_direct_upgrade_attempt(
                Arc::clone(&ctrl),
                attempt,
                link_stalled,
                force_probe,
            )
            .await;
            ctrl.lan_upgrade_in_flight.store(false, Ordering::Release);
        };
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(fut);
        } else {
            crate::vibe_runtime().spawn(fut);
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
        if let Some((tx_phys, response)) = self
            .hybrid_socket
            .fire_oob_physical_stun_probe(phys_dst, tok, seq)
        {
            inner.pending_tx_ids.push(tx_phys);
            inner.physical_replies.push(response);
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
                let generation = race.handover_gen.load(Ordering::Acquire);
                // A successful adoption increments the generation itself.
                // An older attempt finishing on a replacement link cannot
                // reset its retry deadline or count as a failure there.
                if won && generation == handle.initial_generation.wrapping_add(1) {
                    inner.missed_attempts = 0;
                    inner.next_breakout_allowed_ns = 0;
                } else if !won && generation == handle.initial_generation
                    && race.connection.close_reason().is_none() && race.allows_breakout()
                {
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
        let pipe = self
            .hybrid_socket
            .tunnel_endpoint()
            .filter(|pipe| pipe.allows_physical_breakout());
        let link_class = pipe
            .as_ref()
            .and_then(|pipe| pipe.classify_peer_link(peer))
            .map(|(class, _)| class);
        let busy = self.breakout_in_flight.load(Ordering::Acquire);
        let same_lan_overlay = !busy
            && peer != 0
            && matches!(link_class, Some(TransportLinkClass::PunchedP2p))
            && pipe
                .as_ref()
                .and_then(|pipe| pipe.peer_underlay_lan_ipv4(peer))
                .is_some_and(crate::lan_discovery::local_lan_contains_ipv4);
        {
            let mut g = self.inner.lock().unwrap();
            self.cancel_pending_probes(&mut g);
            g.probed_phys_addr = None;
            g.waves_sent = 0;
            g.race_started_ns = 0;
            if busy && matches!(link_class, Some(TransportLinkClass::PunchedP2p)) {
                return;
            }
            if !g.observe_overlay(link_class, same_lan_overlay, now_ns, busy) {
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
            self.maybe_spawn_lan_direct_upgrade(now_ns, None, false);
            self.maybe_spawn_scheduled_rebreakout(now_ns);
            return;
        };
        let last_phys_ns = self.hybrid_socket.last_physical_rx_ns();
        let rx_silence_ms = now_ns.saturating_sub(last_phys_ns) / 1_000_000;
        let pre_timing = ProbeTiming::for_rtt(self.connection.rtt());
        self.maybe_spawn_lan_direct_upgrade(
            now_ns,
            Some(active_phys),
            rx_silence_ms >= pre_timing.first_ms,
        );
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
                g.round_trip = RoundTripProgress::default();
                g.hint_refreshed_ns = now_ns;
                g.race_started_ns = 0;
                g.last_wave_sent_ns = 0;
                g.waves_sent = 0;
            }
            let replied = g.physical_replies.iter_mut().any(|rx| rx.try_recv().is_ok());
            if replied || g.waves_sent > 0 || g.round_trip.sampled_ns == 0
                || now_ns.saturating_sub(g.round_trip.sampled_ns) >= DUAL_RACE_MONITOR_TICK.as_nanos() as u64
            {
                g.round_trip.observe(now_ns, self.connection.stats().frame_rx.acks, replied);
            }
            let last_phys_ns = self.hybrid_socket.last_physical_rx_ns();
            let rx_silence_ms = now_ns.saturating_sub(last_phys_ns) / 1_000_000;
            let silent_ms = rx_silence_ms.max(g.round_trip.unanswered_ms(now_ns));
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
                // Also ask QUIC for an ACK if only the uplink is suspect.
                // A path that filters out-of-band probes may still carry QUIC.
                if rx_silence_ms < timing.first_ms {
                    let _ = self.connection.send_datagram(bytes::Bytes::new());
                }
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
            }
        } else if self.inner.lock().unwrap().waves_sent > 0 {
            self.maybe_spawn_lan_direct_upgrade(now_ns, Some(active_phys), true);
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

        let target = if logical_is_tunnel {
            None
        } else if self.hybrid_socket.tunnel_endpoint().is_some() {
            Some(encode_stateless_tunnel_ula(peer_id, self.hybrid_socket.current_tunnel_epoch()))
        } else {
            return;
        };

        self.reassembler
            .lock()
            .unwrap()
            .arm_cross_path_reorder_window(Instant::now());
        {
            // Observers that see the new route must see its matching count
            // even if telemetry or the follow-up probe train is delayed.
            let mut state = self.inner.lock().unwrap();
            self.hybrid_socket.set_peer_route_override(self.logical_server_addr, target);
            state.cutovers_executed = state.cutovers_executed.saturating_add(1);
        }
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
fn arriving_downlink_tail_does_not_confirm_a_broken_uplink() {
    let mut progress = RoundTripProgress::default();
    let ms = 1_000_000;
    progress.observe(50 * ms, 83, false);
    progress.observe(82 * ms, 84, false);
    // Retransmissions arrive every tick, but the host cannot hear the client.
    for now in (114..=306).step_by(32) {
        progress.observe(now * ms, 84, false);
    }
    let timing = ProbeTiming::for_rtt(Duration::from_millis(8));
    assert!(progress.unanswered_ms(306 * ms) >= timing.cutover_ms);
    progress.observe(307 * ms, 84, true);
    assert_eq!(progress.unanswered_ms(307 * ms), 0);
    progress.observe(400 * ms, 85, false);
    assert_eq!(progress.unanswered_ms(445 * ms), 45);
    assert!(progress.unanswered_ms(445 * ms) < timing.first_ms);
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

#[test]
fn delayed_relay_discovery_arms_once_and_never_replaces_a_punched_path() {
    let mut state = DualPathRaceInner::default();
    let relay = Some(TransportLinkClass::MeteredRelay { ceiling_kbps: None });
    let udp = Some(TransportLinkClass::PunchedP2p);
    assert!(!state.observe_overlay(None, false, 0, false));
    assert!(!state.observe_overlay(relay, false, 10, false));
    assert!(!state.observe_overlay(relay, false, 300_000_010, false));
    assert!(state.observe_overlay(relay, false, 350_000_010, false));
    state.note_miss(350_000_010);
    assert!(!state.observe_overlay(None, false, 500_000_010, false));
    assert!(!state.observe_overlay(relay, false, 950_000_010, false));
    assert!(state.observe_overlay(relay, false, 1_350_000_010, false));
    assert!(!state.observe_overlay(udp, false, 1_360_000_010, false));
    assert!(!state.observe_overlay(udp, false, 2_360_000_010, false));
    assert!(!state.observe_overlay(relay, false, 3_000_000_010, false));
    assert!(state.observe_overlay(relay, false, 3_350_000_010, false));
    assert!(!state.observe_overlay(relay, false, 4_000_000_010, true));
    let mut replacement = DualPathRaceInner::default();
    assert!(!replacement.observe_overlay(relay, false, 0, true));
    assert!(!replacement.observe_overlay(relay, false, 10, false));
    assert!(replacement.observe_overlay(relay, false, 350_000_010, false));
    // Same-LAN / same-hotspot PunchedP2p upgrades once to native LAN with miss backoff.
    let mut hotspot = DualPathRaceInner::default();
    assert!(!hotspot.observe_overlay(udp, true, 10, false));
    assert!(hotspot.observe_overlay(udp, true, 120_000_010, false));
    hotspot.note_miss(120_000_010);
    assert!(!hotspot.observe_overlay(udp, true, 500_000_010, false));
    assert!(hotspot.observe_overlay(udp, true, 1_120_000_010, false));
}

#[test]
fn maybe_spawn_scheduled_rebreakout_skips_lan_probes_for_relay_inflight_and_backoff() {
    use std::io;
    use std::net::Ipv4Addr;
    use std::task::{Context, Poll};
    use bytes::Bytes;
    use crate::congestion::KeepAliveTier;
    use crate::crypto_pair::VibeIdentity;
    use crate::endpoint::{VibeQuicClient, VibeQuicServer};
    use crate::lan_discovery::{
        LAN_SUBNET_CACHE_TEST_LOCK, invalidate_local_lan_subnet_cache, local_lan_contains_ipv4,
        uncached_lan_subnet_probe_count,
    };
    use crate::protocol::PERM_ALL_DEFAULT;
    use crate::transport_ula::{
        InMemoryTunnelPair, InProcessTunnelEndpoint, TunnelTrafficClass,
        register_default_client_tunnel,
    };

    struct InspectableOverlayTunnel {
        inner: Arc<InMemoryTunnelPair>,
        link_class: Mutex<TransportLinkClass>,
        classify_calls: AtomicU64,
        underlay_lan_calls: AtomicU64,
        underlay_lan_ip: Ipv4Addr,
    }

    impl InProcessTunnelEndpoint for InspectableOverlayTunnel {
        fn local_peer_id(&self) -> u32 { self.inner.local_peer_id() }
        fn try_send_datagram(
            &self,
            dst_peer_id: u32,
            wire_path_epoch: u8,
            traffic_class: TunnelTrafficClass,
            payload: Bytes,
        ) -> io::Result<()> {
            self.inner.try_send_datagram(dst_peer_id, wire_path_epoch, traffic_class, payload)
        }
        fn poll_recv_datagram(&self, cx: &mut Context<'_>) -> Poll<Option<(u32, u8, Bytes)>> {
            self.inner.poll_recv_datagram(cx)
        }
        fn classify_peer_link(
            &self,
            dst_peer_id: u32,
        ) -> Option<(TransportLinkClass, Option<Duration>)> {
            self.classify_calls.fetch_add(1, Ordering::AcqRel);
            if dst_peer_id == 9103 {
                Some((*self.link_class.lock().unwrap(), Some(Duration::from_millis(5))))
            } else {
                None
            }
        }
        fn reachable_peers(&self) -> Vec<u32> { self.inner.reachable_peers() }
        fn allows_physical_breakout(&self) -> bool { true }
        fn peer_underlay_lan_ipv4(&self, _peer_id: u32) -> Option<Ipv4Addr> {
            self.underlay_lan_calls.fetch_add(1, Ordering::AcqRel);
            Some(self.underlay_lan_ip)
        }
    }

    let _cache_guard = LAN_SUBNET_CACHE_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let prev_default = default_client_tunnel();
    let rt = crate::vibe_runtime();
    let (tun_cli, client, server) = rt.block_on(async {
        let srv_id = VibeIdentity::generate("race-fastpath-srv").unwrap();
        let cli_id = VibeIdentity::generate("race-fastpath-cli").unwrap();
        let (tun_srv, tun_cli_raw) =
            InMemoryTunnelPair::new_pair(9103, 9104, TransportLinkClass::MeteredRelay { ceiling_kbps: None });
        let tun_cli = Arc::new(InspectableOverlayTunnel {
            inner: tun_cli_raw,
            link_class: Mutex::new(TransportLinkClass::MeteredRelay { ceiling_kbps: None }),
            classify_calls: AtomicU64::new(0),
            underlay_lan_calls: AtomicU64::new(0),
            underlay_lan_ip: Ipv4Addr::new(192, 168, 1, 50),
        });
        register_default_client_tunnel(Some(tun_cli.clone()));
        let server = VibeQuicServer::bind_with_tunnel(
            "127.0.0.1:0".parse().unwrap(),
            srv_id.clone(),
            crate::tests::build_test_bootstrap(),
            Some(tun_srv),
        )
        .unwrap();
        server.authorize_ed25519_pubkey(cli_id.ed25519_pubkey, PERM_ALL_DEFAULT);
        let client = VibeQuicClient::connect_pinned_over_tunnel(
            tun_cli.clone(),
            9103,
            &cli_id,
            srv_id.ed25519_pubkey,
            KeepAliveTier::ActiveStream,
        )
        .await
        .unwrap();
        (tun_cli, client, server)
    });

    let ctrl = &client.dual_path_race;
    let now_ns = VibeHybridUdpSocket::now_mono_ns();

    // 1. MeteredRelay must never probe LAN subnets and must classify the peer once per tick.
    {
        let mut g = ctrl.inner.lock().unwrap();
        g.relay_seen = true;
        g.next_breakout_allowed_ns = now_ns + 60_000_000_000;
    }
    invalidate_local_lan_subnet_cache();
    let probes_0 = uncached_lan_subnet_probe_count();
    let classify_0 = tun_cli.classify_calls.load(Ordering::Acquire);
    let underlay_0 = tun_cli.underlay_lan_calls.load(Ordering::Acquire);
    for _ in 0..50 {
        ctrl.maybe_spawn_scheduled_rebreakout(now_ns);
    }
    assert_eq!(tun_cli.classify_calls.load(Ordering::Acquire) - classify_0, 50);
    assert_eq!(tun_cli.underlay_lan_calls.load(Ordering::Acquire) - underlay_0, 0);
    assert_eq!(uncached_lan_subnet_probe_count() - probes_0, 0);

    // 2. PunchedP2p with breakout_in_flight=true must skip LAN probes and preserve backoff state.
    *tun_cli.link_class.lock().unwrap() = TransportLinkClass::PunchedP2p;
    ctrl.breakout_in_flight.store(true, Ordering::Release);
    invalidate_local_lan_subnet_cache();
    let probes_1 = uncached_lan_subnet_probe_count();
    let classify_1 = tun_cli.classify_calls.load(Ordering::Acquire);
    let underlay_1 = tun_cli.underlay_lan_calls.load(Ordering::Acquire);
    for _ in 0..50 {
        ctrl.maybe_spawn_scheduled_rebreakout(now_ns);
    }
    assert_eq!(tun_cli.classify_calls.load(Ordering::Acquire) - classify_1, 50);
    assert_eq!(tun_cli.underlay_lan_calls.load(Ordering::Acquire) - underlay_1, 0);
    assert_eq!(uncached_lan_subnet_probe_count() - probes_1, 0);
    {
        let g = ctrl.inner.lock().unwrap();
        assert!(g.relay_seen);
        assert_eq!(g.next_breakout_allowed_ns, now_ns + 60_000_000_000);
    }

    // 3. PunchedP2p during backoff with breakout_in_flight=false hits the TTL cache (1 probe max).
    ctrl.breakout_in_flight.store(false, Ordering::Release);
    invalidate_local_lan_subnet_cache();
    let probes_2 = uncached_lan_subnet_probe_count();
    for _ in 0..100 {
        ctrl.maybe_spawn_scheduled_rebreakout(now_ns);
    }
    assert_eq!(
        uncached_lan_subnet_probe_count() - probes_2,
        1,
        "repeated maybe_spawn_scheduled_rebreakout calls during backoff must hit the LAN subnet cache"
    );

    // 4. reset_anti_flap_for_network_change invalidates the LAN subnet cache immediately.
    let probes_3 = uncached_lan_subnet_probe_count();
    ctrl.reset_anti_flap_for_network_change();
    let _ = local_lan_contains_ipv4(Ipv4Addr::new(192, 168, 1, 50));
    assert_eq!(
        uncached_lan_subnet_probe_count() - probes_3,
        1,
        "reset_anti_flap_for_network_change must invalidate cached LAN subnets"
    );

    register_default_client_tunnel(prev_default);
    drop(client);
    drop(server);
}

#[test]
#[ignore]
fn bench_vibe_client_wait_video_punched_p2p_overlay() {
    use std::io;
    use std::net::Ipv4Addr;
    use std::task::{Context, Poll};
    use bytes::Bytes;
    use crate::congestion::KeepAliveTier;
    use crate::crypto_pair::VibeIdentity;
    use crate::endpoint::{VibeQuicClient, VibeQuicServer};
    use crate::protocol::PERM_ALL_DEFAULT;
    use crate::transport_ula::{
        InMemoryTunnelPair, InProcessTunnelEndpoint, TunnelTrafficClass,
        register_default_client_tunnel,
    };

    struct SameLanOverlayTunnel {
        inner: Arc<InMemoryTunnelPair>,
        underlay_lan_ip: Ipv4Addr,
    }

    impl InProcessTunnelEndpoint for SameLanOverlayTunnel {
        fn local_peer_id(&self) -> u32 { self.inner.local_peer_id() }
        fn try_send_datagram(
            &self,
            dst_peer_id: u32,
            wire_path_epoch: u8,
            traffic_class: TunnelTrafficClass,
            payload: Bytes,
        ) -> io::Result<()> {
            self.inner.try_send_datagram(dst_peer_id, wire_path_epoch, traffic_class, payload)
        }
        fn poll_recv_datagram(&self, cx: &mut Context<'_>) -> Poll<Option<(u32, u8, Bytes)>> {
            self.inner.poll_recv_datagram(cx)
        }
        fn classify_peer_link(
            &self,
            dst_peer_id: u32,
        ) -> Option<(TransportLinkClass, Option<Duration>)> {
            self.inner.classify_peer_link(dst_peer_id)
        }
        fn reachable_peers(&self) -> Vec<u32> { self.inner.reachable_peers() }
        fn allows_physical_breakout(&self) -> bool { true }
        fn peer_underlay_lan_ipv4(&self, _peer_id: u32) -> Option<Ipv4Addr> {
            Some(self.underlay_lan_ip)
        }
    }

    let rt = crate::vibe_runtime();
    let prev_default = default_client_tunnel();
    let (client, server) = rt.block_on(async {
        let srv_id = VibeIdentity::generate("bench-srv").unwrap();
        let cli_id = VibeIdentity::generate("bench-cli").unwrap();
        let (tun_srv, tun_cli_raw) =
            InMemoryTunnelPair::new_pair(9101, 9102, TransportLinkClass::PunchedP2p);
        let tun_cli = Arc::new(SameLanOverlayTunnel {
            inner: tun_cli_raw,
            underlay_lan_ip: Ipv4Addr::new(192, 168, 1, 50),
        });
        register_default_client_tunnel(Some(tun_cli.clone()));
        let server = VibeQuicServer::bind_with_tunnel(
            "127.0.0.1:0".parse().unwrap(),
            srv_id.clone(),
            crate::tests::build_test_bootstrap(),
            Some(tun_srv),
        )
        .unwrap();
        server.authorize_ed25519_pubkey(cli_id.ed25519_pubkey, PERM_ALL_DEFAULT);
        let client = Arc::new(
            VibeQuicClient::connect_pinned_over_tunnel(
                tun_cli,
                9101,
                &cli_id,
                srv_id.ed25519_pubkey,
                KeepAliveTier::ActiveStream,
            )
            .await
            .unwrap(),
        );
        (client, server)
    });

    assert!(client.hybrid_socket.active_client_physical_peer().is_none());
    // Enable rendezvous watchdog without spawning a real breakout by putting it in backoff
    client.dual_path_race.configure_stream(true);
    {
        let mut g = client.dual_path_race.inner.lock().unwrap();
        g.next_breakout_allowed_ns = VibeHybridUdpSocket::now_mono_ns() + 60_000_000_000;
        g.relay_seen = true;
    }

    let handle = 999_991u64;
    crate::CLIENTS.insert(handle, client.clone());

    let mut samples_us = Vec::with_capacity(200);
    for _ in 0..200 {
        let t0 = Instant::now();
        let rc = crate::ffi_touch_video::vibe_client_wait_video(handle, 0);
        let dt_us = t0.elapsed().as_nanos() as f64 / 1000.0;
        assert!(rc >= 0, "unexpected wait_video rc={rc}");
        samples_us.push(dt_us);
    }
    crate::CLIENTS.remove(&handle);
    register_default_client_tunnel(prev_default);
    drop(client);
    drop(server);

    samples_us.sort_by(|a, b| a.total_cmp(b));
    let p50 = samples_us[samples_us.len() * 50 / 100];
    let p95 = samples_us[samples_us.len() * 95 / 100];
    let p99 = samples_us[samples_us.len() * 99 / 100];
    let mean = samples_us.iter().sum::<f64>() / samples_us.len() as f64;
    println!(
        "BENCH vibe_client_wait_video (200 calls, PunchedP2p overlay): mean={mean:.2} us, p50={p50:.2} us, p95={p95:.2} us, p99={p99:.2} us"
    );
}
