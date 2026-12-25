use super::*;
use crate::common::global_ctx::{TrustedKeyMetadata, TrustedKeySource, tests::get_mock_global_ctx};
use crate::tunnel::ring::create_ring_tunnel_pair;
use x25519_dalek::{PublicKey, StaticSecret};

const NETWORK: &str = "reconnect-test";
const CLIENT: PeerId = 11;
const HOST: PeerId = 22;

fn endpoint(seed: u8, credential: bool) -> ArcGlobalCtx {
    let ctx = get_mock_global_ctx();
    let key = StaticSecret::from([seed; 32]);
    let identity = if credential {
        NetworkIdentity::new_credential(NETWORK.into())
    } else {
        NetworkIdentity::new(NETWORK.into(), "test-network".into())
    };
    ctx.config.set_network_identity(identity);
    ctx.config.set_secure_mode(Some(SecureModeConfig {
        enabled: true,
        local_private_key: Some(BASE64_STANDARD.encode(key.as_bytes())),
        local_public_key: Some(BASE64_STANDARD.encode(PublicKey::from(&key).as_bytes())),
    }));
    ctx
}

fn trust(ctx: &ArcGlobalCtx, seed: u8, source: TrustedKeySource) {
    let key = PublicKey::from(&StaticSecret::from([seed; 32]));
    ctx.update_trusted_keys(
        [(
            key.as_bytes().to_vec(),
            TrustedKeyMetadata {
                source,
                expiry_unix: None,
            },
        )]
        .into(),
        NETWORK,
    );
}

async fn connect(
    client: &ArcGlobalCtx,
    host: &ArcGlobalCtx,
    local: &Arc<PeerSessionStore>,
    remote: &Arc<PeerSessionStore>,
    hint: Option<PeerId>,
) -> Result<PeerConn, Error> {
    let (a, b) = create_ring_tunnel_pair();
    let mut left = PeerConn::new_with_peer_id_hint(CLIENT, client.clone(), a, hint, local.clone());
    let mut right = PeerConn::new(HOST, host.clone(), b, remote.clone());
    let (sent, received) = tokio::join!(
        left.do_handshake_as_client(),
        right.do_handshake_as_server()
    );
    sent?;
    received?;
    Ok(left)
}

#[tokio::test]
async fn credential_reconnect_after_route_expiry_keeps_the_shared_session_only_for_the_same_key() {
    let client = endpoint(7, true);
    let host = endpoint(9, false);
    trust(&host, 7, TrustedKeySource::OspfCredential);
    trust(&client, 9, TrustedKeySource::OspfNode);
    let local = Arc::new(PeerSessionStore::new());
    let remote = Arc::new(PeerSessionStore::new());
    let id = SessionKey::new(NETWORK.into(), HOST);
    let initial = connect(&client, &host, &local, &remote, None)
        .await
        .unwrap();
    assert_eq!(initial.get_peer_identity_type(), PeerIdentityType::Admin);
    let shared = local.get(&id).unwrap();
    drop(initial);
    client.remove_trusted_keys(NETWORK);

    // SYNC without a hint, JOIN with one. Neither restores admin privileges.
    for hint in [None, Some(HOST)] {
        let conn = connect(&client, &host, &local, &remote, hint)
            .await
            .unwrap();
        assert_eq!(conn.get_peer_identity_type(), PeerIdentityType::SharedNode);
        assert!(Arc::ptr_eq(
            &conn.noise_handshake_result.as_ref().unwrap().session,
            &shared
        ));
        assert!(Arc::ptr_eq(&local.get(&id).unwrap(), &shared));
    }

    let other = endpoint(8, false);
    trust(&other, 7, TrustedKeySource::OspfCredential);
    let fresh = Arc::new(PeerSessionStore::new());
    assert!(
        connect(&client, &other, &local, &fresh, None)
            .await
            .is_err()
    );
    assert!(shared.is_valid());
    assert!(Arc::ptr_eq(&local.get(&id).unwrap(), &shared));

    // Same host after restart. Its replacement stays private until verified.
    let restarted = Arc::new(PeerSessionStore::new());
    let conn = connect(&client, &host, &local, &restarted, None)
        .await
        .unwrap();
    let private = &conn.noise_handshake_result.as_ref().unwrap().session;
    assert!(private.is_valid());
    assert!(!shared.is_valid());
    assert!(local.get(&id).is_none());
    let again = connect(&client, &host, &local, &restarted, None)
        .await
        .unwrap();
    assert!(Arc::ptr_eq(
        private,
        &again.noise_handshake_result.as_ref().unwrap().session
    ));
    trust(&client, 9, TrustedKeySource::OspfNode);
    let verified = connect(&client, &host, &local, &restarted, None)
        .await
        .unwrap();
    assert_eq!(verified.get_peer_identity_type(), PeerIdentityType::Admin);
    assert!(Arc::ptr_eq(private, &local.get(&id).unwrap()));
}

#[tokio::test]
async fn closing_plain_reader_interrupts_blocked_writer_without_dropping_peer() {
    let (a, b) = create_ring_tunnel_pair();
    let mut client = PeerConn::new(CLIENT, get_mock_global_ctx(), a, Arc::default());
    let mut host = PeerConn::new(HOST, get_mock_global_ctx(), b, Arc::default());
    let (sent, received) = tokio::join!(
        client.do_handshake_as_client(),
        host.do_handshake_as_server()
    );
    sent.unwrap();
    received.unwrap();
    let (tx, _rx) = crate::peers::create_packet_recv_chan();
    client.start_recv_loop(tx).await;

    // Leave the host unread and fill the ring beyond its flush capacity.
    for _ in 0..=crate::tunnel::ring::RING_TUNNEL_CAP {
        let mut packet = ZCPacket::new_with_payload(&[1]);
        packet.fill_peer_manager_hdr(CLIENT, HOST, PacketType::Data as u8);
        client.send_msg(packet).await.unwrap();
    }
    tokio::task::yield_now().await;
    client.tasks.abort_all();
    while client.tasks.join_next().await.is_some() {}
    timeout(Duration::from_secs(1), async {
        loop {
            if matches!(
                client.sink.try_send(ZCPacket::new_with_payload(&[2])),
                Err(TunnelError::Shutdown)
            ) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("writer stayed blocked after reader exit");
}

#[test]
fn stale_handshake_cannot_replace_a_new_session_or_resurrect_an_evicted_one() {
    let store = PeerSessionStore::new();
    let id = SessionKey::new(NETWORK.into(), HOST);
    let commit = |attempt, mode, root| {
        store.apply_initiator_action(
            attempt,
            mode,
            &id,
            PeerSessionAction::Create,
            1,
            Some([root; 32]),
            0,
            "aes-gcm".into(),
            "aes-gcm".into(),
            Some([7; 32]),
        )
    };
    let late = store.begin();
    let shared = commit(store.begin(), Admission::Verified, 1).unwrap();
    assert!(commit(late, Admission::ConnectionOnly, 2).is_err());
    assert!(shared.is_valid());
    let before_restart = store.begin();
    let private = commit(store.begin(), Admission::ConnectionOnly, 3).unwrap();
    assert!(!shared.is_valid());
    assert!(store.get(&id).is_none());
    assert!(commit(before_restart, Admission::Verified, 1).is_err());
    assert!(private.is_valid());

    let before_eviction = store.begin();
    drop(private);
    store.evict_unused_sessions();
    assert!(commit(before_eviction, Admission::Verified, 3).is_err());
    assert!(store.get(&id).is_none());
    assert!(commit(store.begin(), Admission::Verified, 4).is_ok());
}
