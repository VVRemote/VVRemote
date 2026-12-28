//! Route A+ Zero-NIC `EasyTierRawPipe` Lifecycle, `VspRawPacketFilter` Inbound Tap & Outbound CoDel Worker.
//!
//! ## Zero-Double-Crypto Data-Plane Architecture
//! - Registers `VspRawPacketFilter` on `PeerManager` to intercept `[0x56, 0x53, 0x01, ep]` frames
//!   (`NO_PROXY | NOT_SEND_TO_TUN`, unencrypted at outer EasyTier layer because inner QUIC 1-RTT
//!   TLS 1.3 Ed25519 mTLS AEAD already authenticates and encrypts every payload) into `InboundVspQueue`.
//! - Outbound frames pass through `DualPriorityCoDelQueue` (`RealtimeControlOrAudio` bypasses video
//!   head-of-line queuing; `LossyVideoBulk` enforces `25 ms` CoDel head-drop on `MeteredRelay` and `90 ms` on `PunchedP2p`).

use std::collections::HashSet;
use std::future::poll_fn;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, RwLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use bytes::Bytes;
use dashmap::DashMap;
use easytier::instance::factory::{create_native_instance, subscribe_native_instance_event};
use easytier_core::{
    packet::ZCPacket,
    peers::{
        PeerPacketFilter, PeerPacketFilterResult, peer_manager::PeerManagerCore as PeerManager,
    },
};
use url::Url;
use vibe_quic_core::transport::TunnelTrafficClass;

pub use crate::pipe_config::PeerPipeConfig;
pub use crate::pipe_scheduler::{VSP_RAW_PIPE_MAGIC, VSP_WIRE_PREFIX_3B};
pub use crate::pipe_topology::{
    AtomicPeerLinkCache, RawPeerLinkKind, RawPeerPathSnapshot, RawPipeStatusReport,
};
use crate::{
    android_diagnostics::DIAG_LEVEL_INFO,
    android_sanitize::canonicalize_embedded_ip,
    pipe_bridge::EasyTierRawPipeBridge,
    pipe_scheduler::{
        DualPriorityCoDelQueue, InboundVspQueue, build_vsp_zc_packet, extract_inbound_vsp_packet,
    },
    pipe_topology::{
        TopologyCache, TopologyLoopArgs, detect_bound_udp_port, push_pipe_diag,
        run_topology_and_event_loop, synthetic_mesh_ipv4_for_peer,
    },
};

const OUTBOUND_DRAIN_BATCH_MAX: usize = 16;

struct VspRawPacketFilter {
    inbound: Arc<InboundVspQueue>,
}

#[async_trait]
impl PeerPacketFilter for VspRawPacketFilter {
    async fn try_process_packet_from_peer(&self, zc_packet: ZCPacket) -> PeerPacketFilterResult {
        match extract_inbound_vsp_packet(zc_packet) {
            Ok((src_peer_id, sender_epoch, body)) => {
                self.inbound.push(src_peer_id, sender_epoch, body);
                PeerPacketFilterResult::Consumed
            }
            Err(passthrough) => PeerPacketFilterResult::Pass(passthrough),
        }
    }
}

pub struct EasyTierRawPipe {
    handle: u64,
    cfg: PeerPipeConfig,
    pub(crate) updates: crate::pipe_servers::Updates,
    pub(crate) last_rendezvous: Mutex<Option<vibe_quic_core::peer_rendezvous::Startup>>,
    my_peer_id: u32,
    bound_udp_port: Arc<AtomicU16>,
    peer_manager: Arc<PeerManager>,
    inbound: Arc<InboundVspQueue>,
    outbound_sched: Arc<DualPriorityCoDelQueue>,
    topology_cache: Arc<RwLock<Arc<TopologyCache>>>,
    atomic_link_cache: Arc<AtomicPeerLinkCache>,
    last_conn_error: Arc<RwLock<String>>,
    refresh_notify: Arc<tokio::sync::Notify>,
    closed: Arc<AtomicBool>,
    stop_tx: tokio::sync::watch::Sender<bool>,
    worker_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl EasyTierRawPipe {
    pub fn handle(&self) -> u64 {
        self.handle
    }
    #[cfg(test)]
    pub(crate) fn isolated_mesh(&self) -> bool {
        self.cfg.bootstrap_peers.is_empty()
    }
    pub(crate) fn strict_p2p_only(&self) -> bool {
        self.cfg.strict_p2p_only
    }
    pub(crate) fn allows_physical_breakout(&self) -> bool {
        self.cfg.need_p2p && self.is_running()
    }
    pub fn my_peer_id(&self) -> u32 {
        self.my_peer_id
    }
    pub fn instance_name(&self) -> &str {
        &self.cfg.instance_name
    }
    pub fn network_name(&self) -> &str {
        &self.cfg.network_name
    }
    pub fn local_udp_port(&self) -> u16 {
        self.bound_udp_port.load(Ordering::Acquire)
    }
    pub fn is_running(&self) -> bool {
        !self.closed.load(Ordering::Acquire)
    }
    pub fn peer_manager(&self) -> &Arc<PeerManager> {
        &self.peer_manager
    }
    pub fn refresh_topology(&self) {
        self.refresh_notify.notify_one();
    }
    pub fn codel_head_dropped(&self) -> u64 {
        self.outbound_sched.codel_head_dropped()
    }

    pub fn try_send_vsp_frame(&self, dst_peer_id: u32, payload: Bytes) -> std::io::Result<()> {
        self.try_send_vsp_frame_ex(
            dst_peer_id,
            1,
            TunnelTrafficClass::RealtimeControlOrAudio,
            payload,
        )
    }

    pub fn try_send_vsp_frame_ex(
        &self,
        dst_peer_id: u32,
        wire_path_epoch: u8,
        traffic_class: TunnelTrafficClass,
        payload: Bytes,
    ) -> std::io::Result<()> {
        self.try_send_vsp_frame_slice(dst_peer_id, wire_path_epoch, traffic_class, &payload)
    }

    pub(crate) fn try_send_vsp_frame_slice(
        &self,
        dst_peer_id: u32,
        wire_path_epoch: u8,
        traffic_class: TunnelTrafficClass,
        payload: &[u8],
    ) -> std::io::Result<()> {
        if self.closed.load(Ordering::Acquire) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "EasyTierRawPipe is closed",
            ));
        }
        let pkt = build_vsp_zc_packet(self.my_peer_id, dst_peer_id, wire_path_epoch, payload);
        let is_metered_relay =
            self.classify_peer_path(dst_peer_id) != Some(RawPeerLinkKind::PunchedP2p);
        self.outbound_sched
            .push_at(
                dst_peer_id,
                traffic_class,
                is_metered_relay,
                Instant::now(),
                pkt,
            )
            .map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "EasyTierRawPipe outbound worker closed",
                )
            })
    }

    pub fn poll_recv_vsp_frame_with_epoch(
        &self,
        cx: &mut Context<'_>,
    ) -> Poll<Option<(u32, u8, Bytes)>> {
        self.inbound.poll_pop(cx)
    }

    pub fn open_client_subscriber(&self) -> u64 {
        self.inbound.open_client_sub()
    }

    pub fn bind_client_subscriber_peer(&self, sub_id: u64, peer_id: u32) {
        self.inbound.bind_client_sub_peer(sub_id, peer_id);
    }

    pub fn close_client_subscriber(&self, sub_id: u64) {
        self.inbound.close_client_sub(sub_id);
    }

    pub fn poll_recv_client_vsp_frame_with_epoch(
        &self,
        sub_id: u64,
        cx: &mut Context<'_>,
    ) -> Poll<Option<(u32, u8, Bytes)>> {
        self.inbound.poll_pop_client_sub(sub_id, cx)
    }

    pub fn resolve_virtual_ip(&self, ip: IpAddr) -> Option<u32> {
        let canon = canonicalize_embedded_ip(ip);
        let guard = self
            .topology_cache
            .read()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(&pid) = guard.ip_to_peer.get(&canon) {
            return Some(pid);
        }
        if let Some((pid, _)) =
            vibe_quic_core::transport::decode_stateless_tunnel_ula(SocketAddr::new(canon, 47999))
            && guard.by_peer.contains_key(&pid)
        {
            return Some(pid);
        }
        None
    }

    pub fn probe_stun_roundtrip(
        &self,
        dst_peer_id: u32,
        tx_id: [u8; 12],
        req: Bytes,
        timeout: Duration,
    ) -> Option<(Bytes, u64)> {
        let rx = self.inbound.register_stun_waiter(tx_id);
        let t0 = Instant::now();
        let deadline = t0 + timeout;
        let retry_step = Duration::from_millis(320);
        loop {
            if self
                .try_send_vsp_frame_slice(
                    dst_peer_id,
                    1,
                    TunnelTrafficClass::RealtimeControlOrAudio,
                    &req,
                )
                .is_err()
            {
                self.inbound.unregister_stun_waiter(&tx_id);
                return None;
            }
            let now = Instant::now();
            if now >= deadline {
                self.inbound.unregister_stun_waiter(&tx_id);
                return None;
            }
            let wait = (deadline - now).min(retry_step);
            match rx.recv_timeout(wait) {
                Ok((resp, at)) => {
                    return Some((
                        resp,
                        (at.saturating_duration_since(t0).as_micros() as u64).max(1),
                    ));
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) if Instant::now() < deadline => {
                    continue;
                }
                Err(_) => {
                    self.inbound.unregister_stun_waiter(&tx_id);
                    return None;
                }
            }
        }
    }

    pub async fn recv_vsp_frame_with_epoch(&self) -> Option<(u32, u8, Bytes)> {
        poll_fn(|cx| self.poll_recv_vsp_frame_with_epoch(cx)).await
    }

    pub fn poll_recv_vsp_frame(&self, cx: &mut Context<'_>) -> Poll<Option<(u32, Bytes)>> {
        match self.inbound.poll_pop(cx) {
            Poll::Ready(Some((peer_id, _ep, body))) => Poll::Ready(Some((peer_id, body))),
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }

    pub async fn recv_vsp_frame(&self) -> Option<(u32, Bytes)> {
        poll_fn(|cx| self.poll_recv_vsp_frame(cx)).await
    }

    /// Lock-free O(1) peer link & RTT query (`PERF-R3-03`) backed by `AtomicPeerLinkCache`
    /// (zero `RwLock` read, zero `Vec` clone, zero `String` hostname allocation).
    #[inline]
    pub fn classify_peer_path_with_rtt(
        &self,
        peer_id: u32,
    ) -> Option<(RawPeerLinkKind, Option<u64>)> {
        let (fast, has_overflow) = self.atomic_link_cache.lookup_fast_with_rtt(peer_id);
        if fast.is_some() || !has_overflow {
            return fast;
        }
        let guard = self
            .topology_cache
            .read()
            .unwrap_or_else(|p| p.into_inner());
        guard.by_peer.get(&peer_id).map(|s| (s.link_kind, s.rtt_us))
    }

    #[inline]
    pub fn classify_peer_path(&self, peer_id: u32) -> Option<RawPeerLinkKind> {
        self.classify_peer_path_with_rtt(peer_id).map(|(k, _)| k)
    }

    pub(crate) fn overlay_cost(&self, peer_id: u32) -> Option<u32> {
        self.topology_cache
            .read()
            .ok()?
            .by_peer
            .get(&peer_id)?
            .overlay_cost
    }

    pub(crate) fn peer_underlay_lan_ipv4(&self, peer_id: u32) -> Option<std::net::Ipv4Addr> {
        self.topology_cache
            .read()
            .ok()?
            .by_peer
            .get(&peer_id)?
            .underlay_lan_ipv4
            .parse::<std::net::Ipv4Addr>()
            .ok()
    }

    pub fn reachable_peer_ids(&self) -> Vec<u32> {
        let guard = self
            .topology_cache
            .read()
            .unwrap_or_else(|p| p.into_inner());
        guard.ordered.iter().map(|s| s.peer_id).collect()
    }

    pub fn reachable_peers(&self) -> Vec<RawPeerPathSnapshot> {
        let guard = self
            .topology_cache
            .read()
            .unwrap_or_else(|p| p.into_inner());
        guard.ordered.clone()
    }

    pub fn status_report(&self) -> RawPipeStatusReport {
        let topo = self
            .topology_cache
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let err = self
            .last_conn_error
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let local_vip = if topo.local_virtual_ipv4.is_empty() {
            synthetic_mesh_ipv4_for_peer(self.my_peer_id).to_string()
        } else {
            topo.local_virtual_ipv4.clone()
        };
        let bootstrap_connected = topo.bootstrap_connected || self.cfg.bootstrap_peers.is_empty();
        RawPipeStatusReport {
            last_rendezvous: *self
                .last_rendezvous
                .lock()
                .unwrap_or_else(|e| e.into_inner()),
            handle: self.handle,
            instance_name: self.cfg.instance_name.clone(),
            hostname: self.cfg.hostname.clone(),
            network_name: self.cfg.network_name.clone(),
            my_peer_id: self.my_peer_id,
            listen_port: self.local_udp_port(),
            running: self.is_running(),
            bootstrap_connected,
            connected_server_count: topo.connected_server_count,
            bootstrap_rtt_us: topo.bootstrap_rtt_us,
            server_rtt_us: topo.server_rtt_us.clone(),
            route_sync_pending: topo.route_sync_pending,
            route_sync_stalled: topo.route_sync_stalled,
            route_retry_managed: !topo.pending_seeds.is_empty(),
            local_virtual_ipv4: local_vip,
            stun_nat_type: topo.stun_nat_type.clone(),
            error_msg: if bootstrap_connected {
                String::new()
            } else {
                err
            },
            strict_p2p_only: self.cfg.strict_p2p_only,
            tx_frames: self.outbound_sched.tx_frames(),
            rx_frames: self.inbound.rx_frames.load(Ordering::Relaxed),
            tx_dropped: self.outbound_sched.tx_dropped(),
            rx_dropped: self.inbound.rx_dropped.load(Ordering::Relaxed),
            reachable_peers: topo.ordered.clone(),
        }
    }

    pub fn shutdown(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        self.inbound.close();
        self.outbound_sched.close();
        let _ = self.stop_tx.send(true);
        let join_opt = self
            .worker_thread
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        if let Some(handle) = join_opt
            && handle.thread().id() != std::thread::current().id()
        {
            let _ = handle.join();
        }
    }
}

impl Drop for EasyTierRawPipe {
    fn drop(&mut self) {
        self.shutdown();
    }
}

static NEXT_PIPE_HANDLE: AtomicU64 = AtomicU64::new(1);
static DEFAULT_PIPE_HANDLE: AtomicU64 = AtomicU64::new(0);
static PIPE_REGISTRY: LazyLock<DashMap<u64, Arc<EasyTierRawPipe>>> = LazyLock::new(DashMap::new);
static PIPE_NAME_TO_HANDLE: LazyLock<DashMap<String, u64>> = LazyLock::new(DashMap::new);
static PIPE_START_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

fn collect_in_process_sibling_peers(raw_cfg: &PeerPipeConfig) -> Vec<Url> {
    let (target_inst, target_net) = (raw_cfg.instance_name.trim(), raw_cfg.network_name.trim());
    if target_inst.is_empty() || target_net.is_empty() {
        return Vec::new();
    }
    let sibling_ports: HashSet<u16> = PIPE_REGISTRY
        .iter()
        .filter(|e| {
            e.value().is_running()
                && e.value().instance_name() != target_inst
                && e.value().network_name() == target_net
        })
        .map(|e| e.value().local_udp_port())
        .filter(|&port| port != 0 && port != raw_cfg.listen_port)
        .collect();
    if sibling_ports.is_empty() {
        return Vec::new();
    }
    raw_cfg
        .bootstrap_peers
        .iter()
        .filter_map(|raw| {
            let t = raw.trim();
            Url::parse(t).ok().or_else(|| {
                (!t.contains("://"))
                    .then(|| Url::parse(&format!("udp://{t}")).ok())
                    .flatten()
            })
        })
        .filter(|url| {
            url.scheme().eq_ignore_ascii_case("udp")
                && url.port().is_some_and(|p| sibling_ports.contains(&p))
                && url.host_str().is_some_and(|h| {
                    h.trim_start_matches('[')
                        .trim_end_matches(']')
                        .parse::<IpAddr>()
                        .is_ok_and(|ip| canonicalize_embedded_ip(ip).is_loopback())
                })
        })
        .collect()
}

pub fn start_raw_pipe(cfg: PeerPipeConfig) -> Result<(u64, Arc<EasyTierRawPipe>), String> {
    start_raw_pipe_with(cfg, |_| {})
}

pub(crate) fn start_raw_pipe_with(
    mut cfg: PeerPipeConfig,
    configure: impl FnOnce(&easytier::common::config::TomlConfigLoader),
) -> Result<(u64, Arc<EasyTierRawPipe>), String> {
    let (stripped_peers, toml_cfg, evicted_old_pipe) = {
        let _guard = PIPE_START_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let sibling_loopback_peers = collect_in_process_sibling_peers(&cfg);
        let stripped = cfg.validate_and_sanitize()?;
        let toml = cfg.build_toml_config_with_extra_peers(&sibling_loopback_peers)?;
        configure(&toml);
        if let Some(handle) = PIPE_NAME_TO_HANDLE.get(&cfg.instance_name).map(|h| *h)
            && let Some(pipe) = get_raw_pipe(handle)
            && pipe.is_running()
            && pipe.updates.try_apply(
                &pipe.cfg,
                &cfg,
                easytier::common::config::ConfigLoader::get_peers(&toml),
            )
        {
            pipe.refresh_topology();
            return Ok((handle, pipe));
        }
        let old = PIPE_NAME_TO_HANDLE
            .remove(&cfg.instance_name)
            .and_then(|(_, old_h)| {
                if DEFAULT_PIPE_HANDLE.load(Ordering::Acquire) == old_h {
                    DEFAULT_PIPE_HANDLE.store(0, Ordering::Release);
                    vibe_quic_core::transport_ula::register_default_client_tunnel(None);
                }
                PIPE_REGISTRY.remove(&old_h).map(|(_, p)| p)
            });
        (stripped, toml, old)
    };
    if let Some(old_pipe) = evicted_old_pipe {
        old_pipe.shutdown();
        vibe_quic_core::nat_rendezvous::invalidate_observations();
    }

    let handle = NEXT_PIPE_HANDLE.fetch_add(1, Ordering::Relaxed);
    let inbound = Arc::new(InboundVspQueue::new());
    let outbound_sched = Arc::new(DualPriorityCoDelQueue::new());
    let topology_cache = Arc::new(RwLock::new(Arc::new(TopologyCache::default())));
    let atomic_link_cache = Arc::new(AtomicPeerLinkCache::new());
    let last_conn_error = Arc::new(RwLock::new(String::new()));
    let refresh_notify = Arc::new(tokio::sync::Notify::new());
    let closed = Arc::new(AtomicBool::new(false));
    let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
    let (startup_tx, startup_rx) =
        std::sync::mpsc::sync_channel::<Result<(u32, u16, Arc<PeerManager>), String>>(1);

    let (inbound_w, sched_w, cache_w, atomic_w, err_w, notify_w, closed_w) = (
        inbound.clone(),
        outbound_sched.clone(),
        topology_cache.clone(),
        atomic_link_cache.clone(),
        last_conn_error.clone(),
        refresh_notify.clone(),
        closed.clone(),
    );
    let (updates, mut change_rx) = crate::pipe_servers::Updates::new(&cfg);
    let relay_rules = cfg.relay_rules();
    let has_bootstrap_peers = !cfg.bootstrap_peers.is_empty();
    let (inst_name_w, cfg_listen_port) = (cfg.instance_name.clone(), cfg.listen_port);
    let bound_port_shared = Arc::new(AtomicU16::new(cfg.listen_port));
    let bound_port_w = bound_port_shared.clone();

    let worker = std::thread::Builder::new()
        .name(format!("et-raw-{}", handle))
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("et-vsp-pipe")
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = startup_tx.send(Err(format!("failed to build tokio runtime: {}", e)));
                    return;
                }
            };

            rt.block_on(async move {
                use easytier::common::config::ConfigLoader;
                let seeds = Arc::new(arc_swap::ArcSwap::from_pointee(toml_cfg.get_peers()));
                let instance = match create_native_instance(toml_cfg) {
                    Ok(instance) => instance,
                    Err(err) => {
                        let _ = startup_tx.send(Err(format!("failed to create raw pipe: {err:#}")));
                        return;
                    }
                };
                let Some(event_rx) = subscribe_native_instance_event(&instance) else {
                    let _ = startup_tx.send(Err("native event subscription unavailable".to_owned()));
                    return;
                };
                let peer_manager = instance.peer_manager().clone();
                if !relay_rules.is_empty() {
                    peer_manager.set_vv_relay_permissions(&relay_rules);
                }
                peer_manager
                    .add_packet_process_pipeline(Box::new(VspRawPacketFilter {
                        inbound: inbound_w.clone(),
                    }))
                    .await;

                if let Err(e) = instance.start().await {
                    instance.stop().await;
                    let _ =
                        startup_tx.send(Err(format!("failed to start raw pipe instance: {}", e)));
                    return;
                }

                let my_peer_id = instance.peer_id();
                let mut bound_port = detect_bound_udp_port(&instance, cfg_listen_port);
                for _ in 0..40 {
                    if bound_port != 0 {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    bound_port = detect_bound_udp_port(&instance, cfg_listen_port);
                }
                bound_port_w.store(bound_port, Ordering::Release);

                let pm_tx = peer_manager.clone();
                let sched_tx = sched_w.clone();
                let mut stop_tx_loop = stop_rx.clone();
                let tx_task = tokio::spawn(async move {
                    let mut batch = Vec::with_capacity(OUTBOUND_DRAIN_BATCH_MAX);
                    loop {
                        tokio::select! {
                            biased;
                            _ = stop_tx_loop.changed() => if *stop_tx_loop.borrow() { break; },
                            has_items = sched_tx.next_packet_batch(&mut batch, OUTBOUND_DRAIN_BATCH_MAX) => {
                                if !has_items {
                                    break;
                                }
                                for (dst_peer_id, pkt) in batch.drain(..) {
                                    let _ = pm_tx.send_msg_vsp_raw_bypass(pkt, dst_peer_id).await;
                                }
                            }
                        }
                    }
                });

                let topo_task = tokio::spawn(run_topology_and_event_loop(TopologyLoopArgs {
                    inst_name: inst_name_w,
                    has_bootstrap_peers,
                    inbound: inbound_w.clone(),
                    outbound: sched_w.clone(),
                    peer_manager: peer_manager.clone(),
                    instance: instance.clone(),
                    seeds: seeds.clone(),
                    bound_udp_port: bound_port_w,
                    event_rx,
                    topology_cache: cache_w,
                    atomic_link_cache: atomic_w,
                    last_conn_error: err_w,
                    refresh_notify: notify_w,
                    stop_rx: stop_rx.clone(),
                }));

                if startup_tx.send(Ok((my_peer_id, bound_port, peer_manager))).is_err() {
                    tx_task.abort();
                    topo_task.abort();
                    instance.stop().await;
                    return;
                }
                while !*stop_rx.borrow() {
                    tokio::select! {
                        biased;
                        stopped=stop_rx.changed()=>if stopped.is_err(){break},
                        change=change_rx.recv()=>match change {
                            Some(delta) => delta.apply(&instance,&seeds).await,
                            None => break,
                        }
                    }
                }
                closed_w.store(true, Ordering::Release);
                inbound_w.close();
                sched_w.close();
                tx_task.abort();
                topo_task.abort();
                instance.stop().await;
                drop(instance);
            });
            rt.shutdown_timeout(Duration::from_millis(350));
        })
        .map_err(|e| format!("failed to spawn raw pipe thread: {}", e))?;

    let (my_peer_id, bound_port, peer_manager) =
        match startup_rx.recv_timeout(Duration::from_secs(6)) {
            Ok(Ok(tuple)) => tuple,
            Ok(Err(err_msg)) => {
                let _ = worker.join();
                return Err(err_msg);
            }
            Err(e) => {
                let _ = stop_tx.send(true);
                return Err(format!("timed out waiting for raw pipe startup: {}", e));
            }
        };

    bound_port_shared.store(bound_port, Ordering::Release);
    let pipe = Arc::new(EasyTierRawPipe {
        handle,
        cfg: cfg.clone(),
        updates,
        last_rendezvous: Default::default(),
        my_peer_id,
        bound_udp_port: bound_port_shared,
        peer_manager,
        inbound,
        outbound_sched,
        topology_cache,
        atomic_link_cache,
        last_conn_error,
        refresh_notify,
        closed,
        stop_tx,
        worker_thread: Mutex::new(Some(worker)),
    });

    let raced_old_pipe = {
        let _guard = PIPE_START_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let raced = PIPE_NAME_TO_HANDLE
            .insert(cfg.instance_name.clone(), handle)
            .and_then(|old_h| PIPE_REGISTRY.remove(&old_h).map(|(_, p)| p));
        PIPE_REGISTRY.insert(handle, pipe.clone());
        DEFAULT_PIPE_HANDLE.store(handle, Ordering::Release);
        vibe_quic_core::transport_ula::register_default_client_tunnel(Some(
            EasyTierRawPipeBridge::new(pipe.clone())
                as Arc<dyn vibe_quic_core::transport::InProcessTunnelEndpoint>,
        ));
        raced
    };
    if let Some(raced) = raced_old_pipe {
        raced.shutdown();
    }

    push_pipe_diag(
        DIAG_LEVEL_INFO,
        "INFO",
        1200,
        "ET_RAW_PIPE_STARTED",
        "start_raw_pipe",
        &cfg.instance_name,
        &format!(
            "Started EasyTierRawPipe '{}' (handle={}, peer_id={}, udp_port={}, stripped={})",
            cfg.instance_name,
            handle,
            my_peer_id,
            pipe.local_udp_port(),
            stripped_peers
        ),
    );
    Ok((handle, pipe))
}

pub fn get_raw_pipe(handle: u64) -> Option<Arc<EasyTierRawPipe>> {
    (handle != 0)
        .then(|| PIPE_REGISTRY.get(&handle).map(|e| e.value().clone()))
        .flatten()
}

pub fn active_default_raw_pipe() -> Option<Arc<EasyTierRawPipe>> {
    let default_handle = DEFAULT_PIPE_HANDLE.load(Ordering::Acquire);
    if default_handle != 0
        && let Some(entry) = PIPE_REGISTRY.get(&default_handle)
    {
        return Some(entry.value().clone());
    }
    PIPE_REGISTRY.iter().next().map(|e| e.value().clone())
}

fn detach_raw_pipe(handle: u64) -> Option<Arc<EasyTierRawPipe>> {
    if handle == 0 {
        return None;
    }
    let (_, pipe) = PIPE_REGISTRY.remove(&handle)?;
    PIPE_NAME_TO_HANDLE.remove_if(pipe.instance_name(), |_, v| *v == handle);
    if DEFAULT_PIPE_HANDLE.load(Ordering::Acquire) == handle {
        let fallback = PIPE_REGISTRY.iter().next().map(|e| *e.key()).unwrap_or(0);
        DEFAULT_PIPE_HANDLE.store(fallback, Ordering::Release);
        let fallback_tun = get_raw_pipe(fallback).map(|p| {
            EasyTierRawPipeBridge::new(p)
                as Arc<dyn vibe_quic_core::transport::InProcessTunnelEndpoint>
        });
        vibe_quic_core::transport_ula::register_default_client_tunnel(fallback_tun);
    }
    Some(pipe)
}

pub(crate) fn finish_stop_raw_pipe(pipe: Arc<EasyTierRawPipe>) {
    let handle = pipe.handle();
    pipe.shutdown();
    vibe_quic_core::nat_rendezvous::invalidate_observations();
    push_pipe_diag(
        DIAG_LEVEL_INFO,
        "INFO",
        1201,
        "ET_RAW_PIPE_STOPPED",
        "stop_raw_pipe",
        pipe.instance_name(),
        &format!("handle={}", handle),
    );
}

pub fn stop_raw_pipe(handle: u64) -> bool {
    let Some(pipe) = detach_raw_pipe(handle) else {
        return false;
    };
    finish_stop_raw_pipe(pipe);
    true
}

pub(crate) fn take_raw_pipe_by_name(inst_name: &str) -> Option<Arc<EasyTierRawPipe>> {
    PIPE_NAME_TO_HANDLE
        .remove(inst_name)
        .and_then(|(_, handle)| detach_raw_pipe(handle))
}

pub(crate) fn take_unretained_raw_pipes_by_name(
    keep_names: &[String],
) -> Vec<Arc<EasyTierRawPipe>> {
    let to_stop: Vec<u64> = PIPE_REGISTRY
        .iter()
        .filter(|e| !keep_names.iter().any(|n| n == e.value().instance_name()))
        .map(|e| *e.key())
        .collect();
    to_stop.into_iter().filter_map(detach_raw_pipe).collect()
}

pub(crate) fn list_active_raw_pipes() -> Vec<Arc<EasyTierRawPipe>> {
    PIPE_REGISTRY.iter().map(|e| e.value().clone()).collect()
}
