use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use crate::crypto_pair::VibeIdentity;
use crate::display_scale::{ScaleResponse, VibeDisplayScaleInfo, vibe_server_pump_display_scale};
use crate::endpoint::{VibeQuicClient, VibeQuicServer};
use crate::media_caps::CODEC_H264;
use crate::protocol::{PERM_ALL_DEFAULT, PERM_LAUNCH, StartSessionRequest};
use crate::tests::build_test_bootstrap;

#[derive(Default)]
struct Monitor {
    current: u32,
    writes: u32,
}

unsafe extern "C" fn scale(
    context: *mut c_void,
    wanted: i32,
    output: u32,
    reply: *mut VibeDisplayScaleInfo,
) -> i32 {
    let panel = unsafe { &mut *context.cast::<Monitor>() };
    let mut applied = wanted == 0;
    if output == 42 && matches!(wanted, -1 | 100 | 125 | 150 | 175 | 200) {
        panel.current = if wanted < 0 { 150 } else { wanted as u32 };
        panel.writes += 1;
        applied = true;
    }
    unsafe {
        *reply = VibeDisplayScaleInfo {
            current: panel.current,
            original: 150,
            maximum: 200,
            output: 42,
            virtual_display: 1,
            width: 2560,
            height: 1600,
        };
    }
    applied as i32
}

#[test]
fn display_size_unavailable_clears_the_callers_buffer() {
    let mut desktop = [1920u32, 1080];
    unsafe {
        assert_eq!(crate::ffi::vibe_client_display_scale(0, 0, 0, desktop.as_mut_ptr()), 0);
        assert_eq!(crate::ffi::vibe_client_display_scale(0, 0, 0, std::ptr::null_mut()), 0);
    }
    assert_eq!(desktop, [0, 0]);
}

#[tokio::test]
async fn display_scale_only_the_live_owner_can_change_a_matching_monitor() {
    let host = VibeIdentity::generate("dpi-host").unwrap();
    let device = VibeIdentity::generate("dpi-controller").unwrap();
    let server = Arc::new(
        VibeQuicServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            host.clone(),
            build_test_bootstrap(),
        )
        .unwrap(),
    );
    let handle = crate::NEXT_HANDLE_ID.fetch_add(1, Ordering::Relaxed);
    crate::SERVERS.insert(handle, server.clone());
    server.authorize_ed25519_pubkey(device.ed25519_pubkey, PERM_ALL_DEFAULT);
    let client = VibeQuicClient::connect_pinned(server.local_addr(), &device, host.ed25519_pubkey)
        .await
        .unwrap();
    client.fetch_bootstrap("").await.unwrap();
    assert_eq!(client.display_scale(0, 0).await.unwrap().pack(), 0);
    assert!(client.display_scale(200, 0).await.is_err());
    let req = StartSessionRequest {
        app_id: 1,
        width: 1280,
        height: 720,
        fps_x100: 6000,
        target_max_bitrate_kbps: 12000,
        codec: CODEC_H264,
        ..Default::default()
    };
    let session = client.start_session(&req).await.unwrap().session_id;
    assert_ne!(session, 0);
    let mut monitor = Monitor {
        current: 150,
        writes: 0,
    };
    for (wanted, token, applied, current) in [
        (0, 0, true, 150),
        (175, 42, true, 175),
        (200, 43, false, 175),
        (225, 42, false, 175),
        (-1, 42, true, 150),
    ] {
        let ask = client.display_scale(wanted, token);
        tokio::pin!(ask);
        let response = loop {
            tokio::select! {
                result = &mut ask => break result.unwrap(),
                _ = tokio::time::sleep(Duration::from_millis(3)) => {
                    let ctx = (&mut monitor as *mut Monitor).cast::<c_void>();
                    unsafe {
                        assert_eq!(vibe_server_pump_display_scale(handle,session+1,ctx,Some(scale)),0);
                        vibe_server_pump_display_scale(handle,session,ctx,Some(scale));
                    }
                }
            }
        };
        assert_eq!(response.applied, applied);
        assert_eq!(response.current, current);
        assert_eq!(response.output, 42);
        // The stream is 1280x720, the captured desktop is not.
        assert_eq!(response.desktop_size(), [2560, 1600]);
        let mut invalid = response.clone();
        for (w, h) in [(0, 0), (1280, 0), (0, 720), (65536, 1600), (3840, u32::MAX)] {
            invalid.width = w;
            invalid.height = h;
            assert_eq!(invalid.desktop_size(), [0, 0]);
            assert_eq!(invalid.pack(), response.pack());
        }
        assert_eq!(response.pack() >> 32, 42);
        assert_eq!((response.pack() >> 10) & 1023, 150);
        assert_eq!((response.pack() >> 20) & 1023, 200);
        assert_eq!((response.pack() >> 30) & 1, 1);
        assert_eq!((response.pack() >> 31) & 1, applied as u64);
        assert_eq!(response.pack() & 1023, current as u64);
    }
    assert_eq!(monitor.writes, 2);
    server.authorize_ed25519_pubkey(device.ed25519_pubkey, PERM_LAUNCH);
    assert_eq!(
        client.display_scale(200, 42).await.unwrap(),
        ScaleResponse::default()
    );
    assert_eq!(
        crate::ffi::vibe_server_active_media_session_id(handle),
        session
    );
    client.send_graceful_teardown().await.unwrap();
    crate::SERVERS.remove(&handle);
}
