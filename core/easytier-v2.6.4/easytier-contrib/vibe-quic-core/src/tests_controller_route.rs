use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};
use tokio::time::{sleep, timeout};

use crate::congestion::KeepAliveTier;
use crate::controller_route::ControllerRoute;
use crate::crypto_pair::VibeIdentity;
use crate::desktop_patch;
use crate::endpoint::{VibeQuicClient, VibeQuicServer};
use crate::media_caps::{CODEC_H264, MediaCapabilityCatalog};
use crate::protocol::{PERM_ALL_DEFAULT, StartSessionRequest, VIDEO_FLAG_KEYFRAME};
use crate::tests::build_test_bootstrap;
use crate::transport::VibeHybridUdpSocket;

// This fixture only talks to our in-process loopback host. The documentation
// address below exists solely inside the SOCKS envelope.
async fn local_association(listener: TcpListener, host: SocketAddr) {
    let (mut tcp, _) = listener.accept().await.unwrap();
    let mut hello = [0u8; 3];
    tcp.read_exact(&mut hello).await.unwrap();
    assert_eq!(hello, [5, 1, 0]);
    tcp.write_all(&[5, 0]).await.unwrap();
    let mut request = [0u8; 10];
    tcp.read_exact(&mut request).await.unwrap();
    assert_eq!(request, [5, 3, 0, 1, 0, 0, 0, 0, 0, 0]);
    let relay = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let port = relay.local_addr().unwrap().port().to_be_bytes();
    tcp.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, port[0], port[1]])
        .await
        .unwrap();
    let mut payload = [0u8; 2048];
    let mut mobile = None;
    let prefix = [0, 0, 0, 1, 192, 0, 2, 1, 0xbb, 0x7f]; // 47999
    loop {
        let (length, source) = relay.recv_from(&mut payload[10..]).await.unwrap();
        if source == host {
            payload[..10].copy_from_slice(&prefix);
            relay
                .send_to(&payload[..10 + length], mobile.unwrap())
                .await
                .unwrap();
        } else {
            assert!(source.ip().is_loopback());
            mobile = Some(source);
            assert_eq!(&payload[10..20], &prefix);
            relay
                .send_to(&payload[20..10 + length], host)
                .await
                .unwrap();
        }
    }
}

#[tokio::test]
async fn controller_route_socks5_quic_media_and_display_timeout() {
    let id = VibeIdentity::generate("host").unwrap();
    let device = VibeIdentity::generate("controller").unwrap();
    let server = VibeQuicServer::bind(
        "127.0.0.1:0".parse().unwrap(),
        id.clone(),
        build_test_bootstrap(),
    )
    .unwrap();
    server.authorize_ed25519_pubkey(device.ed25519_pubkey, PERM_ALL_DEFAULT);
    server.state.patch_enabled.store(true, Ordering::Release);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let route = ControllerRoute::Socks5 {
        server: listener.local_addr().unwrap(),
        bypass_private: true,
    };
    let proxy = tokio::spawn(local_association(listener, server.local_addr()));
    let base = VibeHybridUdpSocket::bind_hybrid("127.0.0.1:0".parse().unwrap(), 2).unwrap();
    let client = timeout(
        Duration::from_secs(3),
        VibeQuicClient::connect_routed(
            base,
            "192.0.2.1:47999".parse().unwrap(),
            &device,
            id.ed25519_pubkey,
            KeepAliveTier::ActiveStream,
            route,
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(client.via_socks5);
    let mut catalog = MediaCapabilityCatalog::default_desktop_host_catalog();
    catalog.video_profiles.retain(|p| p.codec == CODEC_H264);
    catalog.extensions.push(desktop_patch::capability());
    let launch = StartSessionRequest {
        app_id: 1,
        width: 1280,
        height: 720,
        fps_x100: 6000,
        codec: CODEC_H264,
        target_max_bitrate_kbps: 12000,
        request_virtual_display: true,
        client_media_catalog: Some(catalog),
        ..Default::default()
    };
    let response = timeout(Duration::from_secs(2), client.start_session(&launch))
        .await
        .unwrap()
        .unwrap();
    assert!(response.accepted && !response.desktop_patches);
    let idr = [
        0, 0, 0, 1, 0x67, 0x64, 0, 0x1f, 0, 0, 1, 0x68, 0x88, 0, 0, 1, 0x65, 0x88,
    ];
    server
        .send_video_frame_packetized(
            0,
            2,
            VIDEO_FLAG_KEYFRAME,
            false,
            None,
            0,
            None,
            &[],
            &[&idr],
        )
        .unwrap();
    let frame = timeout(Duration::from_secs(2), async {
        loop {
            if let Some(f) = client.pop_reassembled_video_frame() {
                break f;
            }
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(frame.payload.as_ref(), idr);
    client.set_host_privacy_curtain(true).await.unwrap();
    sleep(Duration::from_millis(5500)).await;
    assert_eq!(server.pop_privacy_curtain_event(), Some(1));
    assert!(
        server.state.streaming_client().is_some(),
        "a still screen must keep the session alive"
    );
    assert!(!proxy.is_finished());
    proxy.abort();
    timeout(Duration::from_secs(7), async {
        while server.state.streaming_client().is_some() {
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("a lost controller must release the display before the general idle timeout");
    assert_eq!(server.pop_privacy_curtain_event(), Some(0));
    assert!(
        !server
            .state
            .last_disconnect_was_graceful
            .load(Ordering::Acquire)
    );
}

#[tokio::test]
async fn controller_route_socks5_rejected_udp_does_not_fall_back() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let route = ControllerRoute::Socks5 {
        server: listener.local_addr().unwrap(),
        bypass_private: false,
    };
    let proxy = tokio::spawn(async move {
        let (mut tcp, _) = listener.accept().await.unwrap();
        tcp.read_exact(&mut [0u8; 3]).await.unwrap();
        tcp.write_all(&[5, 0]).await.unwrap();
        tcp.read_exact(&mut [0u8; 10]).await.unwrap();
        tcp.write_all(&[5, 7, 0, 1]).await.unwrap();
    });
    let base = VibeHybridUdpSocket::bind_hybrid("127.0.0.1:0".parse().unwrap(), 2).unwrap();
    let target = "192.168.0.1:47999".parse().unwrap();
    assert!(
        route
            .socket(base.clone(), target, true)
            .await
            .unwrap_err()
            .contains("短码")
    );
    assert!(
        route
            .socket(base, target, false)
            .await
            .unwrap_err()
            .contains("UDP ASSOCIATE")
    );
    proxy.await.unwrap();
}
