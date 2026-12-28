use super::*;
use crate::media_caps::{CapabilityExtension, NegotiatedVideoFormat};
use crate::protocol::StartSessionResponse;
use crate::{
    ffi_block_on, get_client, vibe_client_close, vibe_client_connect_and_launch_with_catalog,
    vibe_client_performance_plan, vibe_free_string, vibe_identity_destroy, vibe_identity_generate,
    vibe_server_active_media_session_id, vibe_server_authorize_ed25519,
    vibe_server_performance_plan, vibe_server_start_desktop, vibe_server_stop,
};
use serde_json::json;
use std::ffi::CString;

fn profiles() -> serde_json::Value {
    json!({
        "requestYuv444": true, "preferredCodec":"auto", "requestHdr10":false,
        "experimentRequests":255, "desktopOptions":248, "supportsDesktopPatches":true,
        "maxWidth":8192, "maxHeight":8192, "maxFps":240,
        "videoProfiles":[
            {"codec":1}, {"codec":2}, {"codec":3},
            {"codec":1,"bitDepth":8,"chromaSubsampling":3,"hardwareAccelerated":false,
             "maxWidth":3200,"maxHeight":2136,"maxFpsX100":14400}
        ]
    })
}

#[test]
fn yuv444_requires_a_single_explicit_request_and_a_matching_sdr_profile() {
    let mut peer =
        MediaCapabilityCatalog::from_client_json_flexible(&profiles().to_string()).unwrap();
    let mut host = HostCapabilities {
        video_codecs_mask: 7,
        media_catalog: Some(peer.clone()),
        ..Default::default()
    };
    let mut req = StartSessionRequest {
        app_id: 1,
        width: 3200,
        height: 2136,
        fps_x100: 14400,
        client_media_catalog: Some(peer.clone()),
        ..Default::default()
    };
    let resp = StartSessionResponse {
        accepted: true,
        negotiated_codec: CODEC_H264,
        negotiated_video: Some(NegotiatedVideoFormat {
            codec: CODEC_H264,
            bit_depth: 8,
            chroma_subsampling: CHROMA_444,
            color_transfer: TRANSFER_BT709_SDR,
            color_primaries: PRIMARIES_BT709,
            ..Default::default()
        }),
        experiment_capabilities: Some(255),
        ..Default::default()
    };
    assert!(!yuv444::available(&host, &req));
    assert!(!yuv444::valid_launch(&req, &resp));
    yuv444::set_request(&mut peer, true);
    req.client_media_catalog = Some(peer.clone());
    assert!(yuv444::available(&host, &req));
    assert!(yuv444::valid_launch(&req, &resp));
    for invalid in [
        StartSessionResponse {
            experiment_capabilities: None,
            ..resp.clone()
        },
        StartSessionResponse {
            desktop_patches: true,
            ..resp.clone()
        },
        StartSessionResponse {
            performance_flags: opt::CODEC,
            ..resp.clone()
        },
        StartSessionResponse {
            negotiated_codec: CODEC_HEVC,
            ..resp.clone()
        },
    ] {
        assert!(!yuv444::valid_launch(&req, &invalid));
    }
    let plan = yuv444::launch_plan(&resp, req.width, req.height);
    assert_eq!(plan >> 48, 0x3ff);
    assert!(opt::valid_capabilities(plan));
    let mut switched = crate::protocol::ReconfigureSessionResponse {
        applied: true,
        active_codec: CODEC_H264,
        active_bit_depth: 8,
        active_chroma: CHROMA_444,
        ..Default::default()
    };
    assert!(!yuv444::valid_resize(plan & !opt::YUV444, &switched));
    switched.active_chroma = CHROMA_420;
    assert!(!yuv444::valid_resize(plan, &switched));
    for extra in [1, 1 << 9, 1 << 58, 1 << 63] {
        assert!(!opt::valid_capabilities(plan | extra));
    }
    let request = peer.extensions.last().unwrap().clone();
    for invalid in [
        CapabilityExtension {
            version: 2,
            ..request.clone()
        },
        CapabilityExtension {
            critical: true,
            ..request.clone()
        },
        CapabilityExtension {
            payload: vec![1],
            ..request.clone()
        },
    ] {
        *req.client_media_catalog
            .as_mut()
            .unwrap()
            .extensions
            .last_mut()
            .unwrap() = invalid;
        assert!(!yuv444::available(&host, &req));
    }
    req.client_media_catalog = Some(peer.clone());
    req.client_media_catalog
        .as_mut()
        .unwrap()
        .extensions
        .push(request);
    assert!(!yuv444::available(&host, &req));
    req.client_media_catalog = Some(peer);
    req.enable_hdr10 = true;
    assert!(!yuv444::available(&host, &req));
    req.enable_hdr10 = false;
    req.app_id = 0;
    assert!(!yuv444::available(&host, &req));
    req.app_id = 1;
    host.media_catalog.as_mut().unwrap().video_profiles[3].bit_depth = 10;
    assert!(!yuv444::available(&host, &req));
}

fn apply(server: u64, client: u64, mask: u32, ready: bool) -> Result<u64, String> {
    let session = vibe_server_active_media_session_id(server);
    let server = get_server(server).unwrap();
    let client = get_client(client).unwrap();
    ffi_block_on(async {
        tokio::select! {
            result = client.apply_experiments(mask) => result,
            _ = async {
                loop {
                    crate::experiment_control::pump(&server.state, session, |_| ready);
                    tokio::time::sleep(std::time::Duration::from_millis(2)).await;
                }
            } => unreachable!()
        }
    })
}

#[test]
fn yuv444_desktop_ffi_pins_chroma_for_resize_live_options_and_restart() {
    let (mut host_key, mut peer_key) = (std::ptr::null_mut(), std::ptr::null_mut());
    let mut port = 0;
    let (host, viewer, handle) = unsafe {
        let host = vibe_identity_generate(c"host".as_ptr(), &mut host_key);
        let viewer = vibe_identity_generate(c"peer".as_ptr(), &mut peer_key);
        let handle =
            vibe_server_start_desktop(c"127.0.0.1:0".as_ptr(), host, c"host".as_ptr(), &mut port);
        assert_eq!(vibe_server_authorize_ed25519(handle, peer_key, 0), 0);
        (host, viewer, handle)
    };
    let server = get_server(handle).unwrap();
    let addr = CString::new(format!("127.0.0.1:{port}")).unwrap();
    let config = |options, software| {
        vibe_server_set_desktop_media_capabilities(handle, options, software, 0, 0)
    };
    let connect = |json: &serde_json::Value| {
        let catalog = CString::new(json.to_string()).unwrap();
        unsafe {
            vibe_client_connect_and_launch_with_catalog(
                addr.as_ptr(),
                viewer,
                host_key,
                1,
                3200,
                2136,
                14400,
                50000,
                catalog.as_ptr(),
                std::ptr::null_mut(),
            )
        }
    };
    let launch = |json: serde_json::Value, codec, chroma| {
        let client = connect(&json);
        assert!(
            get_client(client).is_some(),
            "launch failed (kind {}), synthetic catalog {json}",
            crate::take_last_connect_error_kind()
        );
        let event = server.pop_reconfigure_event().unwrap();
        assert_eq!(
            (
                event.codec,
                event.chroma_subsampling,
                event.bit_depth,
                event.enable_hdr10
            ),
            (codec, chroma, 8, 0)
        );
        let session = vibe_server_active_media_session_id(handle);
        let plan = vibe_client_performance_plan(client);
        assert_eq!(vibe_server_performance_plan(handle, session), plan);
        assert_eq!((plan >> 8) & 255, u64::from(codec));
        assert_eq!(plan & opt::YUV444 != 0, chroma == CHROMA_444);
        client
    };
    assert_eq!(config(0, AVC_444), -1);
    assert_eq!(config(HARDWARE_AVC_444, 0), -1);
    assert_eq!(config(0x700ff, 1), 0);
    let fallback = launch(profiles(), CODEC_AV1, CHROMA_420);
    assert_eq!(config(0x700ff, 1 | AVC_444), 0);
    assert_eq!(
        apply(handle, fallback, 0x1ff, true).unwrap() & opt::YUV444,
        0
    );
    vibe_client_close(fallback);

    for (key, value, codec) in [
        ("requestYuv444", json!(false), CODEC_AV1),
        ("requestYuv444", json!(1), CODEC_AV1),
        ("preferredCodec", json!("hevc"), CODEC_HEVC),
        ("preferredCodec", json!("av1"), CODEC_AV1),
        ("requestHdr10", json!(true), CODEC_AV1),
        ("videoProfiles", json!([{"codec":1}]), CODEC_H264),
    ] {
        let mut profile = profiles();
        profile[key] = value;
        vibe_client_close(launch(profile, codec, CHROMA_420));
    }
    for (hardware, software) in [(0, 1 | AVC_444), (HARDWARE_AVC_444, 1)] {
        assert_eq!(config(0x700ff | hardware, software), 0);
        let mut profile = profiles();
        profile["preferredCodec"] = json!("h264");
        let handle_c = launch(profile, CODEC_H264, CHROMA_444);
        let client = get_client(handle_c).unwrap();
        let boot = ffi_block_on(client.fetch_bootstrap("")).unwrap();
        assert_eq!(boot.experiment_capabilities, Some(255));
        let caps = boot.capabilities.unwrap();
        assert_eq!(caps.video_codecs_mask, 7);
        let formats = caps.media_catalog.unwrap().video_profiles;
        assert_eq!(formats.len(), 4);
        assert_eq!(formats[3].hw_accelerated, hardware != 0);
        let original = vibe_client_performance_plan(handle_c);
        assert_eq!(original & 255, 0);
        assert_eq!(original >> 48, 0x3ff);
        assert_eq!(apply(handle, handle_c, 255, false).unwrap(), original);
        assert!(apply(handle, handle_c, 0x1ff, false).is_err());
        assert_eq!(apply(handle, handle_c, 0x1ff, true).unwrap(), original);
        let mut resize = ReconfigureSessionRequest {
            width: 1920,
            height: 1080,
            fps_x100: 6000,
            codec: CODEC_HEVC,
            enable_hdr10: true,
            bit_depth: 10,
            chroma_subsampling: CHROMA_420,
            ..Default::default()
        };
        let answer = ffi_block_on(client.reconfigure_session(&resize)).unwrap();
        assert!(answer.applied);
        assert_eq!(
            (
                answer.active_codec,
                answer.active_bit_depth,
                answer.active_chroma
            ),
            (CODEC_H264, 8, CHROMA_444)
        );
        assert_eq!(
            server.pop_reconfigure_event().unwrap().chroma_subsampling,
            CHROMA_444
        );
        let plan = vibe_client_performance_plan(handle_c);
        assert_eq!(
            plan,
            vibe_server_performance_plan(handle, vibe_server_active_media_session_id(handle))
        );
        assert_eq!(plan >> 48, 0x3ff);
        resize.width = 3840;
        assert!(
            !ffi_block_on(client.reconfigure_session(&resize))
                .unwrap()
                .applied
        );
        assert_eq!(config(0x700ff, 1), 0);
        assert!(apply(handle, handle_c, 0x1ff, true).is_err());
        assert_eq!(vibe_client_performance_plan(handle_c), plan);
        vibe_client_close(handle_c);
    }
    assert_eq!(config(0, 1 | AVC_444), 0);
    let software = launch(profiles(), CODEC_H264, CHROMA_444);
    assert_eq!(vibe_client_performance_plan(software) >> 48, 0x300);
    vibe_client_close(software);
    // An older peer omitting maxFps advertises at most 120 Hz. A 144 Hz
    // launch must fail until the peer explicitly offers that refresh rate.
    let mut legacy = json!({"videoProfiles":[{"codec":1}]});
    assert_eq!(connect(&legacy), 0);
    assert!(server.pop_reconfigure_event().is_none());
    legacy["maxFps"] = json!(144);
    vibe_client_close(launch(legacy, CODEC_H264, CHROMA_420));
    vibe_server_stop(handle);
    vibe_identity_destroy(host);
    vibe_identity_destroy(viewer);
    vibe_free_string(host_key);
    vibe_free_string(peer_key);
}
