use crate::crypto_pair::VibeIdentity;
use crate::endpoint::{VibeQuicClient, VibeQuicServer};
use crate::experiment_control::{Change, pump, submit};
use crate::media_caps::{CODEC_AV1, CODEC_H264, MediaCapabilityCatalog};
use crate::performance_options as opt;
use crate::protocol::{
    PERM_LAUNCH, StartSessionRequest, VIDEO_FLAG_END_OF_FRAME, VIDEO_FLAG_KEYFRAME,
};
use crate::tests::build_test_bootstrap;
use std::sync::atomic::Ordering::{Acquire, Release};
use std::time::Duration;

#[test]
fn explicit_controller_requests_are_limited_by_availability_only() {
    for mask in 0..256 {
        let json = format!(
            r#"{{"videoProfiles":[{{"codec":1}}],"desktopOptions":248,"experimentRequests":{mask}}}"#
        );
        let c = MediaCapabilityCatalog::from_client_json_flexible(&json).unwrap();
        assert_eq!(opt::requested(Some(&c)), mask);
        assert_eq!(opt::offered(Some(&c)), 248);
        // Discard the retired preference, preserving every other bit.
        for saved in [mask, mask | opt::RESTART] {
            assert_eq!(opt::controller_requests(saved, 248), saved | opt::CODEC);
            assert_eq!(opt::controller_requests(saved, 0), saved & !opt::CODEC);
        }
        for host in 0..256 {
            // There is no host default: 256 controller masks x 256 capabilities.
            assert_eq!(opt::requested_policy(0x70000 | host, 0), 0x70000);
            assert_eq!(
                opt::requested_policy(0x70000 | host, mask),
                0x70000 | (host & mask)
            );
        }
    }
    for value in ["null", "-1", "256", "65536", "1.5", "true", r#""3""#] {
        let json = format!(r#"{{"videoProfiles":[{{"codec":1}}],"experimentRequests":{value}}}"#);
        assert!(MediaCapabilityCatalog::from_client_json_flexible(&json).is_err());
    }
    let mut c = MediaCapabilityCatalog::default_desktop_host_catalog();
    assert_eq!(opt::requested(Some(&c)), 0);
    assert_eq!(opt::requested(None), 0);
    assert_eq!(opt::capabilities(0), None);
    assert_eq!(opt::capabilities(opt::HOST_PROBED), Some(0));
    assert!(!opt::valid_capabilities(1 << 48));
    assert!(!opt::valid_capabilities((1 << 56) | 255));
    let mut json = serde_json::to_value(&c).unwrap();
    json["experimentRequests"] = serde_json::json!(0);
    let explicit = MediaCapabilityCatalog::from_client_json_flexible(&json.to_string()).unwrap();
    assert_eq!(opt::requested(Some(&explicit)), 0);
    c.extensions.extend([opt::requests(7), opt::requests(255)]);
    assert_eq!(opt::requested(Some(&c)), 0);
    assert_eq!(super::vibe_client_apply_experiments(0, 0), -1);
}

pub(super) async fn connect() -> (VibeQuicServer, VibeQuicClient, StartSessionRequest, u64) {
    let host = VibeIdentity::generate("test-host").unwrap();
    let viewer = VibeIdentity::generate("test-viewer").unwrap();
    let server = VibeQuicServer::bind(
        "127.0.0.1:0".parse().unwrap(),
        host.clone(),
        build_test_bootstrap(),
    )
    .unwrap();
    server.authorize_ed25519_pubkey(viewer.ed25519_pubkey, PERM_LAUNCH);
    let client = VibeQuicClient::connect_pinned(server.local_addr(), &viewer, host.ed25519_pubkey)
        .await
        .unwrap();
    assert!(client.apply_experiments(2).await.is_err());
    server.state.performance_options.store(0x700ff, Release);
    server.state.patch_enabled.store(true, Release);
    let mut cat = MediaCapabilityCatalog::default_desktop_host_catalog();
    cat.video_profiles = (1..=3).map(opt::profile).collect();
    cat.extensions = vec![
        opt::offer(248, 0),
        crate::desktop_patch::capability(),
        opt::requests(0),
    ];
    let req = StartSessionRequest {
        app_id: 1,
        width: 3200,
        height: 2136,
        fps_x100: 14400,
        codec: CODEC_H264,
        target_max_bitrate_kbps: 100_000,
        min_floor_bitrate_kbps: 5_000,
        client_media_catalog: Some(cat),
        request_virtual_display: true,
        ..Default::default()
    };
    let first = client.start_session(&req).await.unwrap();
    assert!(first.accepted && first.desktop_patches);
    // A legacy explicit zero disables every experiment, not the codec preference.
    assert_eq!(first.performance_flags, opt::CODEC);
    assert_eq!(first.negotiated_codec, CODEC_AV1);
    (server, client, req, first.session_id)
}

async fn change(
    server: &VibeQuicServer,
    client: &VibeQuicClient,
    id: u64,
    mask: u32,
    prepare: bool,
) -> Result<u64, String> {
    tokio::select! {
        result=client.apply_experiments(mask)=>result,
        _=async {
            loop {
                pump(&server.state,id,|_|prepare);
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }=>unreachable!()
    }
}

#[tokio::test]
async fn live_switch_restart_and_rollback_keep_the_connection_and_display() {
    let (server, client, _, id) = connect().await;
    let active = server.state.streaming_client().unwrap();
    let conn = active.conn.stable_id();
    let display = active.display_mode.load(Acquire);
    let old = active.performance_plan.load(Acquire);
    let original = server.state.media_epoch.load(Acquire);
    assert!(change(&server, &client, id, 0x201, true).await.is_err());
    assert!(change(&server, &client, id, 0x1ff, false).await.is_err());
    assert_eq!(active.performance_plan.load(Acquire), old);
    assert_eq!(client.performance_plan.load(Acquire), old);
    assert_eq!(server.state.media_epoch.load(Acquire), original);
    let same = change(&server, &client, id, 0, true).await.unwrap();
    assert_eq!(same, old);
    assert_eq!(server.state.media_epoch.load(Acquire), original);
    let live = change(&server, &client, id, 255, true).await.unwrap();
    assert_eq!(live & 255, u64::from(opt::CODEC | opt::LIVE));
    assert_eq!(live >> 8, old >> 8);
    let center = change(&server, &client, id, 0x1ff, true).await.unwrap();
    assert_eq!(
        center & 255,
        u64::from(opt::LOCAL | opt::CENTER | opt::CODEC)
    );
    assert_eq!((center >> 8) & 255, u64::from(CODEC_AV1));
    assert_eq!(center >> 16, old >> 16);
    let no_reopen = change(&server, &client, id, 0, true).await.unwrap();
    assert_eq!(no_reopen & 255, u64::from(opt::CENTER | opt::CODEC));
    let moves = change(&server, &client, id, 0x17f, true).await.unwrap();
    assert_eq!(moves & 255, 127);
    let restored = change(&server, &client, id, 0x100, true).await.unwrap();
    assert_eq!(restored, old);
    let before = server.state.media_epoch.load(Acquire);
    assert_eq!(
        change(&server, &client, id, 0x100, true).await.unwrap(),
        old
    );
    assert_eq!(server.state.media_epoch.load(Acquire), before + 1);
    assert_eq!(active.media_session_id.load(Acquire), id);
    assert_eq!(active.display_mode.load(Acquire), display);
    assert_eq!(
        server.state.streaming_client().unwrap().conn.stable_id(),
        conn
    );
    assert_eq!(server.state.performance_options.load(Acquire), 0x700ff);
    // The former host-inheritance request is not a valid command.
    assert!(change(&server, &client, id, 0x200, true).await.is_err());
    assert!(change(&server, &client, id, 0x300, true).await.is_err());
    let individual = change(&server, &client, id, 0x107, true).await.unwrap();
    assert_eq!(individual & 255, 7 | u64::from(opt::CODEC));
    assert_eq!(individual >> 48, 0x1ff);
    let global = change(&server, &client, id, 0x142, true).await.unwrap();
    assert_eq!(global & 255, 0x42 | u64::from(opt::CODEC));
    assert_eq!(global >> 48, 0x1ff);
    let off = change(&server, &client, id, 0, true).await.unwrap();
    assert_eq!(off & 255, u64::from(opt::CODEC));
    assert_eq!(off >> 48, 0x1ff);
    assert_eq!(server.state.performance_options.load(Acquire), 0x700ff);
    // Hardware or administrative restrictions still limit unsupported options.
    server.state.performance_options.store(0x70002, Release);
    let reduced = change(&server, &client, id, 0x1ff, true).await.unwrap();
    assert_eq!(reduced & 255, 2);
    assert_eq!(reduced >> 48, 0x102);
    // Bootstrap exposes only capabilities. It cannot reveal another device's selections.
    let info = client.fetch_bootstrap("").await.unwrap();
    let json = serde_json::to_value(&info).unwrap();
    assert_eq!(json["experimentCapabilities"], 2);
    assert!(json.get("experimentRequests").is_none() && json.get("performance_flags").is_none());
    server
        .state
        .performance_options
        .store(opt::HOST_PROBED, Release);
    assert_eq!(
        client
            .fetch_bootstrap("")
            .await
            .unwrap()
            .experiment_capabilities,
        Some(0)
    );
    server.state.performance_options.store(0, Release);
    let unknown = serde_json::to_value(client.fetch_bootstrap("").await.unwrap()).unwrap();
    assert!(unknown.get("experimentCapabilities").is_none());
}

#[tokio::test]
async fn explicit_device_settings_take_precedence_on_launch() {
    let (server, client, mut req, _) = connect().await;
    let catalog = req.client_media_catalog.as_mut().unwrap();
    catalog.extensions.pop();
    catalog.extensions.push(opt::requests(0x17));
    server.state.performance_options.store(0x700ff, Release);
    let custom = client.start_session(&req).await.unwrap();
    assert_eq!(custom.experiment_capabilities, Some(255));
    assert_eq!(custom.performance_flags, 0x17);
    assert_eq!(custom.negotiated_codec, CODEC_AV1);
    assert_eq!(server.state.performance_options.load(Acquire), 0x700ff);
    req.client_media_catalog.as_mut().unwrap().extensions.pop();
    let absent = client.start_session(&req).await.unwrap();
    assert_eq!(absent.performance_flags, opt::CODEC);
    assert_eq!(absent.experiment_capabilities, Some(255));
    assert_eq!(client.performance_plan.load(Acquire) >> 48, 0x1ff);
    assert_eq!(absent.negotiated_codec, CODEC_AV1);
}

#[tokio::test]
async fn switching_controllers_never_carries_preferences_across() {
    let (server, first, mut req, id) = connect().await;
    let enabled = change(&server, &first, id, 0x17f, true).await.unwrap();
    assert_eq!(enabled & 255, 127);
    let other = VibeIdentity::generate("second-viewer").unwrap();
    server.authorize_ed25519_pubkey(other.ed25519_pubkey, PERM_LAUNCH);
    let second = VibeQuicClient::connect_pinned(
        server.local_addr(),
        &other,
        server.state.identity.ed25519_pubkey,
    )
    .await
    .unwrap();
    let boot = second.fetch_bootstrap("").await.unwrap();
    assert_eq!(boot.experiment_capabilities, Some(255));
    let json = serde_json::to_value(&boot).unwrap();
    assert!(json.get("experimentRequests").is_none() && json.get("performance_flags").is_none());
    // A new controller without a preference gets no experiments, even when
    // the previous controller had all six compatible experiments active.
    req.client_media_catalog.as_mut().unwrap().extensions.pop();
    let started = second.start_session(&req).await.unwrap();
    assert!(started.accepted && started.session_id != id);
    assert_eq!(started.performance_flags, opt::CODEC);
    assert_eq!(second.performance_plan.load(Acquire) >> 48, 0x1ff);
    let limited = change(&server, &second, started.session_id, 3, true)
        .await
        .unwrap();
    assert_eq!(limited & 255, 3 | u64::from(opt::CODEC));
    assert_eq!(first.performance_plan.load(Acquire) & 255, 127);
    assert_eq!(server.state.performance_options.load(Acquire), 0x700ff);
}

#[tokio::test]
async fn late_requests_and_revoked_grants_cannot_change_a_fresh_session() {
    let (server, client, req, id) = connect().await;
    let original = server.state.streaming_client().unwrap();
    let next = client.start_session(&req).await.unwrap().session_id;
    assert_ne!(next, id);
    let change = Change {
        session: id,
        serial: 1,
        requests: 255,
    };
    assert_eq!(submit(&server.state, &original.conn, change).await.plan, 0);
    let result = tokio::select! {
        result=client.apply_experiments(0x101)=>result,
        _=async {
            loop {
                pump(&server.state,next,|_|{
                    server.state.authorized_ed25519.remove(&original.pubkey);
                    true
                });
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }=>unreachable!()
    };
    assert!(result.is_err());
    assert_eq!(original.performance_plan.load(Acquire) & 255, u64::from(opt::CODEC));
    assert_eq!(server.state.media_epoch.load(Acquire), 1);
}

#[tokio::test]
async fn early_new_idr_survives_a_late_control_reply() {
    let (server, client, _, id) = connect().await;
    let result = tokio::select! {
        result=client.apply_experiments(0x100)=>result,
        _=async {
            loop {
                pump(&server.state, id, |_| {
                    let mut queue = client.received_reassembled_frames.lock().unwrap();
                    for (epoch, id, key) in [(1, 7, true), (2, 8, false), (2, 9, true), (2, 10, false)] {
                        queue.push_back(crate::reassembler::ReassembledVideoFrame {
                            queued_at: None,
                            track_id:0, frame_id:id, media_epoch_low4:epoch,
                            flags: if key { VIDEO_FLAG_KEYFRAME } else { 0 },
                            mark_slot:0, ref_slot:0, slice_count:1, sideband_tlvs:vec![],
                            payload:bytes::Bytes::from_static(&[1])
                        });
                    }
                    true
                });
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }=>unreachable!()
    };
    assert!(result.is_ok());
    assert_eq!(client.pop_reassembled_video_frame().unwrap().frame_id, 9);
    assert_eq!(client.pop_reassembled_video_frame().unwrap().frame_id, 10);
    assert!(client.pop_reassembled_video_frame().is_none());
}

#[tokio::test]
async fn switching_rejects_queued_pictures_and_admits_new_epoch_idrs_through_wrap() {
    let (server, client, _, id) = connect().await;
    for i in 1..=20 {
        server
            .send_video_frame_packetized(
                0,
                i,
                VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_END_OF_FRAME,
                false,
                None,
                0,
                None,
                &[],
                &[&[0, 0, 0, 1, 0x65, 1]],
            )
            .unwrap();
        tokio::time::timeout(Duration::from_secs(1), async {
            while client
                .received_reassembled_frames
                .lock()
                .unwrap()
                .is_empty()
            {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .unwrap();
        let f = client
            .received_reassembled_frames
            .lock()
            .unwrap()
            .front()
            .cloned()
            .unwrap();
        assert_eq!(f.frame_id, i);
        assert_eq!(f.media_epoch_low4, (i & 15) as u8);
        assert!(f.flags & VIDEO_FLAG_KEYFRAME != 0);
        let plan = change(&server, &client, id, 0x100 | (i & 7), true)
            .await
            .unwrap();
        assert_eq!(plan & 7, u64::from(i & 7));
        assert!(client.pop_reassembled_video_frame().is_none());
    }
}

#[test]
fn desktop_codec_selection_honours_the_format_dropdown() {
    let profiles: Vec<_> = (1..=3)
        .map(|id| {
            serde_json::json!({
                "codec": id, "bitDepth": 8, "maxWidth": 3840, "maxHeight": 2160, "maxFps": 144
            })
        })
        .collect();
    for (format, expected) in [
        ("auto", CODEC_AV1),
        ("h264", CODEC_H264),
        ("hevc", crate::media_caps::CODEC_HEVC),
        ("av1", CODEC_AV1),
    ] {
        let json = serde_json::json!({"videoProfiles":profiles, "desktopOptions":16,
            "maxWidth":3840, "maxHeight":2160, "maxFps":144,
            "preferredCodec":format, "experimentRequests":0});
        let catalog = MediaCapabilityCatalog::from_client_json_flexible(&json.to_string()).unwrap();
        let req = StartSessionRequest {
            app_id: 1,
            width: 3200,
            height: 2136,
            fps_x100: 14400,
            target_max_bitrate_kbps: 100000,
            client_media_catalog: Some(catalog),
            ..Default::default()
        };
        assert_eq!(opt::choose_codec(0x70010, &req), Some(expected), "{format}");
    }
}
