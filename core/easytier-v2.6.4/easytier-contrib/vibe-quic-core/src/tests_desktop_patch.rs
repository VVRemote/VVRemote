use crate::crypto_pair::VibeIdentity;
use crate::desktop_patch::{self, MAX_WIRE, PatchInbox, RECT_HEADER};
use crate::endpoint::{VibeQuicClient, VibeQuicServer};
use crate::media_caps::{CODEC_H264, MediaCapabilityCatalog};
use crate::protocol::{PERM_ALL_DEFAULT, StartSessionRequest};
use crate::tests::build_test_bootstrap;
use crate::transport::TransportLinkClass;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

#[test]
fn independent_rectangles_are_bounded_and_ignore_old_sessions() {
    let geometry = [128, 128, 30, 70, 65535, 65535];
    let raw = [0x97, 0xb5, 0, 255].repeat(16384);
    let encode = |id, serial, limit| desktop_patch::encode(7, id, serial, &geometry, &raw, limit);
    let first = encode(80, u32::MAX, 4096).unwrap();
    assert_eq!(first[32], 1);
    assert!(encode(80, 0, 40).is_none());
    assert!(desktop_patch::encode(7, 80, 0, &[4096, 9, 0, 0, 1, 1], &raw, MAX_WIRE).is_none());
    let inbox = PatchInbox::default();
    inbox.start(7);
    inbox.insert(&first[4..], 7);
    assert!(inbox.take_for(79).is_none());
    let got = inbox.take_for(80).unwrap();
    assert_eq!(&got[RECT_HEADER..], raw.as_slice());
    let second = encode(81, 0, MAX_WIRE).unwrap();
    inbox.insert(&second[4..], 7);
    inbox.insert(&first[4..], 7);
    assert!(inbox.take_for(80).is_none());
    assert!(inbox.take_for(81).is_some());
    inbox.insert(&second[4..], 7);
    assert!(inbox.take_for(81).is_none());
    let third = encode(81, 1, MAX_WIRE).unwrap();
    inbox.insert(&third[4..], 7);
    assert!(inbox.take_for(82).is_none());
    assert!(inbox.take_for(81).is_none());
    inbox.start(8);
    inbox.insert(&third[4..], 7);
    inbox.insert(&third[4..], 8);
    assert!(inbox.take_for(81).is_none());
    let mut bad = third.to_vec();
    bad[20..22].copy_from_slice(&8u16.to_le_bytes());
    inbox.start(7);
    inbox.insert(&bad[4..], 7);
    assert!(inbox.take_for(81).is_none());

    let pixel = desktop_patch::encode(7, 82, 2, &[1, 1, 0, 0, 3, 3], &raw[..4], 40).unwrap();
    assert_eq!(pixel.len(), 40);
    assert_eq!(pixel[32], 0);
    inbox.insert(&pixel[4..], 7);
    assert_eq!(&inbox.take_for(82).unwrap()[RECT_HEADER..], &raw[..4]);
}

#[test]
fn larger_scroll_strips_are_compressed_only_and_keep_the_wire_limit() {
    use crate::performance_options::MOVES;
    const BYTES: usize = 768 * 80 * 4;
    let words: [u16; 14] = [
        768, 80, 0, 48000, 65535, 65535, 0, 1, 65535, 65535, 0, 0, 65535, 65534,
    ];
    let mut raw: Vec<u8> = words.into_iter().flat_map(u16::to_le_bytes).collect();
    raw.extend([0x97, 0xb5, 0, 255].repeat(BYTES / 4));
    let mut geom = [0, 1, 1, 0, raw.len() as u16, (raw.len() >> 16) as u16];
    assert!(raw.len() > 65536 && raw.len() + RECT_HEADER <= 256 * 1024);
    assert!(desktop_patch::validate(&geom, &raw, MOVES));
    assert!(!desktop_patch::validate(&geom, &raw, 0));
    assert!(!desktop_patch::validate(
        &[768, 80, 0, 1, 65535, 65535],
        &raw[28..],
        MOVES
    ));
    let wire = desktop_patch::encode(7, 81, 1, &geom, &raw, 16_000).unwrap();
    assert_eq!(wire[32], 1);
    assert!(wire.len() <= 16_000 && wire.len() <= MAX_WIRE);
    let inbox = PatchInbox::default();
    inbox.start(7);
    inbox.insert(&wire[4..], 7);
    assert!(inbox.take_for(81).is_none());
    inbox.start_with_flags(7, MOVES);
    inbox.insert(&wire[4..], 7);
    assert_eq!(&inbox.take_for(81).unwrap()[RECT_HEADER..], raw);
    geom[3] = 1;
    assert!(!desktop_patch::validate(&geom, &raw, 255));
    geom[3] = 0;
    // Incompressible pixels cannot turn the larger scratch limit into
    // permission for larger QUIC writes, even if given an oversized limit.
    let mut state = 0x491ad71du32;
    for v in &mut raw[28..] {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        *v = state as u8;
    }
    assert!(desktop_patch::encode(7, 81, 2, &geom, &raw, usize::MAX).is_none());
    let too_large = desktop_patch::MAX_MOVE_BYTES + 4;
    raw.resize(too_large, 0);
    geom[4] = too_large as u16;
    geom[5] = (too_large >> 16) as u16;
    assert!(!desktop_patch::validate(&geom, &raw, MOVES));
}

fn sample_batch() -> ([u16; 6], Vec<u8>) {
    let rects: [u16; 12] = [32, 24, 0, 1, 5000, 9000, 32, 24, 50000, 52000, 65535, 65535];
    let mut data: Vec<_> = rects.into_iter().flat_map(u16::to_le_bytes).collect();
    data.extend([1, 13, 73, 255].repeat(32 * 24 * 2));
    ([0, 2, 0, 0, data.len() as u16, 0], data)
}

#[test]
fn desktop_batches_are_atomic_and_capability_scoped() {
    use crate::performance_options::{DETAIL, MOVES, REGIONS};
    let (mut g, data) = sample_batch();
    assert!(!desktop_patch::validate(&g, &data, 0));
    assert!(desktop_patch::validate(&g, &data, REGIONS));
    let wire = desktop_patch::encode(81, 12, 9, &g, &data, 4096).unwrap();
    let inbox = PatchInbox::default();
    inbox.start(81);
    inbox.insert(&wire[4..], 81);
    assert!(inbox.take_for(12).is_none());
    inbox.start_with_flags(81, REGIONS);
    inbox.insert(&wire[4..], 81);
    let got = inbox.take_for(12).unwrap();
    assert_eq!(&got[RECT_HEADER..], data);
    for n in [0, 1, 3, 17, u16::MAX] {
        g[1] = n;
        assert!(!desktop_patch::validate(&g, &data, REGIONS));
    }
    g[1] = 2;
    g[3] = 1;
    assert!(!desktop_patch::validate(&g, &data, REGIONS));
    assert!(!desktop_patch::validate(&g, &data, DETAIL));
    assert!(desktop_patch::validate(&g, &data, DETAIL | REGIONS));
    g[3] = 0;
    let mut invalid = data.clone();
    invalid[12..14].fill(0);
    assert!(!desktop_patch::validate(&g, &invalid, REGIONS));
    let mv: [u16; 8] = [10, 30, 110, 130, 0, 1, 100, 101];
    let raw: Vec<_> = mv.into_iter().flat_map(u16::to_le_bytes).collect();
    assert!(!desktop_patch::validate(
        &[0, 0, 1, 0, 16, 0],
        &raw,
        REGIONS
    ));
    assert!(desktop_patch::validate(&[0, 0, 1, 0, 16, 0], &raw, MOVES));
    assert!(!desktop_patch::validate(&[0, 0, 1, 0, 16, 1], &raw, MOVES));
}

#[tokio::test]
async fn lan_patch_offer_accept_relay_fallback_and_restart() {
    let host = VibeIdentity::generate("patch-host").unwrap();
    let dev = VibeIdentity::generate("patch-client").unwrap();
    let server = VibeQuicServer::bind(
        "127.0.0.1:0".parse().unwrap(),
        host.clone(),
        build_test_bootstrap(),
    )
    .unwrap();
    server.authorize_ed25519_pubkey(dev.ed25519_pubkey, PERM_ALL_DEFAULT);
    let client = VibeQuicClient::connect_pinned(server.local_addr(), &dev, host.ed25519_pubkey)
        .await
        .unwrap();
    assert_eq!(client.network_timing_us(), -1);
    let mut req = StartSessionRequest {
        app_id: 1,
        width: 1920,
        height: 1080,
        fps_x100: 6000,
        codec: CODEC_H264,
        target_max_bitrate_kbps: 50_000,
        min_floor_bitrate_kbps: 5_000,
        client_media_catalog: Some(MediaCapabilityCatalog::default_desktop_host_catalog()),
        ..Default::default()
    };
    let state = &server.state;
    req.client_media_catalog
        .as_mut()
        .unwrap()
        .video_profiles
        .retain(|p| p.codec == CODEC_H264);
    state.patch_enabled.store(true, Ordering::Release);
    assert!(!client.start_session(&req).await.unwrap().desktop_patches);
    req.client_media_catalog
        .as_mut()
        .unwrap()
        .extensions
        .push(desktop_patch::capability());
    state.patch_enabled.store(false, Ordering::Release);
    assert!(!client.start_session(&req).await.unwrap().desktop_patches);
    state.patch_enabled.store(true, Ordering::Release);
    state.performance_options.store(
        crate::performance_options::REGIONS | crate::performance_options::MOVES,
        Ordering::Release,
    );
    let no_offer = client.start_session(&req).await.unwrap();
    assert!(no_offer.desktop_patches && no_offer.performance_flags == 0);
    req.client_media_catalog.as_mut().unwrap().extensions.push(
        crate::performance_options::capability(
            crate::performance_options::REGIONS | crate::performance_options::MOVES,
        ),
    );
    assert_eq!(
        client.start_session(&req).await.unwrap().performance_flags,
        0
    );
    req.client_media_catalog
        .as_mut()
        .unwrap()
        .extensions
        .push(crate::performance_options::requests(0x28));
    let resp = client.start_session(&req).await.unwrap();
    assert!(resp.desktop_patches && resp.accepted);
    let timing = client.network_timing_us();
    assert!(
        timing >> 32 > 0,
        "expected a measured RTT after the QUIC handshake"
    );
    assert_eq!(timing as u32, u32::MAX, "no media yet, no jitter estimate");
    assert_eq!(
        resp.performance_flags,
        crate::performance_options::REGIONS | crate::performance_options::MOVES
    );
    let id = resp.session_id;
    assert_eq!(state.patch_limit(id), 0);
    tokio::time::sleep(Duration::from_millis(170)).await;
    let bytes = vec![64; 128 * 32 * 4];
    let rect = [128, 32, 120, 80, 520, 180];
    assert!(state.patch_limit(id) > 0);
    assert_eq!(state.send_patch(id, 3, &rect, &bytes, Instant::now()), 0);
    let owner = state.streaming_client().unwrap();
    let epoch = state.media_epoch.load(Ordering::Acquire);
    let deadline = Instant::now() + Duration::from_secs(1);
    assert!(state.can_finish_patch(&owner, id, epoch, deadline, 128));
    assert!(!state.can_finish_patch(&owner, id, epoch, deadline, MAX_WIRE + 1));
    assert!(!state.can_finish_patch(&owner, id, epoch, Instant::now(), 128));
    assert!(!state.can_finish_patch(&owner, id, epoch.wrapping_sub(1), deadline, 128));
    assert!(!state.can_finish_patch(&owner, id.wrapping_add(1), epoch, deadline, 128));
    let sent = state.send_patch(
        id,
        3,
        &rect,
        &bytes,
        Instant::now() + Duration::from_millis(50),
    );
    assert!(sent > 0 && sent < bytes.len());
    let payload = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if let Some(p) = client.desktop_patches.take_for(3) {
                break p;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(&payload[RECT_HEADER..], bytes);
    let (geometry, data) = sample_batch();
    let sent = state.send_patch(
        id,
        3,
        &geometry,
        &data,
        Instant::now() + Duration::from_millis(50),
    );
    assert!(sent > 0 && sent < data.len());
    let payload = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if let Some(p) = client.desktop_patches.take_for(3) {
                break p;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(&payload[RECT_HEADER..], data);
    // A move is independently decodable. It does not insert a video frame,
    // change the video format or force a different transport for the next P.
    let m: [u16; 8] = [0, 100, 65535, 65535, 0, 0, 65535, 65435];
    let raw: Vec<_> = m.into_iter().flat_map(u16::to_le_bytes).collect();
    assert!(
        state.send_patch(
            id,
            3,
            &[0, 0, 1, 0, 16, 0],
            &raw,
            Instant::now() + Duration::from_millis(50)
        ) > 0
    );
    let payload = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if let Some(p) = client.desktop_patches.take_for(3) {
                break p;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(&payload[RECT_HEADER..], raw);
    let (_, next) = server
        .send_video_frame_packetized(0, 4, 0, false, None, 0, None, &[], &[&[0x11]])
        .unwrap();
    assert!(!next.used_uni_stream);
    // Exercise both real receive paths, including timestamp extraction, before restart.
    for _ in 0..4 {
        server.send_audio_frame(3, &[0xf8, 0xff, 0xfe]).unwrap();
        tokio::time::sleep(Duration::from_millis(3)).await;
    }
    tokio::time::timeout(Duration::from_secs(1), async {
        while client.network_timing_us() as u32 == u32::MAX {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("real QUIC media must produce a jitter reading");
    state
        .relay_breaker
        .update_link_class(TransportLinkClass::PunchedP2p);
    assert_eq!(state.patch_limit(id), 0);
    assert!(!state.can_finish_patch(&owner, id, epoch, Instant::now() + Duration::from_secs(1), 128));
    state
        .relay_breaker
        .update_link_class(TransportLinkClass::MeteredRelay { ceiling_kbps: None });
    assert_eq!(state.patch_limit(id), 0);
    state
        .relay_breaker
        .update_link_class(TransportLinkClass::DirectPhysical);
    let next = client.start_session(&req).await.unwrap();
    assert_ne!(id, next.session_id);
    assert_eq!(client.network_timing_us() as u32, u32::MAX);
    assert_eq!(state.patch_limit(id), 0);
    state.performance_options.store(
        crate::performance_options::CODEC | (7 << 16),
        Ordering::Release,
    );
    let cat = req.client_media_catalog.as_mut().unwrap();
    cat.video_profiles = (1..=3).map(crate::performance_options::profile).collect();
    cat.extensions = vec![crate::performance_options::offer(
        crate::performance_options::CODEC,
        3,
    )];
    cat.extensions
        .push(crate::performance_options::requests(0x10));
    let accelerated = client.start_session(&req).await.unwrap();
    assert_eq!(accelerated.negotiated_codec, 3);
    assert_eq!(
        accelerated.performance_flags,
        crate::performance_options::CODEC
    );
    assert_eq!(
        (client.performance_plan.load(Ordering::Acquire) >> 8) & 255,
        3
    );
    assert!(!accelerated.desktop_patches);
    let rec = client
        .reconfigure_session(&crate::protocol::ReconfigureSessionRequest {
            width: 1280,
            height: 720,
            fps_x100: 6000,
            codec: 1,
            target_max_bitrate_kbps: 20000,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(rec.applied);
    assert_eq!(rec.active_codec, 3);
    use crate::performance_options as opt;
    state.performance_options.store(
        (1 << 16) | opt::CENTER | opt::PATCH_MODES,
        Ordering::Release,
    );
    let cat = req.client_media_catalog.as_mut().unwrap();
    cat.extensions = vec![
        desktop_patch::capability(),
        opt::capability(opt::CENTER | opt::PATCH_MODES),
        opt::requests((opt::CENTER | opt::PATCH_MODES) as u8),
    ];
    let centered = client.start_session(&req).await.unwrap();
    assert!(centered.accepted && !centered.desktop_patches);
    assert_eq!(centered.performance_flags, opt::CENTER);
    assert_eq!(
        centered.experiment_capabilities,
        Some(opt::CENTER | opt::PATCH_MODES)
    );
    let capabilities = (1u64 << 56) | (u64::from(opt::CENTER | opt::PATCH_MODES) << 48);
    assert_eq!(
        client.performance_plan.load(Ordering::Acquire),
        capabilities | opt::plan(opt::CENTER, 1, 1920, 1080)
    );
    let mut resize = crate::protocol::ReconfigureSessionRequest {
        width: 3200,
        height: 2136,
        fps_x100: 14400,
        target_max_bitrate_kbps: 50000,
        ..Default::default()
    };
    assert!(client.reconfigure_session(&resize).await.unwrap().applied);
    assert_eq!(
        client.performance_plan.load(Ordering::Acquire),
        capabilities | opt::plan(opt::CENTER, 1, 3200, 2136)
    );
    resize.width = 3199;
    assert!(!client.reconfigure_session(&resize).await.unwrap().applied);
    assert_eq!(
        state
            .streaming_client()
            .unwrap()
            .performance_plan
            .load(Ordering::Acquire),
        capabilities | opt::plan(opt::CENTER, 1, 3200, 2136)
    );
    client.close();
    server.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn p2p_updates_wait_for_quality_and_stop_when_the_overlay_relays() {
    use crate::congestion::KeepAliveTier;
    use crate::performance_options as opt;
    use crate::transport::{InMemoryTunnelPair, VibeHybridUdpSocket, encode_stateless_tunnel_ula};
    let host = VibeIdentity::generate("patch-host").unwrap();
    let viewer = VibeIdentity::generate("patch-client").unwrap();
    let (a, b) = InMemoryTunnelPair::new_pair(0x111, 0x222, TransportLinkClass::PunchedP2p);
    let server = VibeQuicServer::bind_with_tunnel(
        "127.0.0.1:0".parse().unwrap(),
        host.clone(),
        build_test_bootstrap(),
        Some(a.clone()),
    )
    .unwrap();
    server.authorize_ed25519_pubkey(viewer.ed25519_pubkey, PERM_ALL_DEFAULT);
    let state = &server.state;
    state.patch_enabled.store(true, Ordering::Release);
    state
        .performance_options
        .store(opt::PATCH_MODES, Ordering::Release);
    let socket =
        VibeHybridUdpSocket::bind_with_tunnel("127.0.0.1:0".parse().unwrap(), 2, Some(b)).unwrap();
    let client = VibeQuicClient::connect_with_hybrid_socket(
        socket,
        encode_stateless_tunnel_ula(0x111, 1),
        &viewer,
        host.ed25519_pubkey,
        KeepAliveTier::ActiveStream,
    )
    .await
    .unwrap();
    let mut catalog = MediaCapabilityCatalog::default_desktop_host_catalog();
    catalog.video_profiles.retain(|v| v.codec == CODEC_H264);
    catalog.extensions = vec![
        desktop_patch::capability(),
        opt::capability(opt::PATCH_MODES),
    ];
    let mut req = StartSessionRequest {
        app_id: 1,
        width: 1920,
        height: 1080,
        fps_x100: 6000,
        codec: CODEC_H264,
        target_max_bitrate_kbps: 50000,
        min_floor_bitrate_kbps: 5000,
        client_media_catalog: Some(catalog),
        ..Default::default()
    };
    let no_request = client.start_session(&req).await.unwrap();
    assert!(no_request.accepted && !no_request.desktop_patches);
    req.client_media_catalog
        .as_mut()
        .unwrap()
        .extensions
        .push(opt::requests(opt::PATCH_MODES as u8));
    let response = client.start_session(&req).await.unwrap();
    assert!(response.accepted && response.desktop_patches);
    assert_eq!(response.performance_flags, opt::PATCH_MODES);
    let id = response.session_id;
    assert_eq!(state.patch_limit(id), 0);
    tokio::time::timeout(Duration::from_secs(3), async {
        while state.patch_limit(id) == 0 {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("clean P2P link never admitted a patch");
    let data = vec![93; 32 * 16 * 4];
    let rect = [32, 16, 0, 0, 512, 256];
    let deadline = || Instant::now() + Duration::from_millis(100);
    assert!(state.send_patch(id, 4, &rect, &data, deadline()) > 0);
    let update = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if let Some(p) = client.desktop_patches.take_for(4) {
                break p;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(&update[RECT_HEADER..], data);
    let owner = state.streaming_client().unwrap();
    let epoch = state.media_epoch.load(Ordering::Acquire);
    assert!(state.can_finish_patch(&owner, id, epoch, deadline(), data.len()));
    // Route can change before the periodic coarse route-cost poll.
    a.set_link_profile(
        TransportLinkClass::MeteredRelay { ceiling_kbps: None },
        None,
    );
    // Keeping the format negotiated for a future upgrade is not permission
    // to send or finish an in-flight update over this relay.
    assert!(crate::server_patch::negotiate(
        state, &owner.conn, req.client_media_catalog.as_ref(), opt::PATCH_MODES
    ));
    assert!(!state.can_finish_patch(&owner, id, epoch, deadline(), data.len()));
    assert_eq!(state.patch_limit(id), 0);
    assert_eq!(state.send_patch(id, 4, &rect, &data, deadline()), 0);
    a.set_link_profile(TransportLinkClass::PunchedP2p, None);
    assert_eq!(state.patch_limit(id), 0);
    tokio::time::timeout(Duration::from_secs(3), async {
        while state.patch_limit(id) == 0 {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("P2P did not recover after leaving the relay");
    assert_eq!(
        state
            .streaming_client()
            .unwrap()
            .media_session_id
            .load(Ordering::Acquire),
        id
    );
    state.path_generation.fetch_add(1, Ordering::AcqRel);
    assert_eq!(state.patch_limit(id), 0);
    server.shutdown();
}
