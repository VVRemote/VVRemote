use super::*;

#[test]
fn maybe_spawn_scheduled_rebreakout_skips_lan_probes_for_relay_inflight_and_backoff() {
    use crate::congestion::KeepAliveTier;
    use crate::crypto_pair::VibeIdentity;
    use crate::endpoint::{VibeQuicClient, VibeQuicServer};
    use crate::lan_discovery::lan_cache_generation;
    use crate::protocol::PERM_ALL_DEFAULT;
    use crate::transport_ula::{InMemoryTunnelPair, InProcessTunnelEndpoint, TunnelTrafficClass};
    use bytes::Bytes;
    use std::io;
    use std::net::Ipv4Addr;
    use std::task::{Context, Poll};

    struct InspectableOverlayTunnel {
        inner: Arc<InMemoryTunnelPair>,
        link_class: Mutex<TransportLinkClass>,
        classify_calls: AtomicU64,
        underlay_lan_calls: AtomicU64,
        underlay_lan_ip: Ipv4Addr,
    }

    impl InProcessTunnelEndpoint for InspectableOverlayTunnel {
        fn local_peer_id(&self) -> u32 {
            self.inner.local_peer_id()
        }
        fn try_send_datagram(
            &self,
            dst_peer_id: u32,
            wire_path_epoch: u8,
            traffic_class: TunnelTrafficClass,
            payload: Bytes,
        ) -> io::Result<()> {
            self.inner
                .try_send_datagram(dst_peer_id, wire_path_epoch, traffic_class, payload)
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
                Some((
                    *self.link_class.lock().unwrap(),
                    Some(Duration::from_millis(5)),
                ))
            } else {
                None
            }
        }
        fn reachable_peers(&self) -> Vec<u32> {
            self.inner.reachable_peers()
        }
        fn allows_physical_breakout(&self) -> bool {
            true
        }
        fn peer_underlay_lan_ipv4(&self, _peer_id: u32) -> Option<Ipv4Addr> {
            self.underlay_lan_calls.fetch_add(1, Ordering::AcqRel);
            Some(self.underlay_lan_ip)
        }
    }

    let rt = crate::vibe_runtime();
    let (tun_cli, client, server) = rt.block_on(async {
        let srv_id = VibeIdentity::generate("race-fastpath-srv").unwrap();
        let cli_id = VibeIdentity::generate("race-fastpath-cli").unwrap();
        let (tun_srv, tun_cli_raw) = InMemoryTunnelPair::new_pair(
            9103,
            9104,
            TransportLinkClass::MeteredRelay { ceiling_kbps: None },
        );
        let tun_cli = Arc::new(InspectableOverlayTunnel {
            inner: tun_cli_raw,
            link_class: Mutex::new(TransportLinkClass::MeteredRelay { ceiling_kbps: None }),
            classify_calls: AtomicU64::new(0),
            underlay_lan_calls: AtomicU64::new(0),
            underlay_lan_ip: Ipv4Addr::new(192, 168, 1, 50),
        });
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
    let classify_0 = tun_cli.classify_calls.load(Ordering::Acquire);
    let underlay_0 = tun_cli.underlay_lan_calls.load(Ordering::Acquire);
    for _ in 0..50 {
        ctrl.poll_overlay_rebreakout(now_ns);
    }
    assert_eq!(
        tun_cli.classify_calls.load(Ordering::Acquire) - classify_0,
        50
    );
    assert_eq!(
        tun_cli.underlay_lan_calls.load(Ordering::Acquire) - underlay_0,
        0
    );

    // 2. PunchedP2p with breakout_in_flight=true must skip LAN probes and preserve backoff state.
    *tun_cli.link_class.lock().unwrap() = TransportLinkClass::PunchedP2p;
    ctrl.breakout_in_flight.store(true, Ordering::Release);
    let classify_1 = tun_cli.classify_calls.load(Ordering::Acquire);
    let underlay_1 = tun_cli.underlay_lan_calls.load(Ordering::Acquire);
    for _ in 0..50 {
        ctrl.poll_overlay_rebreakout(now_ns);
    }
    assert_eq!(
        tun_cli.classify_calls.load(Ordering::Acquire) - classify_1,
        50
    );
    assert_eq!(
        tun_cli.underlay_lan_calls.load(Ordering::Acquire) - underlay_1,
        0
    );
    {
        let g = ctrl.inner.lock().unwrap();
        assert!(g.relay_seen);
        assert_eq!(g.next_breakout_allowed_ns, now_ns + 60_000_000_000);
    }

    // 3. An eligible overlay gets one classification and one LAN check.
    // The cache test covers repeated lookups and TTL expiry independently.
    ctrl.breakout_in_flight.store(false, Ordering::Release);
    ctrl.poll_overlay_rebreakout(now_ns);
    assert_eq!(
        tun_cli.classify_calls.load(Ordering::Acquire) - classify_1,
        51
    );
    assert_eq!(
        tun_cli.underlay_lan_calls.load(Ordering::Acquire) - underlay_1,
        1
    );

    // 4. The network-change hook must invalidate cached subnets immediately.
    let generation = lan_cache_generation();
    ctrl.reset_anti_flap_for_network_change();
    assert_ne!(lan_cache_generation(), generation);
    drop(client);
    drop(server);
}

#[test]
#[ignore]
fn bench_vibe_client_wait_video_punched_p2p_overlay() {
    use crate::congestion::KeepAliveTier;
    use crate::crypto_pair::VibeIdentity;
    use crate::endpoint::{VibeQuicClient, VibeQuicServer};
    use crate::protocol::PERM_ALL_DEFAULT;
    use crate::transport_ula::{
        InMemoryTunnelPair, InProcessTunnelEndpoint, TunnelTrafficClass,
        register_default_client_tunnel,
    };
    use bytes::Bytes;
    use std::io;
    use std::net::Ipv4Addr;
    use std::task::{Context, Poll};

    struct SameLanOverlayTunnel {
        inner: Arc<InMemoryTunnelPair>,
        underlay_lan_ip: Ipv4Addr,
    }

    impl InProcessTunnelEndpoint for SameLanOverlayTunnel {
        fn local_peer_id(&self) -> u32 {
            self.inner.local_peer_id()
        }
        fn try_send_datagram(
            &self,
            dst_peer_id: u32,
            wire_path_epoch: u8,
            traffic_class: TunnelTrafficClass,
            payload: Bytes,
        ) -> io::Result<()> {
            self.inner
                .try_send_datagram(dst_peer_id, wire_path_epoch, traffic_class, payload)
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
        fn reachable_peers(&self) -> Vec<u32> {
            self.inner.reachable_peers()
        }
        fn allows_physical_breakout(&self) -> bool {
            true
        }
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
