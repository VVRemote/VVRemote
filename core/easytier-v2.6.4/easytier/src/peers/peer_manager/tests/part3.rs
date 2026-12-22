use super::*;

    async fn connect_peer_manager_with<C: TunnelConnector + Debug + 'static, L: TunnelListener>(
        client_mgr: Arc<PeerManager>,
        server_mgr: &Arc<PeerManager>,
        mut client: C,
        server: &mut L,
    ) {
        server.listen().await.unwrap();

        tokio::spawn(async move {
            client.set_bind_addrs(vec![]);
            client_mgr.try_direct_connect(client).await.unwrap();
        });

        server_mgr
            .add_client_tunnel(server.accept().await.unwrap(), false)
            .await
            .unwrap();
    }

    #[rstest::rstest]
    #[tokio::test]
    #[serial_test::serial(forward_packet_test)]
    async fn forward_packet(
        #[values("tcp", "udp", "wg", "quic")] proto1: &str,
        #[values("tcp", "udp", "wg", "quic")] proto2: &str,
    ) {
        use crate::proto::{
            rpc_impl::RpcController,
            tests::{GreetingClientFactory, SayHelloRequest},
        };

        let peer_mgr_a = create_mock_peer_manager_with_mock_stun(NatType::Unknown).await;
        register_service(&peer_mgr_a.peer_rpc_mgr, "", 0, "hello a");

        let peer_mgr_b = create_mock_peer_manager_with_mock_stun(NatType::Unknown).await;

        let peer_mgr_c = create_mock_peer_manager_with_mock_stun(NatType::Unknown).await;
        register_service(&peer_mgr_c.peer_rpc_mgr, "", 0, "hello c");

        let mut listener1 = create_listener_by_url(
            &format!("{}://0.0.0.0:31013", proto1).parse().unwrap(),
            peer_mgr_b.get_global_ctx(),
        )
        .unwrap();
        let connector1 = create_connector_by_url(
            format!("{}://127.0.0.1:31013", proto1).as_str(),
            &peer_mgr_a.get_global_ctx(),
            crate::tunnel::IpVersion::Both,
        )
        .await
        .unwrap();
        connect_peer_manager_with(peer_mgr_a.clone(), &peer_mgr_b, connector1, &mut listener1)
            .await;

        wait_route_appear(peer_mgr_a.clone(), peer_mgr_b.clone())
            .await
            .unwrap();

        let mut listener2 = create_listener_by_url(
            &format!("{}://0.0.0.0:31014", proto2).parse().unwrap(),
            peer_mgr_c.get_global_ctx(),
        )
        .unwrap();
        let connector2 = create_connector_by_url(
            format!("{}://127.0.0.1:31014", proto2).as_str(),
            &peer_mgr_b.get_global_ctx(),
            crate::tunnel::IpVersion::Both,
        )
        .await
        .unwrap();
        connect_peer_manager_with(peer_mgr_b.clone(), &peer_mgr_c, connector2, &mut listener2)
            .await;

        wait_route_appear(peer_mgr_a.clone(), peer_mgr_c.clone())
            .await
            .unwrap();

        let stub = peer_mgr_a
            .peer_rpc_mgr
            .rpc_client()
            .scoped_client::<GreetingClientFactory<RpcController>>(
                peer_mgr_a.my_peer_id,
                peer_mgr_c.my_peer_id,
                "".to_string(),
            );

        let ret = stub
            .say_hello(
                RpcController::default(),
                SayHelloRequest {
                    name: "abc".to_string(),
                },
            )
            .await
            .unwrap();

        assert_eq!(ret.greeting, "hello c abc!");
    }

    #[tokio::test]
    async fn communicate_between_enc_and_non_enc() {
        let create_mgr = |enable_encryption| async move {
            let (s, _r) = create_packet_recv_chan();
            let mock_global_ctx = get_mock_global_ctx();
            mock_global_ctx.set_flags(Flags {
                enable_encryption,
                data_compress_algo: CompressionAlgoPb::Zstd.into(),
                ..Default::default()
            });
            let peer_mgr = Arc::new(PeerManager::new(RouteAlgoType::Ospf, mock_global_ctx, s));
            peer_mgr.run().await.unwrap();
            peer_mgr
        };

        let peer_mgr_a = create_mgr(true).await;
        let peer_mgr_b = create_mgr(false).await;

        connect_peer_manager(peer_mgr_a.clone(), peer_mgr_b.clone()).await;

        // wait 5sec should not crash.
        tokio::time::sleep(Duration::from_secs(5)).await;

        // both mgr should alive
        let mgr_c = create_mgr(true).await;
        connect_peer_manager(peer_mgr_a.clone(), mgr_c.clone()).await;
        wait_route_appear(mgr_c, peer_mgr_a).await.unwrap();

        let mgr_d = create_mgr(false).await;
        connect_peer_manager(peer_mgr_b.clone(), mgr_d.clone()).await;
        wait_route_appear(mgr_d, peer_mgr_b).await.unwrap();
    }

    #[tokio::test]
    async fn test_avoid_relay_data() {
        // a->b->c
        // a->d->e->c
        let peer_mgr_a = create_mock_peer_manager_with_mock_stun(NatType::Unknown).await;
        let peer_mgr_b = create_mock_peer_manager_with_mock_stun(NatType::Unknown).await;
        let peer_mgr_c = create_mock_peer_manager_with_mock_stun(NatType::Unknown).await;
        let peer_mgr_d = create_mock_peer_manager_with_mock_stun(NatType::Unknown).await;
        let peer_mgr_e = create_mock_peer_manager_with_mock_stun(NatType::Unknown).await;

        println!("peer_mgr_a: {}", peer_mgr_a.my_peer_id);
        println!("peer_mgr_b: {}", peer_mgr_b.my_peer_id);
        println!("peer_mgr_c: {}", peer_mgr_c.my_peer_id);
        println!("peer_mgr_d: {}", peer_mgr_d.my_peer_id);
        println!("peer_mgr_e: {}", peer_mgr_e.my_peer_id);

        connect_peer_manager(peer_mgr_a.clone(), peer_mgr_b.clone()).await;
        connect_peer_manager(peer_mgr_b.clone(), peer_mgr_c.clone()).await;

        connect_peer_manager(peer_mgr_a.clone(), peer_mgr_d.clone()).await;
        connect_peer_manager(peer_mgr_d.clone(), peer_mgr_e.clone()).await;
        connect_peer_manager(peer_mgr_e.clone(), peer_mgr_c.clone()).await;

        // when b's avoid_relay_data is false, a->c should route through b and cost is 2
        wait_route_appear_with_cost(peer_mgr_a.clone(), peer_mgr_c.my_peer_id, Some(2))
            .await
            .unwrap();
        let ret = peer_mgr_a
            .get_route()
            .get_next_hop_with_policy(peer_mgr_c.my_peer_id, NextHopPolicy::LeastCost)
            .await;
        assert_eq!(ret, Some(peer_mgr_b.my_peer_id));

        // when b's avoid_relay_data is true, a->c should route through d and e, cost is 3
        peer_mgr_b
            .get_global_ctx()
            .set_avoid_relay_data_preference(true);
        tokio::time::sleep(Duration::from_secs(2)).await;
        if wait_route_appear_with_cost(peer_mgr_a.clone(), peer_mgr_c.my_peer_id, Some(3))
            .await
            .is_err()
        {
            panic!(
                "route not appear, a route table: {}, table: {:#?}",
                peer_mgr_a.get_route().dump().await,
                peer_mgr_a.get_route().list_routes().await
            )
        }

        let ret = peer_mgr_a
            .get_route()
            .get_next_hop_with_policy(peer_mgr_c.my_peer_id, NextHopPolicy::LeastCost)
            .await;
        assert_eq!(ret, Some(peer_mgr_d.my_peer_id));

        println!("route table: {:#?}", peer_mgr_a.list_routes().await);

        // drop e, path should go back to through b
        drop(peer_mgr_e);
        wait_route_appear_with_cost(peer_mgr_a.clone(), peer_mgr_c.my_peer_id, Some(2))
            .await
            .unwrap();
        let ret = peer_mgr_a
            .get_route()
            .get_next_hop_with_policy(peer_mgr_c.my_peer_id, NextHopPolicy::LeastCost)
            .await;
        assert_eq!(ret, Some(peer_mgr_b.my_peer_id));
    }

    #[tokio::test]
    async fn test_client_inbound_blackhole() {
        let peer_mgr_a = create_mock_peer_manager_with_mock_stun(NatType::Unknown).await;
        let peer_mgr_b = create_mock_peer_manager_with_mock_stun(NatType::Unknown).await;

        // a is client, b is server

        let (a_ring, b_ring) = create_ring_tunnel_pair();
        let a_ring = Box::new(TunnelWithFilter::new(
            a_ring,
            DropSendTunnelFilter::new(2, 50000),
        ));

        let a_mgr_copy = peer_mgr_a.clone();
        tokio::spawn(async move {
            a_mgr_copy.add_client_tunnel(a_ring, false).await.unwrap();
        });
        let b_mgr_copy = peer_mgr_b.clone();
        tokio::spawn(async move {
            b_mgr_copy.add_tunnel_as_server(b_ring, true).await.unwrap();
        });

        wait_for_condition(
            || async {
                let peers = peer_mgr_a.list_peers().await;
                peers.is_empty()
            },
            Duration::from_secs(10),
        )
        .await;
    }

    #[tokio::test]
    async fn close_conn_in_peer_map() {
        let peer_mgr_a = create_mock_peer_manager_with_mock_stun(NatType::Unknown).await;
        let peer_mgr_b = create_mock_peer_manager_with_mock_stun(NatType::Unknown).await;
        connect_peer_manager(peer_mgr_a.clone(), peer_mgr_b.clone()).await;
        wait_route_appear(peer_mgr_a.clone(), peer_mgr_b.clone())
            .await
            .unwrap();

        let conns = peer_mgr_a
            .get_peer_map()
            .list_peer_conns(peer_mgr_b.my_peer_id)
            .await;
        assert!(conns.is_some());
        let conn_info = conns.as_ref().unwrap().first().unwrap();

        peer_mgr_a
            .close_peer_conn(peer_mgr_b.my_peer_id, &conn_info.conn_id.parse().unwrap())
            .await
            .unwrap();

        wait_for_condition(
            || async {
                let peers = peer_mgr_a.list_peers().await;
                peers.is_empty()
            },
            Duration::from_secs(10),
        )
        .await;
        // a is client, b is server
    }

    #[tokio::test]
    async fn close_conn_in_foreign_network_client() {
        let peer_mgr_server = create_mock_peer_manager_with_name("server".to_string()).await;
        let peer_mgr_client = create_mock_peer_manager_with_name("client".to_string()).await;
        connect_peer_manager(peer_mgr_client.clone(), peer_mgr_server.clone()).await;
        wait_for_condition(
            || async {
                peer_mgr_client
                    .get_foreign_network_client()
                    .list_public_peers()
                    .await
                    .len()
                    == 1
            },
            Duration::from_secs(3),
        )
        .await;

        let peer_id = peer_mgr_client
            .foreign_network_client
            .list_public_peers()
            .await[0];
        let conns = peer_mgr_client
            .foreign_network_client
            .get_peer_map()
            .list_peer_conns(peer_id)
            .await;
        assert!(conns.is_some());
        let conn_info = conns.as_ref().unwrap().first().unwrap();
        peer_mgr_client
            .close_peer_conn(peer_id, &conn_info.conn_id.parse().unwrap())
            .await
            .unwrap();

        wait_for_condition(
            || async {
                peer_mgr_client
                    .get_foreign_network_client()
                    .list_public_peers()
                    .await
                    .is_empty()
            },
            Duration::from_secs(10),
        )
        .await;
    }

    #[tokio::test]
    async fn close_conn_in_foreign_network_manager() {
        let peer_mgr_server = create_mock_peer_manager_with_name("server".to_string()).await;
        let peer_mgr_client = create_mock_peer_manager_with_name("client".to_string()).await;
        connect_peer_manager(peer_mgr_client.clone(), peer_mgr_server.clone()).await;
        wait_for_condition(
            || async {
                peer_mgr_client
                    .get_foreign_network_client()
                    .list_public_peers()
                    .await
                    .len()
                    == 1
            },
            Duration::from_secs(3),
        )
        .await;

        let conns = peer_mgr_server
            .foreign_network_manager
            .list_foreign_networks()
            .await;
        let client_info = conns.foreign_networks["client"].peers[0].clone();
        let conn_info = client_info.conns[0].clone();
        peer_mgr_server
            .close_peer_conn(client_info.peer_id, &conn_info.conn_id.parse().unwrap())
            .await
            .unwrap();

        wait_for_condition(
            || async {
                peer_mgr_client
                    .get_foreign_network_client()
                    .list_public_peers()
                    .await
                    .is_empty()
            },
            Duration::from_secs(10),
        )
        .await;
    }

#[tokio::test]
async fn test_sec01_02_03_vsp_fail_closed_pre_decompress_and_relayed_rpc_encryption() {
    use crate::{peers::{peer_rpc::PeerRpcManagerTransport as _, recv_packet_from_chan}, proto::common::CompressionAlgoPb};

    // 1. SEC-02/03: Exhaustively verify `PeerManager::is_auth_vsp_frame` pre-decompress Fail-Closed bounds:
    let mut valid_payload = vec![0x42u8; 25];
    valid_payload[0..4].copy_from_slice(&[0x56, 0x53, 0x01, 1]);
    let mk_vsp = |payload: &[u8], pkt_type: PacketType, enc: bool, comp: bool, no_tun: bool, no_proxy: bool| {
        let mut p = ZCPacket::new_with_payload(payload);
        p.fill_peer_manager_hdr(10, 20, pkt_type as u8);
        let h = p.mut_peer_manager_header().unwrap();
        h.set_encrypted(enc);
        if comp {
            h.set_compressed(true);
        }
        h.set_not_send_to_tun(no_tun);
        h.set_no_proxy(no_proxy);
        p
    };

    assert!(PeerManager::is_auth_vsp_frame(&mk_vsp(
        &valid_payload,
        PacketType::Data,
        false,
        false,
        true,
        true
    )));
    // Compressed bomb -> MUST be rejected BEFORE compressor.decompress!
    assert!(!PeerManager::is_auth_vsp_frame(&mk_vsp(
        &valid_payload,
        PacketType::Data,
        false,
        true,
        true,
        true
    )));
    // Short (< 25B) payload -> rejected!
    assert!(!PeerManager::is_auth_vsp_frame(&mk_vsp(
        &valid_payload[..24],
        PacketType::Data,
        false,
        false,
        true,
        true
    )));
    // Invalid epochs 0 and 254 -> rejected!
    for bad_ep in [0u8, 254, 255] {
        let mut bad = valid_payload.clone();
        bad[3] = bad_ep;
        assert!(!PeerManager::is_auth_vsp_frame(&mk_vsp(
            &bad,
            PacketType::Data,
            false,
            false,
            true,
            true
        )));
    }
    // Legacy `b"VSP\x01"` magic -> rejected!
    let mut legacy = valid_payload.clone();
    legacy[0..4].copy_from_slice(b"VSP\x01");
    assert!(!PeerManager::is_auth_vsp_frame(&mk_vsp(
        &legacy,
        PacketType::Data,
        false,
        false,
        true,
        true
    )));
    // Missing `not_send_to_tun` or `no_proxy` or wrong PacketType -> rejected!
    assert!(!PeerManager::is_auth_vsp_frame(&mk_vsp(
        &valid_payload,
        PacketType::Data,
        false,
        false,
        false,
        true
    )));
    assert!(!PeerManager::is_auth_vsp_frame(&mk_vsp(
        &valid_payload,
        PacketType::Data,
        false,
        false,
        true,
        false
    )));
    assert!(!PeerManager::is_auth_vsp_frame(&mk_vsp(
        &valid_payload,
        PacketType::RpcReq,
        false,
        false,
        true,
        true
    )));

    // 2. SEC-01: Forged unencrypted `RpcReq` from a non-direct (relayed) peer NOT in `foreign_network_client`
    //    MUST be rejected by `is_foreign_bootstrap_rpc`!
    let (s, mut r) = create_packet_recv_chan();
    let ctx = get_mock_global_ctx();
    let mut flags = crate::common::config::gen_default_flags();
    flags.enable_encryption = true;
    flags.encryption_algorithm = "aes-256-gcm".to_string();
    flags.data_compress_algo = CompressionAlgoPb::None.into();
    ctx.set_flags(flags);
    let mgr = Arc::new(PeerManager::new(RouteAlgoType::Ospf, ctx, s));

    let mut forged_rpc = ZCPacket::new_with_payload(b"forged-plaintext-stun-rpc");
    forged_rpc.fill_peer_manager_hdr(999_888, mgr.my_peer_id(), PacketType::RpcReq as u8);
    assert!(
        !PeerManager::is_foreign_bootstrap_rpc(
            &forged_rpc,
            &mgr.get_peer_map(),
            &mgr.get_foreign_network_client(),
        ),
        "SEC-01: Relayed/unknown peer NOT in foreign_network_client MUST NOT bypass RPC encryption!"
    );

    // Outbound `RpcTransport::send` to relayed same-mesh peer (before OSPF route sync!) MUST encrypt!
    let mut out_rpc = ZCPacket::new_with_payload(b"same-mesh-stun-punch-req");
    out_rpc.fill_peer_manager_hdr(mgr.my_peer_id(), 999_888, PacketType::RpcReq as u8);
    let _ = mgr.peer_rpc_tspt.send(out_rpc, 999_888).await;
    // Note: `peers.send_msg_directly(msg, self.my_peer_id)` sends into `packet_recv` before `start_peer_recv` consumes it:
    let mut rx_guard = mgr.packet_recv.lock().await;
    let rx_chan = rx_guard.as_mut().unwrap();
    let captured = tokio::time::timeout(Duration::from_millis(100), recv_packet_from_chan(rx_chan))
        .await
        .unwrap()
        .unwrap();
    assert!(
        captured.peer_manager_header().unwrap().is_encrypted(),
        "SEC-01: Outbound RPC to non-direct same-mesh peer MUST be AES-GCM encrypted even before OSPF route sync!"
    );
    drop(rx_guard);
    drop(r.recv());
}
