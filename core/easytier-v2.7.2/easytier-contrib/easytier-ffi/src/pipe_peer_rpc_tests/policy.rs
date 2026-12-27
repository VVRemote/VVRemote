use super::*;

// Both users opted into a different server. The shared node here is willing
// to relay, so a sender-side refusal must be enforced by the VV client.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mixed_permissions_keep_rpc_but_reject_an_unapproved_gateway() {
    let mut guard = RpcFixture {
        handles: Vec::new(),
        _lock: FFI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner()),
    };
    let public = guard.node("allowed-by-server", true, true, false, "");
    let secret = uuid::Uuid::new_v4().to_string();
    let b = guard.node("other-client", false, false, false, &secret);
    let cfg: PeerPipeConfig = serde_json::from_value(serde_json::json!({
        "network_name": ROOM, "network_secret": secret, "instance_name": "restricted",
        "hostname": "restricted", "enable_upnp": false, "enable_ipv6": false,
        "bootstrap_peers": ["udp://permitted.invalid:11010", "udp://other.invalid:11010"],
        "relay_peers": ["udp://permitted.invalid:11010"]
    }))
    .unwrap();
    let (h, a) = start_raw_pipe_with(cfg.clone(), |config| {
        config.set_peers(vec![]);
        config.set_stun_servers(Some(vec![]));
        config.set_stun_servers_v6(Some(vec![]));
        config.set_tcp_stun_servers(Some(vec![]));
        config.set_listeners(vec![]);
        let mut flags = config.get_flags();
        flags.need_p2p = false;
        flags.disable_p2p = true;
        flags.disable_udp_hole_punching = true;
        flags.disable_tcp_hole_punching = true;
        config.set_flags(flags);
    })
    .unwrap();
    guard.handles.push(h);
    for end in [&a, &b] {
        // Keep this isolated while exposing the real configured URL to
        // the admission layer, just like an outgoing UDP connection.
        use easytier_core::tunnel::ring::{RingTunnel, create_ring_socket_pair};
        let (left, right) = create_ring_socket_pair(128);
        let remote_addr: url::Url = "udp://other.invalid:11010".parse().unwrap();
        let left = Box::new(RingTunnel::new(
            left,
            Some(easytier_proto::common::TunnelInfo {
                tunnel_type: "ring".into(),
                remote_addr: Some(remote_addr.into()),
                ..Default::default()
            }),
        ));
        let right = Box::new(RingTunnel::new(right, None));
        let (joined, admitted) = tokio::join!(
            end.peer_manager().add_client_tunnel(left),
            public.peer_manager().add_tunnel_as_server(right),
        );
        joined.unwrap();
        admitted.unwrap();
    }
    timeout(Duration::from_secs(12), async {
        while a.classify_peer_path(b.my_peer_id()).is_none()
            || b.classify_peer_path(a.my_peer_id()).is_none()
        {
            a.refresh_topology();
            b.refresh_topology();
            sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .unwrap();
    assert_indirect(&a, &b);
    let ca = EasyTierRawPipeBridge::new(a.clone());
    let cb = EasyTierRawPipeBridge::new(b.clone());
    verify_rpc(&ca, &cb).await;
    let data = build_vsp_zc_packet(a.my_peer_id(), b.my_peer_id(), 1, DATA);
    let result = a
        .peer_manager()
        .send_msg_vsp_raw_bypass(data, b.my_peer_id())
        .await;
    let rx = timeout(Duration::from_millis(500), b.recv_vsp_frame()).await;
    assert!(rx.is_err(), "actual unauthorized relay delivered VSP data");
    assert!(result.is_err());
    verify_data(&b, &a, false).await;
    verify_rpc(&cb, &ca).await;

    // Only permissions change. Keep the connection and route live while
    // switching authorization to the actual gateway and back again.
    let mut granted = cfg.clone();
    granted.relay_peers = Some(vec!["udp://other.invalid:11010".into()]);
    let (id, same) = start_raw_pipe_with(granted, |c| c.set_peers(vec![])).unwrap();
    assert_eq!(id, h);
    assert!(Arc::ptr_eq(&same, &a));
    tokio::join!(verify_data(&a, &b, true), verify_data(&b, &a, true));
    let (id, _) = start_raw_pipe_with(cfg, |c| c.set_peers(vec![])).unwrap();
    assert_eq!(id, h);
    let data = build_vsp_zc_packet(a.my_peer_id(), b.my_peer_id(), 1, DATA);
    assert!(
        a.peer_manager()
            .send_msg_vsp_raw_bypass(data, b.my_peer_id())
            .await
            .is_err()
    );
    verify_rpc(&ca, &cb).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connector_edits_do_not_replace_the_peer_or_listener() {
    use easytier::common::config::PeerConfig;
    let mut guard = RpcFixture {
        handles: Vec::new(),
        _lock: FFI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner()),
    };
    let open = |name: &str, labels: Vec<String>, endpoints: Vec<url::Url>| {
        let is_seed = labels.is_empty();
        let config = PeerPipeConfig {
            instance_name: name.into(),
            hostname: name.into(),
            network_name: if is_seed {
                name.into()
            } else {
                "hot-test-room".into()
            },
            network_secret: "local-hot-test".into(),
            enable_upnp: false,
            enable_ipv6: false,
            bootstrap_peers: labels,
            relay_peers: Some(vec![]),
            ..Default::default()
        };
        start_raw_pipe_with(config, |c| {
            c.set_peers(
                endpoints
                    .into_iter()
                    .map(|uri| PeerConfig {
                        uri,
                        peer_public_key: None,
                    })
                    .collect(),
            );
            c.set_listeners(vec!["udp://127.0.0.1:0".parse().unwrap()]);
            c.set_stun_servers(Some(vec![]));
            c.set_stun_servers_v6(Some(vec![]));
            c.set_tcp_stun_servers(Some(vec![]));
            let mut flags = c.get_flags();
            flags.bind_device = false;
            flags.relay_all_peer_rpc = is_seed;
            flags.need_p2p = false;
            flags.disable_p2p = true;
            c.set_flags(flags);
        })
        .unwrap()
    };
    let (ha, a) = open("seed-a", vec![], vec![]);
    guard.handles.push(ha);
    let (hb, b) = open("seed-b", vec![], vec![]);
    guard.handles.push(hb);
    let a_url: url::Url = format!("udp://127.0.0.1:{}", a.local_udp_port())
        .parse()
        .unwrap();
    let b_url: url::Url = format!("udp://127.0.0.1:{}", b.local_udp_port())
        .parse()
        .unwrap();
    let (h, first) = open(
        "hot-update",
        vec!["udp://a.invalid:11010".into()],
        vec![a_url.clone()],
    );
    guard.handles.push(h);
    let original = (first.my_peer_id(), first.local_udp_port());
    let client = &first;
    let wait_for = |n| async move {
        timeout(Duration::from_secs(8), async {
            loop {
                let s = client.status_report();
                if s.connected_server_count == n && s.server_rtt_us.len() == n {
                    break;
                }
                client.refresh_topology();
                sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("expected live connector count");
    };
    wait_for(1).await;
    let (next, second) = open(
        "hot-update",
        vec![
            "udp://a.invalid:11010".into(),
            "udp://b.invalid:11010".into(),
        ],
        vec![a_url.clone(), b_url.clone()],
    );
    assert_eq!(h, next);
    wait_for(2).await;
    let (after, third) = open(
        "hot-update",
        vec!["udp://b.invalid:11010".into()],
        vec![b_url.clone()],
    );
    assert_eq!(h, after);
    wait_for(1).await;
    sleep(Duration::from_millis(450)).await;
    assert!(
        !first
            .peer_manager()
            .get_foreign_network_client()
            .is_client_url_alive(&a_url)
    );
    assert!(
        first
            .peer_manager()
            .get_foreign_network_client()
            .is_client_url_alive(&b_url)
    );
    assert!(Arc::ptr_eq(&first, &second) && Arc::ptr_eq(&second, &third));
    assert_eq!(original, (third.my_peer_id(), third.local_udp_port()));
}
