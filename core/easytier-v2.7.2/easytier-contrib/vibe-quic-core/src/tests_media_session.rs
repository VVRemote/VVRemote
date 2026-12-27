use std::time::Duration;

use crate::crypto_pair::VibeIdentity;
use crate::endpoint::{VibeQuicClient, VibeQuicServer};
use crate::media_caps::{AUX_KIND_MV_8X8_DELTA, CODEC_H264};
use crate::protocol::{PERM_ALL_DEFAULT, PERM_PRESENCE, StartSessionRequest, VIDEO_FLAG_KEYFRAME};
use crate::tests::build_test_bootstrap;

fn assert_media_blocked(server: &VibeQuicServer) {
    assert!(!server.active_client_ed25519_status().0);
    assert_eq!(server.active_client_permissions(), None);
    for flags in [VIDEO_FLAG_KEYFRAME, 0] {
        assert!(
            server
                .send_video_frame_packetized(0, 1, flags, false, None, 0, None, &[], &[&[0x65]])
                .is_err()
        );
    }
    assert!(server.send_audio_frame(3, &[1]).is_err());
    assert!(
        server
            .send_video_aux_shard(AUX_KIND_MV_8X8_DELTA, 1, 0, 1, 1, &[1])
            .is_err()
    );
}

#[tokio::test]
async fn only_the_current_authorized_launch_can_receive_desktop_frames() {
    let host = VibeIdentity::generate("host").unwrap();
    let device = VibeIdentity::generate("android").unwrap();
    let server = VibeQuicServer::bind(
        "127.0.0.1:0".parse().unwrap(),
        host.clone(),
        build_test_bootstrap(),
    )
    .unwrap();
    let addr = server.local_addr();
    let connect = || VibeQuicClient::connect_pinned(addr, &device, host.ed25519_pubkey);
    let mut request = StartSessionRequest {
        app_id: 1,
        width: 1280,
        height: 720,
        fps_x100: 6000,
        codec: CODEC_H264,
        target_max_bitrate_kbps: 12_000,
        ..Default::default()
    };

    server.set_pairing_pin(Some("123456".into()));
    assert!(
        VibeQuicClient::pair_with_server(addr, &device, "device", "phone", "012345")
            .await
            .is_err()
    );
    assert_eq!(server.authorized_ed25519_count(), 0);
    assert_media_blocked(&server);

    server.authorize_ed25519_pubkey(device.ed25519_pubkey, PERM_PRESENCE);
    let observer = connect().await.unwrap();
    observer.fetch_bootstrap("").await.unwrap();
    assert!(!observer.start_session(&request).await.unwrap().accepted);
    assert_media_blocked(&server);
    assert!(server.push_clipboard_utf8("private").await.is_err());

    server.authorize_ed25519_pubkey(device.ed25519_pubkey, PERM_ALL_DEFAULT);
    let android = connect().await.unwrap();
    android.fetch_bootstrap("").await.unwrap();
    assert!(
        !android
            .reconfigure_session(&Default::default())
            .await
            .unwrap()
            .applied
    );
    assert_media_blocked(&server);
    request.app_id = 0;
    assert!(android.start_session(&request).await.unwrap().accepted);
    assert_media_blocked(&server);
    assert!(android.pop_reassembled_video_frame().is_none());
    // Neither pairing, presence, a denied launch, nor a non-video launch
    // should signal the synchronous desktop worker.
    assert!(!server.state.host_pump.wait(Duration::ZERO));

    request.app_id = 1;
    assert!(android.start_session(&request).await.unwrap().accepted);
    assert!(server.state.host_pump.wait(Duration::ZERO));
    assert!(!server.state.host_pump.wait(Duration::ZERO));
    assert!(server.active_client_ed25519_status().0);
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
    let first = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Some(frame) = android.pop_reassembled_video_frame() {
                break frame;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(first.frame_id, 2);
    assert_eq!(first.payload.as_ref(), idr);

    // Even the same device must launch again. In particular the old VVF1
    // dispatcher's QUIC connection must never be used by the new session.
    let replacement = connect().await.unwrap();
    replacement.fetch_bootstrap("").await.unwrap();
    assert_media_blocked(&server);
    assert!(!server.state.host_pump.wait(Duration::ZERO));
    assert!(replacement.start_session(&request).await.unwrap().accepted);
    assert!(server.state.host_pump.wait(Duration::ZERO));
    server.revoke_ed25519_pubkey(&device.ed25519_pubkey);
    assert_media_blocked(&server);
    server.authorize_ed25519_pubkey(device.ed25519_pubkey, PERM_ALL_DEFAULT);
    assert_media_blocked(&server);
    assert!(replacement.pop_reassembled_video_frame().is_none());
    server.shutdown();
    assert!(server.state.host_pump.wait(Duration::ZERO));
}
