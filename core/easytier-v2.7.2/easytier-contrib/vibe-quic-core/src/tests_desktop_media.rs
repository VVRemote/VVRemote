use crate::crypto_pair::VibeIdentity;
use crate::endpoint::VibeQuicClient;
use crate::media_caps::{
    AUDIO_LAYOUT_STEREO_2_0, CHROMA_420, CHROMA_444, CODEC_AV1, CODEC_H264, CODEC_HEVC,
    MediaCapabilityCatalog, PRIMARIES_BT709, TRANSFER_BT709_SDR,
};
use crate::performance_options as opt;
use crate::protocol::{
    HostCapabilities, PERM_ALL_DEFAULT, ReconfigureSessionRequest, StartSessionRequest,
};
use crate::vibe_server_set_desktop_media_capabilities as configure;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desktop_restart_never_rejects_a_saved_viewer_during_encoder_probe() {
    use crate::controller_route::ControllerRoute;
    use crate::protocol::PERM_PRESENCE;
    use std::time::Duration;
    let mut public_key = std::ptr::null_mut();
    let mut port = 0;
    let id = unsafe { crate::vibe_identity_generate(c"restart".as_ptr(), &mut public_key) };
    let handle = unsafe {
        crate::vibe_server_start_desktop_managed(
            c"127.0.0.1:0".as_ptr(), id, c"restart".as_ptr(), &mut port,
        )
    };
    let srv = crate::get_server(handle).unwrap();
    let addr = srv.local_addr();
    let key = srv.state.identity.ed25519_pubkey;
    let viewer = VibeIdentity::generate("existing-viewer").unwrap();
    let status = || VibeQuicClient::query_status(addr, &viewer, key, ControllerRoute::System);
    // A probe during restart can wait or see a transport error. It must
    // neither authenticate nor produce a permanent authorization rejection.
    let early = tokio::time::timeout(Duration::from_millis(650), status()).await;
    if let Ok(result) = early {
        let error = result.err().expect("host accepted before grants were restored");
        assert!(!crate::ffi_abr::is_connect_error_security_rejection(&error), "{error}");
        assert!(!error.contains("403"), "{error}");
    }
    srv.authorize_ed25519_pubkey(viewer.ed25519_pubkey, PERM_PRESENCE);
    assert_eq!(configure(handle, 0, 1, 11, 0), -1);
    assert!(!matches!(tokio::time::timeout(Duration::from_millis(300), status()).await, Ok(Ok(_))));
    assert_eq!(configure(handle, 0, 1, 10000, 0), 0);
    tokio::time::timeout(Duration::from_secs(3), status()).await.unwrap().unwrap();
    assert_eq!(srv.state.authorized_ed25519.get(&viewer.ed25519_pubkey).unwrap().permissions_mask,
               PERM_PRESENCE);
    srv.revoke_ed25519_pubkey(&viewer.ed25519_pubkey);
    let denied = tokio::time::timeout(Duration::from_secs(3), status()).await.unwrap();
    let err = denied.err().expect("revoked viewer must not be allowed after startup");
    assert!(err.contains("403") || crate::ffi_abr::is_connect_error_security_rejection(&err), "{err}");
    crate::vibe_server_stop(handle);
    crate::vibe_identity_destroy(id);
    crate::vibe_free_string(public_key);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desktop_pair_success_waits_for_a_durable_record() {
    use crate::host_pin::Phase;
    use std::ffi::{c_char, c_void};
    use std::time::Duration;

    struct Store {
        allowed: bool,
        observed: Option<(u64, u32)>,
    }

    unsafe extern "C" fn save(ctx: *mut c_void, _key: *const c_char, mask: u32, id: u64) -> u32 {
        let store = unsafe { &mut *ctx.cast::<Store>() };
        store.observed = Some((id, mask));
        if store.allowed { mask } else { 0 }
    }

    let mut port = 0;
    let id = unsafe { crate::vibe_identity_generate(c"host".as_ptr(), std::ptr::null_mut()) };
    let handle = unsafe {
        crate::vibe_server_start_desktop_managed(
            c"127.0.0.1:0".as_ptr(), id, c"host".as_ptr(), &mut port,
        )
    };
    let srv = crate::get_server(handle).unwrap();
    assert_eq!(configure(handle, 0, 1, 10000, 0), 0);
    for accepted in [false, true] {
        let mut store = Store { allowed: accepted, observed: None };
        let (_, uri) = srv.arm_one_time_enrollment_uri(None).unwrap();
        let ticket = crate::host_invitation::vibe_server_invitation_status(handle) >> 8;
        let viewer = VibeIdentity::generate("tablet").unwrap();
        let key = viewer.ed25519_pubkey;
        let pair = tokio::spawn(async move {
            VibeQuicClient::pair_with_enrollment_uri(&uri, &viewer, "tablet", "Tablet").await
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                assert!(!srv.state.authorized_ed25519.contains_key(&key));
                let result = unsafe {
                    crate::vibe_server_pump_enrollment(
                        handle, std::ptr::from_mut(&mut store).cast(), Some(save),
                    )
                };
                if result != 0 {
                    assert_eq!(result, if accepted { 1 } else { -1 });
                    break;
                }
                assert!(!pair.is_finished(), "pairing completed before storage confirmation");
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }).await.unwrap();
        let outcome = tokio::time::timeout(Duration::from_secs(5), pair).await.unwrap().unwrap();
        assert_eq!(outcome.is_ok(), accepted);
        assert_eq!(store.observed.unwrap().0, ticket);
        assert_eq!(srv.state.authorized_ed25519.contains_key(&key), accepted);
        let phase = if accepted { Phase::Paired } else { Phase::Failed };
        assert_eq!(crate::host_invitation::vibe_server_invitation_status(handle) & 255, phase as u64);
        // The peer can observe the reply just before the server releases its
        // one-flight guard, especially on a busy shared runner.
        tokio::time::timeout(Duration::from_secs(2), async {
            while srv.state.pairing_in_flight.load(std::sync::atomic::Ordering::Acquire) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }).await.unwrap();
    }
    crate::vibe_server_stop(handle);
    crate::vibe_identity_destroy(id);
}

fn verify_catalog(caps: &HostCapabilities, mask: u32, hardware: u32) {
    assert_eq!(caps.video_codecs_mask, mask);
    assert!(!caps.hdr10_capable && !caps.ltr_frame_repair_capable);
    let cat = caps.media_catalog.as_ref().unwrap();
    assert!(cat.dynamic_hdr.is_none() && cat.npu_motion_assist.is_none());
    assert!(cat.slice_caps.is_empty() && cat.extensions.is_empty());
    assert_eq!(cat.max_ltr_slots, 0);
    let mut formats = 0;
    for p in &cat.video_profiles {
        let bit = 1 << (p.codec - 1);
        assert_eq!(formats & bit, 0);
        formats |= bit;
        assert_eq!(p.hw_accelerated, hardware & bit != 0);
        assert_eq!((p.bit_depth, p.chroma_subsampling), (8, CHROMA_420));
        assert_eq!(p.color_primaries, [PRIMARIES_BT709]);
        assert_eq!(p.color_transfers, [TRANSFER_BT709_SDR]);
    }
    assert_eq!(formats, mask);
}

#[test]
fn native_desktop_profiles_are_exactly_the_probed_sdr_union() {
    for hardware in 0..=7 {
        for software in 0..=7 {
            let caps = HostCapabilities {
                video_codecs_mask: hardware | software,
                media_catalog: Some(crate::desktop_media::catalog(hardware, software, 0, false)),
                ..Default::default()
            };
            verify_catalog(&caps, hardware | software, hardware);
            assert!(caps.media_catalog.as_ref().unwrap().audio.is_none());
        }
    }
}

#[test]
fn desktop_manual_codec_requires_the_exact_capture_and_decoder_format() {
    let mut host = HostCapabilities {
        video_codecs_mask: 3,
        media_catalog: Some(crate::desktop_media::catalog(0, 3, 0, false)),
        ..Default::default()
    };
    let peer = MediaCapabilityCatalog::from_client_json_flexible(
        r#"{"preferredCodec":"hevc","desktopOptions":0,"videoProfiles":[{"codec":1},{"codec":2}]}"#,
    )
    .unwrap();
    let mut req = StartSessionRequest {
        app_id: 1,
        width: 1920,
        height: 1080,
        fps_x100: 6000,
        client_media_catalog: Some(peer),
        ..Default::default()
    };
    let select = |host: &HostCapabilities, req: &StartSessionRequest| {
        crate::desktop_media::choose(host, 0, req)
    };
    assert_eq!(select(&host, &req), Some((CODEC_HEVC, false)));
    host.video_codecs_mask = 1;
    assert_eq!(select(&host, &req), Some((CODEC_H264, false)));
    host.video_codecs_mask = 2;
    req.client_media_catalog.as_mut().unwrap().video_profiles[1].bit_depth = 10;
    assert!(select(&host, &req).is_none());
    req.client_media_catalog.as_mut().unwrap().video_profiles[1].bit_depth = 8;
    req.client_media_catalog.as_mut().unwrap().video_profiles[1].chroma_subsampling = CHROMA_444;
    assert!(select(&host, &req).is_none());
    req.client_media_catalog.as_mut().unwrap().video_profiles[1].chroma_subsampling = CHROMA_420;
    req.fps_x100 = 14400;
    assert!(select(&host, &req).is_none());
    assert!(
        MediaCapabilityCatalog::default_desktop_host_catalog()
            .dynamic_hdr
            .is_some()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desktop_bootstrap_launch_reconfigure_and_reprobe_share_one_catalog() {
    let mut public_key = std::ptr::null_mut();
    let mut port = 0;
    let identity = unsafe { crate::vibe_identity_generate(c"desktop".as_ptr(), &mut public_key) };
    let handle = unsafe {
        crate::vibe_server_start_desktop(
            c"127.0.0.1:0".as_ptr(),
            identity,
            c"desktop".as_ptr(),
            &mut port,
        )
    };
    let server = crate::get_server(handle).unwrap();
    let viewer = VibeIdentity::generate("viewer").unwrap();
    server.authorize_ed25519_pubkey(viewer.ed25519_pubkey, PERM_ALL_DEFAULT);
    let client = VibeQuicClient::connect_pinned(
        server.local_addr(),
        &viewer,
        server.state.identity.ed25519_pubkey,
    )
    .await
    .unwrap();
    let first = client.fetch_bootstrap("").await.unwrap();
    assert_eq!(first.experiment_capabilities, None);
    verify_catalog(first.capabilities.as_ref().unwrap(), 1, 0);
    assert!(!first.apps[0].hdr_supported);

    // VideoToolbox or X11 hardware HEVC with software AVC, plus a real mic
    // endpoint. A stale app setting must not claim an HDR-capable capture path.
    assert_eq!(configure(handle, (2 << 16) | opt::CODEC, 1, 10000, 1), 0);
    let mut apps = first.apps;
    apps[0].hdr_supported = true;
    server.sync_bootstrap_apps_and_meta("desktop", apps, 0);
    assert_eq!(configure(handle, 8 << 16, 7, 10000, 1), -1);
    assert_eq!(configure(handle, 0, 8, 0, 0), -1);
    assert_eq!(configure(handle, 0, 1, 11, 0), -1);
    assert_eq!(configure(handle, 0, 1, 0, 2), -1);
    let boot = client.fetch_bootstrap("").await.unwrap();
    let caps = boot.capabilities.as_ref().unwrap();
    verify_catalog(caps, 3, 2);
    assert_eq!(boot.experiment_capabilities, Some(opt::CODEC));
    assert!(!boot.apps[0].hdr_supported);
    let audio = caps.media_catalog.as_ref().unwrap().audio.as_ref().unwrap();
    let downlink = audio.downlink.as_ref().unwrap();
    assert_eq!(downlink.supported_frame_durations_us, [10000]);
    assert_eq!(downlink.channel_layouts_mask, AUDIO_LAYOUT_STEREO_2_0);
    assert!(!downlink.spatial_object_metadata_capable);
    let mic = audio.uplink_mic.as_ref().unwrap();
    assert_eq!(mic.supported_sample_rates_hz, [16000]);
    assert_eq!(mic.max_channels, 1);
    assert!(!mic.opus_inband_fec);
    let mut peer = MediaCapabilityCatalog::default_desktop_host_catalog();
    peer.video_profiles = (1..=3).map(opt::profile).collect();
    peer.extensions = vec![opt::offer(opt::CODEC, 0)];
    let mut req = StartSessionRequest {
        app_id: 1,
        width: 1920,
        height: 1080,
        fps_x100: 6000,
        codec: CODEC_AV1,
        target_max_bitrate_kbps: 30000,
        client_media_catalog: Some(peer),
        ..Default::default()
    };
    let launch = client.start_session(&req).await.unwrap();
    assert!(launch.accepted);
    assert_eq!(launch.negotiated_codec, CODEC_HEVC);
    assert_eq!(launch.performance_flags, opt::CODEC);
    assert_eq!(
        launch.negotiated_audio.unwrap().downlink_frame_duration_us,
        10000
    );
    let send_audio = |channels, duration| {
        server
            .send_audio_frame_spatial(channels, 0, duration, 1, &[], &[0xf8, 0xff, 0xfe])
            .unwrap()
    };
    assert_eq!(send_audio(0xff, 10000), 0);
    assert_eq!(send_audio(3, 5000), 0);
    assert_ne!(send_audio(3, 10000), 0);
    let mut resize = ReconfigureSessionRequest {
        codec: CODEC_AV1,
        bit_depth: 10,
        chroma_subsampling: CHROMA_444,
        enable_hdr10: true,
        width: 1280,
        height: 720,
        ..Default::default()
    };
    let result = client.reconfigure_session(&resize).await.unwrap();
    assert!(result.applied);
    assert_eq!(
        (
            result.active_codec,
            result.active_bit_depth,
            result.active_chroma
        ),
        (CODEC_HEVC, 8, CHROMA_420)
    );
    resize.width = 9000;
    assert!(!client.reconfigure_session(&resize).await.unwrap().applied);
    assert_eq!(server.state.bootstrap.read().unwrap().active_width, 1280);

    // Disabling HEVC and audio must revoke stale capabilities, including on
    // an unchanged app list. An existing HEVC encoder cannot be resized.
    assert_eq!(configure(handle, 0, 1, 0, 0), 0);
    assert_eq!(send_audio(3, 10000), 0);
    let cached = client.fetch_bootstrap(&boot.applist_etag).await.unwrap();
    assert!(cached.applist_unmodified);
    let caps = cached.capabilities.unwrap();
    verify_catalog(&caps, 1, 0);
    assert!(caps.media_catalog.unwrap().audio.is_none());
    assert_eq!(cached.experiment_capabilities, Some(0));
    resize.width = 1920;
    assert!(!client.reconfigure_session(&resize).await.unwrap().applied);
    let restarted = tokio::select! {
        result = client.apply_experiments(opt::RESTART) => result.unwrap(),
        _ = async {
            loop {
                crate::experiment_control::pump(&server.state, launch.session_id, |_| true);
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            }
        } => unreachable!()
    };
    assert_eq!(restarted & 0xffff, u64::from(CODEC_H264) << 8);
    assert!(client.reconfigure_session(&resize).await.unwrap().applied);
    req.enable_hdr10 = true;
    let fallback = client.start_session(&req).await.unwrap();
    assert!(fallback.accepted);
    assert_eq!(fallback.negotiated_codec, CODEC_H264);
    assert_eq!(send_audio(3, 10000), 0);
    assert_eq!(
        fallback
            .negotiated_audio
            .unwrap()
            .downlink_frame_duration_us,
        0
    );
    let video = fallback.negotiated_video.unwrap();
    assert_eq!(
        (
            video.bit_depth,
            video.chroma_subsampling,
            video.color_transfer
        ),
        (8, CHROMA_420, TRANSFER_BT709_SDR)
    );
    assert!(!video.hdr10_plus_dynamic_active && video.active_dolby_vision_profile == 0);
    req.client_media_catalog.as_mut().unwrap().video_profiles = vec![opt::profile(CODEC_AV1)];
    assert!(!client.start_session(&req).await.unwrap().accepted);
    req.client_media_catalog = None;
    assert_eq!(
        client.start_session(&req).await.unwrap().negotiated_codec,
        CODEC_H264
    );
    assert_eq!(configure(handle, 0, 0, 0, 0), 0);
    let empty = client.fetch_bootstrap("").await.unwrap();
    verify_catalog(empty.capabilities.as_ref().unwrap(), 0, 0);
    assert!(!client.start_session(&req).await.unwrap().accepted);
    client.close();
    crate::vibe_server_stop(handle);
    crate::vibe_identity_destroy(identity);
    crate::vibe_free_string(public_key);
}
