//! Recover one stalled seed connection at a time while the mesh is idle.
//! Keep the instance, UDP listener and local peer identity alive.
use std::time::{Duration, Instant};

pub(crate) type SeedConn = (u32, uuid::Uuid);
// One route RPC can take three seconds. Give it a full attempt plus a
// scheduling margin. Only an idle seed with no routing evidence qualifies.
const RETRY_SECONDS: [u64; 4] = [4, 9, 20, 60];
const REPORT_STALL_AFTER: Duration = Duration::from_secs(8);

#[derive(Default)]
pub(crate) struct BootstrapRetry {
    waiting: Option<(SeedConn, Instant)>,
    traffic: (u64, u64),
    attempts: usize,
    last_target: Option<SeedConn>,
    pending_since: Option<Instant>,
}

impl BootstrapRetry {
    // Socket churn must neither hide a long wait nor carry a previous
    // socket's close deadline onto a newly connected transport.
    pub(crate) fn stalled(&mut self, now: Instant, pending: bool, ready: bool) -> bool {
        if ready {
            self.pending_since = None;
        }
        pending
            && !ready
            && now.saturating_duration_since(*self.pending_since.get_or_insert(now))
                >= REPORT_STALL_AFTER
    }

    pub(crate) fn candidate(&self, seeds: &[SeedConn]) -> Option<SeedConn> {
        if let Some((id, _)) = self.waiting
            && seeds.contains(&id)
        {
            return Some(id);
        }
        let last = self.last_target;
        seeds
            .iter()
            .copied()
            .filter(|s| Some(*s) > last)
            .min()
            .or_else(|| seeds.iter().copied().min())
    }

    pub(crate) fn observe(
        &mut self,
        now: Instant,
        stalled: Option<SeedConn>,
        has_route: bool,
        active_client: bool,
        traffic: (u64, u64),
    ) -> Option<SeedConn> {
        let busy = active_client || self.traffic != traffic;
        self.traffic = traffic;
        if has_route || busy {
            self.waiting = None;
            self.attempts = 0;
            self.last_target = None;
            return None;
        }
        let Some(conn) = stalled else {
            // Transport reconnecting. A replacement socket starts its own
            // grace period but does not reset the backoff.
            self.waiting = None;
            return None;
        };
        // Keep the slow cadence after the initial retries. A server can
        // become usable much later without dropping its WebSocket.
        let delay = RETRY_SECONDS[self.attempts.min(RETRY_SECONDS.len() - 1)];
        let (id, since) = self.waiting.get_or_insert((conn, now));
        if *id != conn {
            self.waiting = Some((conn, now));
            return None;
        }
        if now.saturating_duration_since(*since) < Duration::from_secs(delay) {
            return None;
        }
        self.waiting = None;
        self.attempts = self.attempts.saturating_add(1);
        self.last_target = Some(conn);
        Some(conn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_back_off_without_exhausting_and_never_recycle_a_new_socket() {
        let mut state = BootstrapRetry::default();
        let start = Instant::now();
        let mut tick =
            |t: u64, id| state.observe(start + Duration::from_secs(t), id, false, false, (0, 0));
        let a = Some((7, uuid::Uuid::new_v4()));
        let b = Some((7, uuid::Uuid::new_v4()));
        assert_eq!(tick(0, a), None);
        assert_eq!(tick(3, a), None);
        assert_eq!(tick(4, b), None);
        assert_eq!(tick(7, b), None);
        assert_eq!(tick(8, b), b);
        assert_eq!(tick(9, None), None);
        assert_eq!(tick(10, a), None);
        assert_eq!(tick(18, a), None);
        assert_eq!(tick(19, a), a);
        assert_eq!(tick(20, b), None);
        assert_eq!(tick(39, b), None);
        assert_eq!(tick(40, b), b);
        assert_eq!(tick(41, b), None);
        assert_eq!(tick(100, b), None);
        assert_eq!(tick(101, b), b);
        assert_eq!(tick(102, a), None);
        assert_eq!(tick(161, a), None);
        assert_eq!(tick(162, a), a);
        assert_eq!(tick(163, b), None);
        assert_eq!(tick(6000, b), b);
        assert_eq!(tick(6001, b), None);
    }

    #[test]
    fn stalled_seed_status_survives_socket_rotation_but_clears_on_real_sync() {
        let mut guard = BootstrapRetry::default();
        let start = Instant::now();
        let a = (12, uuid::Uuid::new_v4());
        let b = (42, uuid::Uuid::new_v4());
        assert_eq!(guard.candidate(&[b, a]), Some(a));
        assert!(!guard.stalled(start, true, false));
        assert_eq!(guard.observe(start, Some(a), false, false, (0, 0)), None);
        assert_eq!(
            guard.observe(
                start + Duration::from_secs(4),
                Some(a),
                false,
                false,
                (0, 0)
            ),
            Some(a)
        );
        assert_eq!(guard.candidate(&[b, a]), Some(b));
        assert!(!guard.stalled(start + Duration::from_secs(6), false, false));
        assert!(guard.stalled(start + Duration::from_secs(8), true, false));
        assert!(!guard.stalled(start + Duration::from_secs(9), false, true));
        assert!(!guard.stalled(start + Duration::from_secs(10), true, false));
    }

    #[test]
    fn route_or_client_or_traffic_cancels_pending_reconnect() {
        for (ready, client, io) in [
            (true, false, (0, 0)),
            (false, true, (0, 0)),
            (false, false, (1, 0)),
            (false, false, (0, 1)),
        ] {
            let mut state = BootstrapRetry::default();
            let start = Instant::now();
            let a = Some((7, uuid::Uuid::new_v4()));
            assert_eq!(state.observe(start, a, false, false, (0, 0)), None);
            let late = start + Duration::from_secs(40);
            assert_eq!(state.observe(late, a, ready, client, io), None);
            assert_eq!(state.observe(late, a, false, false, io), None);
            assert_eq!(state.attempts, 0);
        }
    }

    /// The first local seed answers transport pings but runs no routing
    /// protocol. Only the replacement accepts OSPF. No external network or
    /// access to a paired machine is required.
    #[test]
    fn idle_wss_seed_reconnects_without_changing_the_local_peer() {
        use crate::pipe_config::PeerPipeConfig;
        use crate::pipe_scheduler::InboundVspQueue;
        use crate::pipe_topology::{TopologyLoopArgs, run_topology_and_event_loop};
        use easytier::{
            common::config::ConfigLoader,
            instance::factory::{create_native_instance, subscribe_native_instance_event},
            tunnel::websocket::WsTunnelListener,
        };
        use easytier_core::socket::SocketListener;
        use std::sync::Arc;

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let mut listener = WsTunnelListener::new("wss://127.0.0.1:0/".parse().unwrap());
            listener.listen().await.unwrap();
            let seed = PeerPipeConfig {
                instance_name: "test-seed".into(),
                hostname: "seed".into(),
                network_name: uuid::Uuid::new_v4().to_string(),
                network_secret: uuid::Uuid::new_v4().to_string(),
                enable_ipv6: false,
                enable_upnp: false,
                ..Default::default()
            };
            let mut cfg = seed.clone();
            cfg.instance_name = "test-client".into();
            cfg.hostname = "client".into();
            let loader = cfg
                .build_toml_config_with_extra_peers(&[listener.local_url()])
                .unwrap();
            loader.set_listeners(vec![]);
            loader.set_stun_servers(Some(vec![]));
            loader.set_stun_servers_v6(Some(vec![]));
            let seeds = loader.get_peers();
            let client = create_native_instance(loader).unwrap();
            let local_id = client.peer_id();
            let event_rx = subscribe_native_instance_event(&client).unwrap();
            let make_seed = || {
                let c = seed.build_toml_config().unwrap();
                c.set_stun_servers(Some(vec![]));
                c.set_stun_servers_v6(Some(vec![]));
                c.set_listeners(vec![]);
                create_native_instance(c).unwrap()
            };
            // The first manager accepts the socket but its route tasks
            // have not started. Only the replacement runs OSPF.
            let first = make_seed();
            let second = make_seed();
            second.start().await.unwrap();
            client.start().await.unwrap();
            let cache = Arc::new(arc_swap::ArcSwap::from_pointee(
                crate::pipe_topology::TopologyCache::default(),
            ));
            let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
            let watch = tokio::spawn(run_topology_and_event_loop(TopologyLoopArgs {
                inst_name: cfg.instance_name,
                has_bootstrap_peers: true,
                peer_manager: client.peer_manager().clone(),
                instance: client.clone(),
                seeds: Arc::new(arc_swap::ArcSwap::from_pointee(seeds)),
                event_rx,
                topology_cache: cache.clone(),
                stop_rx,
                inbound: Arc::new(InboundVspQueue::new()),
                outbound: Arc::default(),
                bound_udp_port: Arc::default(),
                atomic_link_cache: Arc::default(),
                last_conn_error: Arc::default(),
                refresh_notify: Arc::default(),
            }));
            let scenario = async {
                first
                    .peer_manager()
                    .add_tunnel_as_server(listener.accept().await.unwrap())
                    .await
                    .unwrap();
                loop {
                    let state = cache.load_full();
                    if state.route_sync_pending && state.bootstrap_rtt_us > 0 {
                        assert!(state.bootstrap_connected && state.ordered.is_empty());
                        assert!(state.ip_to_peer.is_empty());
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                second
                    .peer_manager()
                    .add_tunnel_as_server(listener.accept().await.unwrap())
                    .await
                    .unwrap();
                loop {
                    let state = cache.load_full();
                    if state.bootstrap_connected
                        && !state.route_sync_pending
                        && state.bootstrap_rtt_us > 0
                    {
                        assert!(state.ordered.is_empty());
                        assert_eq!(local_id, client.peer_id());
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            };
            // Keep the regression test far below the old 25 s first retry,
            // including the real WebSocket reopen and routing exchange.
            let res = tokio::time::timeout(Duration::from_secs(14), scenario).await;
            let _ = stop_tx.send(true);
            watch.await.unwrap();
            client.stop().await;
            second.stop().await;
            res.expect("idle WSS connector did not recover");
        });
    }
}
