//! Operator opt-in only. Use a dedicated shared node. Each run creates a
//! random room and fresh identities, never the installed user's configuration.
use super::*;
use std::time::Instant;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires an operator-selected EasyTier shared node"]
async fn deployed_peer_rpc() {
    let seed = std::env::var("VV_TEST_MESH_SEED").expect("VV_TEST_MESH_SEED required");
    let deny = std::env::var("VV_TEST_MESH_MODE").as_deref() == Ok("deny");
    let normal = std::env::var("VV_TEST_MESH_MODE").as_deref() == Ok("auto");
    let mut guard = RpcFixture {
        handles: Vec::new(),
        _lock: FFI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner()),
    };
    let room = format!("vv-check-{}", uuid::Uuid::new_v4());
    let secret = uuid::Uuid::new_v4().to_string();
    let mut node = |name: &str| {
        let cfg = PeerPipeConfig {
            instance_name: name.into(),
            hostname: name.into(),
            network_name: room.clone(),
            network_secret: secret.clone(),
            bootstrap_peers: seed.split(',').map(|s| s.trim().to_string()).collect(),
            enable_upnp: false,
            enable_ipv6: false,
            strict_p2p_only: !deny,
            ..Default::default()
        };
        let (h, p) = start_raw_pipe_with(cfg, |c| {
            if normal {
                return;
            }
            // Force all discovery and candidate exchange over the deployed
            // server. The native VSP socket remains available for direct media.
            c.set_stun_servers(Some(vec![]));
            c.set_stun_servers_v6(Some(vec![]));
            c.set_tcp_stun_servers(Some(vec![]));
            let mut flags = c.get_flags();
            // Negative control must reach the server even if the selected
            // address normally forces direct-only on the client.
            if deny {
                flags.p2p_only = false;
                flags.disable_relay_data = false;
            }
            if !seed.contains(',') {
                let protocol = seed.split_once("://").unwrap().0;
                let mut peers = c.get_peers();
                peers.retain(|p| p.uri.scheme() == protocol);
                assert_eq!(peers.len(), 1);
                c.set_peers(peers);
            }
            flags.disable_p2p = true;
            flags.need_p2p = false;
            flags.disable_udp_hole_punching = true;
            flags.disable_tcp_hole_punching = true;
            c.set_flags(flags);
        })
        .unwrap();
        guard.handles.push(h);
        p
    };
    let start = Instant::now();
    let a = node("vv-test-client");
    let b = node("vv-test-host");
    let routes = timeout(Duration::from_secs(25), async {
        loop {
            if a.classify_peer_path(b.my_peer_id()).is_some()
                && b.classify_peer_path(a.my_peer_id()).is_some()
            {
                break;
            }
            a.refresh_topology();
            b.refresh_topology();
            sleep(Duration::from_millis(80)).await;
        }
    })
    .await;
    for p in [&a, &b] {
        let s = p.status_report();
        println!(
            "verified_server_stats={} per_server_latency={}",
            s.server_rtt_us.len(),
            s.server_rtt_us.values().any(|&us| us > 0)
        );
        println!(
            "seed_connected={} seed_rtt_us={} routes={} stalled={} strict={}",
            s.bootstrap_connected,
            s.bootstrap_rtt_us,
            s.reachable_peers.len(),
            s.route_sync_stalled,
            s.strict_p2p_only
        );
    }
    routes.expect("no device route via shared server");
    println!("route_ms={}", start.elapsed().as_millis());
    if !normal {
        assert_indirect(&a, &b)
    }
    let client = EasyTierRawPipeBridge::new(a.clone());
    let host = EasyTierRawPipeBridge::new(b.clone());
    if deny {
        // This opt-in negative control deliberately removes client-side
        // restrictions on BOTH endpoints, otherwise it only tests local policy.
        for p in [&a, &b] {
            let grants: Vec<_> = seed
                .split(',')
                .map(|s| (s.trim().to_string(), true))
                .collect();
            p.peer_manager().set_vv_relay_permissions(&grants);
        }
        verify_rpc(&client, &host).await;
        tokio::join!(verify_data(&a, &b, false), verify_data(&b, &a, false));
        verify_rpc(&host, &client).await;
        assert_indirect(&a, &b);
        println!("RPC both directions OK. Data blocked both directions with permissive endpoints.");
        return;
    }
    let id = VibeIdentity::generate("test-viewer").unwrap();
    let identity = VibeIdentity::generate("test-host").unwrap();
    let pin = identity.ed25519_pubkey;
    let uuid = uuid::Uuid::new_v4().to_string();
    let server = VibeQuicServer::bind_with_tunnel(
        "0.0.0.0:0".parse().unwrap(),
        identity,
        bootstrap(&uuid),
        Some(host),
    )
    .unwrap();
    if !normal {
        let stamp = Instant::now();
        verify_peer_identity(client.clone(), b.my_peer_id(), pin);
        println!("identity_ms={}", stamp.elapsed().as_millis());
    }
    server.authorize_ed25519_pubkey(id.ed25519_pubkey, PERM_ALL_DEFAULT);
    let vip = a
        .status_report()
        .reachable_peers
        .iter()
        .find(|p| p.peer_id == b.my_peer_id())
        .unwrap()
        .virtual_ipv4
        .clone();
    let stamp = Instant::now();
    vibe_quic_core::transport_ula::register_default_client_tunnel(Some(client));
    let c = timeout(
        Duration::from_secs(4),
        VibeQuicClient::connect_pinned(format!("{vip}:47999").parse().unwrap(), &id, pin),
    )
    .await
    .expect("session timeout")
    .expect("session denied");
    assert_eq!(
        timeout(Duration::from_secs(2), c.fetch_bootstrap(""))
            .await
            .unwrap()
            .unwrap()
            .server_uuid,
        uuid
    );
    println!("connect_bootstrap_ms={}", stamp.elapsed().as_millis());
    verify_video_session(&server, &c).await;
    if !normal {
        assert_indirect(&a, &b);
        assert_eq!(c.effective_server_addr().port(), server.local_addr().port());
        assert_eq!(a.status_report().rx_frames + b.status_report().rx_frames, 0);
    }
    println!(
        "verified_media_frames=3 verified_bytes=55296 overlay_rx={} effective_port_is_host={}",
        a.status_report().rx_frames + b.status_report().rx_frames,
        c.effective_server_addr().port() == server.local_addr().port()
    );
    if !normal && std::env::var_os("VV_TEST_MESH_HOLD").is_some() {
        for _ in 0..8 {
            sleep(Duration::from_secs(5)).await;
            verify_peer_identity(EasyTierRawPipeBridge::new(a.clone()), b.my_peer_id(), pin);
            let info = timeout(Duration::from_secs(2), c.fetch_bootstrap(""))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(info.server_uuid, uuid);
            assert!(server.active_client_ed25519_status().0);
        }
        assert_indirect(&a, &b);
        assert_eq!(a.status_report().rx_frames + b.status_report().rx_frames, 0);
        println!("hold_40s_verified=true overlay_rx=0");
    }
    c.close();
    server.shutdown();
}
