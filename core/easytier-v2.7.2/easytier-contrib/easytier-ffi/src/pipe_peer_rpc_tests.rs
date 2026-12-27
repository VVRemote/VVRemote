//! Real peers in separate EasyTier networks. Each test starts with two in-memory
//! ring links to a shared node. Only the race test adds a loopback UDP tunnel.
//! The fixture disables external STUN, UPnP and automatic direct connections.
use std::sync::{Arc, MutexGuard};
use std::time::Duration;

use easytier::common::config::ConfigLoader;
use easytier_core::tunnel::ring::create_ring_tunnel_pair;
use tokio::time::{sleep, timeout};
use vibe_quic_core::{
    congestion::KeepAliveTier,
    crypto_pair::VibeIdentity,
    endpoint::{HostBootstrapSnapshot, VibeQuicClient, VibeQuicServer},
    peer_rendezvous::{PeerRendezvousHandler, RpcFuture},
    protocol::PERM_ALL_DEFAULT,
    transport::InProcessTunnelEndpoint,
};

use crate::{
    EasyTierRawPipe, EasyTierRawPipeBridge, PeerPipeConfig, RawPeerLinkKind,
    pipe_endpoint::start_raw_pipe_with, pipe_scheduler::build_vsp_zc_packet, stop_raw_pipe,
    tests::FFI_TEST_LOCK,
};

mod deployed;
mod policy;

const ROOM: &str = "rpc-test-room";
const DATA: &[u8] = b"VVRemote raw data control packet";

pub(crate) struct RpcFixture {
    handles: Vec<u64>,
    _lock: MutexGuard<'static, ()>,
}

impl Drop for RpcFixture {
    fn drop(&mut self) {
        for handle in self.handles.drain(..).rev() {
            stop_raw_pipe(handle);
        }
    }
}

impl RpcFixture {
    fn node(
        &mut self,
        name: &str,
        shared: bool,
        allow_data: bool,
        strict: bool,
        secret: &str,
    ) -> Arc<EasyTierRawPipe> {
        let cfg = PeerPipeConfig {
            instance_name: name.into(),
            network_name: if shared { "shared-network" } else { ROOM }.into(),
            network_secret: secret.into(),
            enable_upnp: false,
            enable_ipv6: false,
            strict_p2p_only: strict,
            ..Default::default()
        };
        let (handle, pipe) = start_raw_pipe_with(cfg, |config| {
            config.set_stun_servers(Some(vec![]));
            config.set_stun_servers_v6(Some(vec![]));
            config.set_tcp_stun_servers(Some(vec![]));
            config.set_listeners(vec![]);
            let mut flags = config.get_flags();
            // Disable EasyTier's own connector, leaving VV's native path eligible.
            flags.need_p2p = false;
            flags.disable_p2p = true;
            flags.disable_udp_hole_punching = true;
            flags.disable_tcp_hole_punching = true;
            if shared {
                flags.relay_all_peer_rpc = true;
                flags.relay_network_whitelist = if allow_data {
                    ROOM.into()
                } else {
                    String::new()
                };
                flags.disable_relay_data = !allow_data;
            }
            config.set_flags(flags);
        })
        .unwrap();
        self.handles.push(handle);
        pipe
    }

    async fn start(
        allow_data: bool,
        strict: bool,
    ) -> (Arc<EasyTierRawPipe>, Arc<EasyTierRawPipe>, Self) {
        let mut guard = Self {
            handles: Vec::new(),
            _lock: FFI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner()),
        };
        let secret = uuid::Uuid::new_v4().to_string();
        let shared = guard.node("rpc-shared", true, allow_data, false, "");
        let client = guard.node("rpc-client", false, false, strict, &secret);
        let host = guard.node("rpc-host", false, false, strict, &secret);
        for end in [&client, &host] {
            let (left, right) = create_ring_tunnel_pair();
            let (joined, admitted) = tokio::join!(
                end.peer_manager().add_client_tunnel(left),
                shared.peer_manager().add_tunnel_as_server(right),
            );
            admitted.expect("shared node admission");
            joined.expect("join shared node");
        }
        timeout(Duration::from_secs(12), async {
            while client.classify_peer_path(host.my_peer_id()).is_none()
                || host.classify_peer_path(client.my_peer_id()).is_none()
            {
                client.refresh_topology();
                host.refresh_topology();
                sleep(Duration::from_millis(40)).await;
            }
        })
        .await
        .expect("foreign network route not advertised");
        assert_indirect(&client, &host);
        (client, host, guard)
    }
}

fn assert_indirect(client: &EasyTierRawPipe, host: &EasyTierRawPipe) {
    for (a, b) in [(client, host), (host, client)] {
        assert!(!a.peer_manager().get_peer_map().has_peer(b.my_peer_id()));
        assert_eq!(
            a.classify_peer_path(b.my_peer_id()),
            Some(RawPeerLinkKind::MeteredRelay)
        );
    }
}

pub(crate) async fn rpc_only_pair() -> (
    Arc<EasyTierRawPipeBridge>,
    Arc<EasyTierRawPipeBridge>,
    RpcFixture,
) {
    let (client, host, guard) = RpcFixture::start(false, true).await;
    (
        EasyTierRawPipeBridge::new(client),
        EasyTierRawPipeBridge::new(host),
        guard,
    )
}

struct Sentinel(u32);

impl PeerRendezvousHandler for Sentinel {
    fn handle(&self, peer: u32, request: Vec<u8>) -> RpcFuture {
        let valid = peer == self.0 && request == b"prepare";
        Box::pin(async move {
            if valid {
                Ok(b"ready".to_vec())
            } else {
                Err("wrong peer or request".into())
            }
        })
    }
}

async fn verify_rpc(client: &EasyTierRawPipeBridge, host: &EasyTierRawPipeBridge) {
    assert!(host.install_peer_rendezvous(Arc::new(Sentinel(client.local_peer_id()))));
    let peer = host.local_peer_id();
    let reply = client
        .peer_rendezvous(peer, b"prepare".to_vec())
        .await
        .unwrap();
    assert_eq!(reply, b"ready");
    assert!(client.peer_rendezvous(peer, vec![1; 1201]).await.is_err());
    assert!(
        client
            .peer_rendezvous(client.local_peer_id(), vec![1])
            .await
            .is_err()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rpc_over_shared_node_works_with_strict_clients_and_no_data_relay() {
    let (client, host, _guard) = rpc_only_pair().await;
    verify_rpc(&client, &host).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rpc_only_server_blocks_vsp_data_even_for_permissive_clients() {
    // Keep both clients permissive: only the shared node can block the data.
    for allow_data in [true, false] {
        let (client, host, _guard) = RpcFixture::start(allow_data, false).await;
        let a = EasyTierRawPipeBridge::new(client.clone());
        let b = EasyTierRawPipeBridge::new(host.clone());
        verify_rpc(&a, &b).await;
        tokio::join!(
            verify_data(&client, &host, allow_data),
            verify_data(&host, &client, allow_data),
        );
        // No negative result counts if the route went down in the meantime.
        verify_rpc(&b, &a).await;
        assert_indirect(&client, &host);
    }
}

async fn verify_data(sender: &EasyTierRawPipe, receiver: &EasyTierRawPipe, allow_data: bool) {
    let data = build_vsp_zc_packet(sender.my_peer_id(), receiver.my_peer_id(), 1, DATA);
    sender
        .peer_manager()
        .send_msg_vsp_raw_bypass(data, receiver.my_peer_id())
        .await
        .expect("sender must submit the frame to the shared route");
    let received = timeout(Duration::from_millis(800), receiver.recv_vsp_frame()).await;
    if allow_data {
        let (from, payload) = received.expect("positive control lost").unwrap();
        assert_eq!(from, sender.my_peer_id());
        assert_eq!(payload.as_ref(), DATA);
    } else {
        assert!(received.is_err(), "the RPC-only relay forwarded VSP data");
    }
}

fn bootstrap(uuid: &str) -> HostBootstrapSnapshot {
    HostBootstrapSnapshot {
        server_uuid: uuid.into(),
        host_name: "rpc-desktop".into(),
        running_app_id: 0,
        running_app_title: String::new(),
        active_width: 1920,
        active_height: 1080,
        active_fps_x100: 6000,
        applist_etag: "rpc-etag".into(),
        capabilities: Default::default(),
        apps: vec![],
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paired_vsp_bootstraps_over_physical_udp_without_overlay_data_or_direct_tunnel() {
    let (client, host, guard) = rpc_only_pair().await;
    let host_peer = host.local_peer_id();
    let client_id = VibeIdentity::generate("rpc-viewer").unwrap();
    let host_id = VibeIdentity::generate("rpc-desktop").unwrap();
    let pin = host_id.ed25519_pubkey;
    let uuid = uuid::Uuid::new_v4().to_string();
    let server = VibeQuicServer::bind_with_tunnel(
        "127.0.0.1:0".parse().unwrap(),
        host_id,
        bootstrap(&uuid),
        Some(host),
    )
    .unwrap();
    verify_peer_identity(client.clone(), host_peer, pin);
    assert_eq!(server.authorized_ed25519_count(), 0);
    // The client knows only the EasyTier peer ID and pinned identity. It must
    // learn the OS-selected host port through Peer RPC before opening QUIC.
    let connect = || {
        VibeQuicClient::connect_pinned_over_tunnel(
            client.clone(),
            host_peer,
            &client_id,
            pin,
            KeepAliveTier::ActiveStream,
        )
    };
    let unpaired = timeout(Duration::from_secs(2), connect())
        .await
        .expect("an unpaired caller must fail promptly");
    assert!(unpaired.is_err(), "room membership must not authorize VSP");

    server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);
    // Use the same stable virtual IPv4 + port as controller UI launches.
    let a = crate::get_raw_pipe(guard.handles[1]).unwrap();
    let b = crate::get_raw_pipe(guard.handles[2]).unwrap();
    let target = a
        .status_report()
        .reachable_peers
        .into_iter()
        .find(|p| p.peer_id == host_peer)
        .unwrap()
        .virtual_ipv4;
    let vip = format!("{target}:47999").parse().unwrap();
    let previous = vibe_quic_core::transport_ula::default_client_tunnel();
    vibe_quic_core::transport_ula::register_default_client_tunnel(Some(client.clone()));
    let result = timeout(
        Duration::from_secs(4),
        VibeQuicClient::connect_pinned(vip, &client_id, pin),
    )
    .await;
    vibe_quic_core::transport_ula::register_default_client_tunnel(previous);
    let connection = result
        .expect("direct path deadline")
        .expect("signed rendezvous and VSP handshake");
    let received = timeout(Duration::from_secs(2), connection.fetch_bootstrap(""))
        .await
        .expect("bootstrap deadline")
        .unwrap();
    assert_eq!(received.server_uuid, uuid);
    let report = connection
        .hybrid_socket()
        .startup_report()
        .expect("per-link timing");
    assert_eq!(report.outcome, 1);
    assert!(report.handshake_us.is_some() && report.prepare_us.is_some());
    assert_eq!(connection.effective_server_addr(), server.local_addr());
    verify_video_session(&server, &connection).await;
    assert_eq!(connection.effective_server_addr(), server.local_addr());
    // Model a client that lost its local mesh policy after punching through.
    // The host must still enforce its own restriction across the live socket.
    connection.hybrid_socket().attach_tunnel(None);
    let reply = connection.set_relay_policy(true, 12_000).await.unwrap();
    assert!(!reply.relay_allowed);
    assert!(!server.state.relay_breaker.is_single_session_relay_allowed());
    connection.close();
    drop(connection);
    server.revoke_ed25519_pubkey(&client_id.ed25519_pubkey);
    let revoked = timeout(Duration::from_secs(2), connect())
        .await
        .expect("a revoked caller must fail promptly");
    assert!(
        revoked.is_err(),
        "a previously valid route must not grant access"
    );

    assert_indirect(&a, &b);
    assert_eq!(a.status_report().rx_frames, 0);
    assert_eq!(b.status_report().rx_frames, 0);
    server.shutdown();
}

fn verify_peer_identity(client: Arc<EasyTierRawPipeBridge>, host_peer: u32, pin: [u8; 32]) {
    use vibe_quic_core::{
        crypto_pair::hex_encode,
        ffi::vibe_probe_stun_endpoint_identity,
        transport_ula::{
            default_client_tunnel, encode_stateless_tunnel_ula, register_default_client_tunnel,
        },
    };
    let endpoint =
        std::ffi::CString::new(encode_stateless_tunnel_ula(host_peer, 1).to_string()).unwrap();
    let mut key = [0xff_u8; 65];
    // The fixture holds FFI_TEST_LOCK around the global pipe registry.
    let previous = default_client_tunnel();
    register_default_client_tunnel(Some(client));
    // SAFETY: A NUL-terminated endpoint and the full 65-byte output are live for this call.
    let elapsed = unsafe {
        vibe_probe_stun_endpoint_identity(endpoint.as_ptr(), 0, 850, key.as_mut_ptr().cast())
    };
    register_default_client_tunnel(previous);
    assert!(elapsed > 0, "no signed identity reply on control-only path");
    assert_eq!(&key[..64], hex_encode(&pin).as_bytes());
    assert_eq!(key[64], 0);
}

async fn verify_video_session(server: &VibeQuicServer, client: &VibeQuicClient) {
    use vibe_quic_core::{
        media_caps::CODEC_H264,
        protocol::{StartSessionRequest, VIDEO_FLAG_KEYFRAME},
    };
    let request = StartSessionRequest {
        app_id: 1,
        width: 1280,
        height: 720,
        fps_x100: 6000,
        codec: CODEC_H264,
        target_max_bitrate_kbps: 12_000,
        // A stale consent restored by a controller must not override this mesh.
        allow_single_session_relay: true,
        ..Default::default()
    };
    let session = timeout(Duration::from_secs(2), client.start_session(&request))
        .await
        .expect("StartSession deadline")
        .unwrap();
    assert!(session.accepted, "{}", session.error_message);
    assert!(server.active_client_ed25519_status().0);
    assert!(!server.state.relay_breaker.is_single_session_relay_allowed());
    let regrant = client.set_relay_policy(true, 12_000).await;
    assert!(!regrant.is_ok_and(|v| v.relay_allowed));
    assert!(!server.state.relay_breaker.is_single_session_relay_allowed());
    // Exercise both reliable keyframes and fragmented datagram deltas.
    // Synthetic payloads verify byte-for-byte transport, not codec output.
    for (id, size) in [(1, 48 * 1024), (2, 2048), (3, 4096)] {
        let mut frame = vec![0x88; size];
        frame[..5].copy_from_slice(&[0, 0, 0, 1, if id == 1 { 0x65 } else { 0x41 }]);
        let flags = if id == 1 { VIDEO_FLAG_KEYFRAME } else { 0 };
        let (_, sent) = server
            .send_video_frame_packetized(0, id, flags, false, None, 0, None, &[], &[&frame])
            .unwrap();
        assert_eq!(sent.used_uni_stream, id == 1);
        let video = timeout(Duration::from_secs(2), async {
            loop {
                if let Some(video) = client.pop_reassembled_video_frame() {
                    break video;
                }
                sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .expect("video reassembly deadline");
        assert_eq!(video.frame_id, id);
        assert_eq!(video.payload.as_ref(), frame.as_slice());
    }
}

// Hold the candidate exchange open. The client must notice the new EasyTier
// path without waiting for a native candidate or launching another session.
struct PendingOffer(tokio::sync::mpsc::UnboundedSender<(u32, tokio::time::Instant)>);

impl PeerRendezvousHandler for PendingOffer {
    fn handle(&self, peer: u32, _request: Vec<u8>) -> RpcFuture {
        let _ = self.0.send((peer, tokio::time::Instant::now()));
        Box::pin(std::future::pending())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn easytier_udp_wins_while_native_candidate_rpc_is_pending() {
    use easytier::proto::rpc::standalone::{
        runtime_udp_tunnel_dialer, runtime_udp_tunnel_listener,
    };
    use easytier_core::{connectivity::protocol::raw::TunnelDialer, socket::SocketListener};
    use vibe_quic_core::transport_ula::decode_stateless_tunnel_ula;

    let (a, b, _guard) = RpcFixture::start(false, true).await;
    let client = EasyTierRawPipeBridge::new(a.clone());
    let host = EasyTierRawPipeBridge::new(b.clone());
    let device = VibeIdentity::generate("udp-client").unwrap();
    let identity = VibeIdentity::generate("udp-host").unwrap();
    let pin = identity.ed25519_pubkey;
    let uuid = uuid::Uuid::new_v4().to_string();
    let server = VibeQuicServer::bind_with_tunnel(
        "127.0.0.1:0".parse().unwrap(),
        identity,
        bootstrap(&uuid),
        Some(host.clone()),
    )
    .unwrap();
    server.authorize_ed25519_pubkey(device.ed25519_pubkey, PERM_ALL_DEFAULT);
    let (tx, mut offers) = tokio::sync::mpsc::unbounded_channel();
    assert!(host.install_peer_rendezvous(Arc::new(PendingOffer(tx))));

    let mut listener = runtime_udp_tunnel_listener(
        "udp://127.0.0.1:0".parse().unwrap(),
        "127.0.0.1:0".parse().unwrap(),
    );
    listener.listen().await.unwrap();
    let dialer = runtime_udp_tunnel_dialer(listener.local_url());
    let promote = async {
        let (peer, started) = offers.recv().await.unwrap();
        assert_eq!(peer, a.my_peer_id());
        // Interrupt the pending offer with a real route generation change.
        // The retried RPC must use the same peer and cannot create a second session.
        a.updates.network_changed();
        let (retry, _) = timeout(Duration::from_millis(550), offers.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(retry, peer);
        assert_indirect(&a, &b);
        let (incoming, outgoing) = tokio::try_join!(listener.accept(), dialer.connect()).unwrap();
        let (joined, admitted) = tokio::join!(
            a.peer_manager().add_client_tunnel(outgoing),
            b.peer_manager().add_tunnel_as_server(incoming)
        );
        assert_eq!(joined.unwrap().0, b.my_peer_id());
        admitted.unwrap();
        while a.classify_peer_path(b.my_peer_id()) != Some(RawPeerLinkKind::PunchedP2p)
            || b.classify_peer_path(a.my_peer_id()) != Some(RawPeerLinkKind::PunchedP2p)
        {
            a.refresh_topology();
            b.refresh_topology();
            sleep(Duration::from_millis(10)).await;
        }
        started
    };
    let connect = VibeQuicClient::connect_pinned_over_tunnel(
        client,
        b.my_peer_id(),
        &device,
        pin,
        KeepAliveTier::ActiveStream,
    );
    let (started, connection) = timeout(Duration::from_secs(4), async {
        tokio::join!(promote, connect)
    })
    .await
    .expect("pending RPC or direct link did not progress");
    let connection = connection.expect("VSP must use the completed EasyTier UDP path");
    let trace = connection.hybrid_socket().startup_report().unwrap();
    assert!(trace.network_retry);
    assert_eq!(trace.outcome, 2);
    let logical = connection.effective_server_addr();
    assert_eq!(
        decode_stateless_tunnel_ula(logical).unwrap().0,
        b.my_peer_id()
    );
    assert!(a.peer_manager().get_peer_map().has_peer(b.my_peer_id()));
    assert!(b.peer_manager().get_peer_map().has_peer(a.my_peer_id()));
    let received = timeout(Duration::from_secs(2), connection.fetch_bootstrap(""))
        .await
        .expect("bootstrap deadline")
        .unwrap();
    assert_eq!(received.server_uuid, uuid);
    assert!(
        started.elapsed() < Duration::from_millis(800),
        "waited for the stalled RPC"
    );
    verify_video_session(&server, &connection).await;
    let epoch = server.current_media_epoch();
    // After the losing RPC has timed out there must still be just one live
    // session, reaching the same host over the original direct UDP tunnel.
    tokio::time::sleep_until(started + Duration::from_millis(950)).await;
    let again = timeout(Duration::from_secs(2), connection.fetch_bootstrap(""))
        .await
        .expect("original connection was preempted")
        .unwrap();
    assert_eq!(again.server_uuid, uuid);
    assert_eq!(connection.effective_server_addr(), logical);
    assert_eq!(connection.dual_race_cutovers(), 0);
    assert_eq!(server.current_media_epoch(), epoch);
    assert!(server.active_client_ed25519_status().0);
    assert!(offers.try_recv().is_err());
    assert!(a.status_report().rx_frames > 0);
    assert!(b.status_report().rx_frames > 0);
    connection.close();
    server.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn neither_path_is_available_strict_clients_never_start_a_relay_session() {
    let (client, host, guard) = rpc_only_pair().await;
    let device = VibeIdentity::generate("no-path-client").unwrap();
    let identity = VibeIdentity::generate("no-path-host").unwrap();
    let pin = identity.ed25519_pubkey;
    let server = VibeQuicServer::bind_with_tunnel(
        "127.0.0.1:0".parse().unwrap(),
        identity,
        bootstrap("no-path"),
        Some(host.clone()),
    )
    .unwrap();
    server.authorize_ed25519_pubkey(device.ed25519_pubkey, PERM_ALL_DEFAULT);
    let (tx, mut offers) = tokio::sync::mpsc::unbounded_channel();
    assert!(host.install_peer_rendezvous(Arc::new(PendingOffer(tx))));
    let link = || {
        VibeQuicClient::connect_pinned_over_tunnel(
            client.clone(),
            host.local_peer_id(),
            &device,
            pin,
            KeepAliveTier::ActiveStream,
        )
    };
    let result = timeout(Duration::from_secs(2), link())
        .await
        .expect("bounded connection attempt");
    assert!(matches!(result, Err(msg) if msg.contains("P2P direct connection unavailable")));
    assert_eq!(offers.try_recv().unwrap().0, client.local_peer_id());
    assert!(!server.active_client_ed25519_status().0);
    let a = crate::get_raw_pipe(guard.handles[1]).unwrap();
    let b = crate::get_raw_pipe(guard.handles[2]).unwrap();
    assert_indirect(&a, &b);
    assert_eq!(a.status_report().rx_frames, 0);
    assert_eq!(b.status_report().rx_frames, 0);
    server.shutdown();
}
