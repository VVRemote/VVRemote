use std::sync::Arc;

use crate::{
    common::{
        global_ctx::{NetworkIdentity, tests::get_mock_global_ctx},
        new_peer_id,
    },
    peers::{
        create_packet_recv_chan, peer::Peer, peer_conn::PeerConn, peer_session::PeerSessionStore,
        tests::connect_peer_manager,
    },
    rpc_service::InstanceRpcService,
    tunnel::{common::tests::wait_for_condition, ring::create_ring_tunnel_pair},
};

#[tokio::test]
async fn peer_drop_close() {
    let (p1, p2) = connect_peer_manager().await;
    assert_eq!(p1.get_peer_map().list_peers().len(), 1);
    assert_eq!(p1.my_peer_id(), p2.get_peer_map().list_peers()[0]);
    assert_eq!(p2.my_peer_id(), p1.get_peer_map().list_peers()[0]);

    let conns1 = p1
        .get_peer_map()
        .list_peer_conns(p2.my_peer_id())
        .await
        .unwrap();
    let conns2 = p2
        .get_peer_map()
        .list_peer_conns(p1.my_peer_id())
        .await
        .unwrap();
    assert_eq!(conns1.len(), 1);
    assert_eq!(conns2.len(), 1);

    let close_p1_service = InstanceRpcService::new(p1.clone());
    p1.get_peer_map()
        .close_peer_conn(p2.my_peer_id(), &conns1[0].conn_id.parse().unwrap())
        .await
        .unwrap();

    wait_for_condition(
        || async {
            let peers = close_p1_service.list_peers().await;
            let peer_conns2 = p2.get_peer_map().list_peer_conns(p1.my_peer_id()).await;
            let peer_conns1 = p1.get_peer_map().list_peer_conns(p2.my_peer_id()).await;
            peers.is_empty()
                && peer_conns1.as_ref().unwrap().is_empty()
                && peer_conns2.as_ref().unwrap().is_empty()
        },
        std::time::Duration::from_secs(5),
    )
    .await;
}

fn set_secure_mode_cfg(
    ctx: &Arc<crate::common::global_ctx::GlobalCtx>,
    accept_unauthenticated: bool,
) {
    let mut flags = ctx.get_flags();
    flags.enable_encryption = true;
    flags.accept_unauthenticated = accept_unauthenticated;
    ctx.set_flags(flags);
}

#[tokio::test]
async fn reject_mixed_peer_identity_types_on_same_peer() {
    let (packet_send, _packet_recv) = create_packet_recv_chan();
    let local_peer_id = new_peer_id();
    let remote_peer_id = new_peer_id();
    let peer = Peer::new(remote_peer_id, packet_send, get_mock_global_ctx());

    let (shared_client_tunnel, shared_server_tunnel) = create_ring_tunnel_pair();
    let shared_client_ctx = get_mock_global_ctx();
    let shared_server_ctx = get_mock_global_ctx();
    shared_client_ctx
        .config
        .set_network_identity(NetworkIdentity::new("net1".to_string(), "sec1".to_string()));
    shared_server_ctx
        .config
        .set_network_identity(NetworkIdentity::new("net2".to_string(), "sec2".to_string()));
    set_secure_mode_cfg(&shared_client_ctx, true);
    set_secure_mode_cfg(&shared_server_ctx, true);
    let mut shared_client_conn = PeerConn::new(
        local_peer_id,
        shared_client_ctx,
        Box::new(shared_client_tunnel),
        Arc::new(PeerSessionStore::new()),
    );
    let mut shared_server_conn = PeerConn::new(
        remote_peer_id,
        shared_server_ctx,
        Box::new(shared_server_tunnel),
        Arc::new(PeerSessionStore::new()),
    );
    let (c1, s1) = tokio::join!(
        shared_client_conn.do_handshake_as_client(),
        shared_server_conn.do_handshake_as_server()
    );
    c1.unwrap();
    s1.unwrap();

    let (admin_client_tunnel, admin_server_tunnel) = create_ring_tunnel_pair();
    let admin_client_ctx = get_mock_global_ctx();
    let admin_server_ctx = get_mock_global_ctx();
    admin_client_ctx
        .config
        .set_network_identity(NetworkIdentity::new("net1".to_string(), "sec2".to_string()));
    admin_server_ctx
        .config
        .set_network_identity(NetworkIdentity::new("net1".to_string(), "sec2".to_string()));
    set_secure_mode_cfg(&admin_client_ctx, true);
    set_secure_mode_cfg(&admin_server_ctx, true);
    let mut admin_client_conn = PeerConn::new(
        local_peer_id,
        admin_client_ctx,
        Box::new(admin_client_tunnel),
        Arc::new(PeerSessionStore::new()),
    );
    let mut admin_server_conn = PeerConn::new(
        remote_peer_id,
        admin_server_ctx,
        Box::new(admin_server_tunnel),
        Arc::new(PeerSessionStore::new()),
    );
    let (c2, s2) = tokio::join!(
        admin_client_conn.do_handshake_as_client(),
        admin_server_conn.do_handshake_as_server()
    );
    c2.unwrap();
    s2.unwrap();

    peer.add_peer_conn(shared_client_conn).await.unwrap();
    let ret = peer.add_peer_conn(admin_client_conn).await;
    assert!(ret.is_err());
}

#[tokio::test]
async fn reject_peer_conn_with_mismatched_public_key() {
    let (packet_send, _packet_recv) = create_packet_recv_chan();
    let local_peer_id = new_peer_id();
    let remote_peer_id = new_peer_id();
    let peer = Peer::new(remote_peer_id, packet_send, get_mock_global_ctx());
    let ps = Arc::new(PeerSessionStore::new());

    let (client_tunnel_1, server_tunnel_1) = create_ring_tunnel_pair();
    let client_ctx_1 = get_mock_global_ctx();
    let server_ctx_1 = get_mock_global_ctx();
    client_ctx_1
        .config
        .set_network_identity(NetworkIdentity::new("net1".to_string(), "sec1".to_string()));
    server_ctx_1
        .config
        .set_network_identity(NetworkIdentity::new("net1".to_string(), "sec1".to_string()));
    set_secure_mode_cfg(&client_ctx_1, true);
    set_secure_mode_cfg(&server_ctx_1, true);
    let mut client_conn_1 = PeerConn::new(
        local_peer_id,
        client_ctx_1,
        Box::new(client_tunnel_1),
        ps.clone(),
    );
    let mut server_conn_1 = PeerConn::new(
        remote_peer_id,
        server_ctx_1,
        Box::new(server_tunnel_1),
        ps.clone(),
    );
    let (c1, s1) = tokio::join!(
        client_conn_1.do_handshake_as_client(),
        server_conn_1.do_handshake_as_server()
    );
    c1.unwrap();
    s1.unwrap();

    let (client_tunnel_2, server_tunnel_2) = create_ring_tunnel_pair();
    let client_ctx_2 = get_mock_global_ctx();
    let server_ctx_2 = get_mock_global_ctx();
    client_ctx_2
        .config
        .set_network_identity(NetworkIdentity::new("net1".to_string(), "sec1".to_string()));
    server_ctx_2
        .config
        .set_network_identity(NetworkIdentity::new("net1".to_string(), "sec1".to_string()));
    set_secure_mode_cfg(&client_ctx_2, true);
    set_secure_mode_cfg(&server_ctx_2, true);
    let mut client_conn_2 = PeerConn::new(
        local_peer_id,
        client_ctx_2,
        Box::new(client_tunnel_2),
        Arc::new(PeerSessionStore::new()),
    );
    let mut server_conn_2 = PeerConn::new(
        remote_peer_id,
        server_ctx_2,
        Box::new(server_tunnel_2),
        Arc::new(PeerSessionStore::new()),
    );
    let (c2, s2) = tokio::join!(
        client_conn_2.do_handshake_as_client(),
        server_conn_2.do_handshake_as_server()
    );
    c2.unwrap();
    s2.unwrap();

    let pubkey_1 = client_conn_1.get_conn_info().noise_remote_static_pubkey;
    let pubkey_2 = client_conn_2.get_conn_info().noise_remote_static_pubkey;
    assert_ne!(pubkey_1, pubkey_2);

    peer.add_peer_conn(client_conn_1).await.unwrap();
    assert_eq!(peer.get_peer_public_key(), Some(pubkey_1));
    let ret = peer.add_peer_conn(client_conn_2).await;
    assert!(ret.is_err());
}
