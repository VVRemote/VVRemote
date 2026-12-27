use crate::crypto_pair::VibeIdentity;
use crate::endpoint::{VibeQuicClient, VibeQuicServer};
use crate::ffi::{
    vibe_server_display_mode, vibe_server_enable_host_actions, vibe_server_pump_host_action,
};
use crate::media_caps::CODEC_H264;
use crate::protocol::{
    PERM_ALL_DEFAULT, PERM_LAUNCH, PERM_PRESENCE, ReconfigureSessionRequest, StartSessionRequest,
};
use crate::tests::build_test_bootstrap;
use std::ffi::{CStr, c_char, c_void};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

#[derive(Default)]
struct Host {
    calls: Vec<(u32, String, [u32; 3])>,
    accept: bool,
}

unsafe extern "C" fn apply(
    ctx: *mut c_void,
    app_id: u32,
    id: *const c_char,
    w: u32,
    h: u32,
    fps: u32,
) -> i32 {
    let host = unsafe { &mut *ctx.cast::<Host>() };
    let uuid = unsafe { CStr::from_ptr(id) }.to_string_lossy().into_owned();
    host.calls.push((app_id, uuid, [w, h, fps]));
    i32::from(host.accept)
}

async fn pumped<F: Future>(handle: u64, host: &mut Host, call: F) -> F::Output {
    tokio::pin!(call);
    loop {
        tokio::select! {
            result = &mut call => return result,
            _ = tokio::time::sleep(Duration::from_millis(3)) => {
                unsafe {
                    vibe_server_pump_host_action(handle, (host as *mut Host).cast(), Some(apply));
                }
            }
        }
    }
}

#[tokio::test]
async fn native_actions_require_permissions_and_host_confirmation() {
    let identity = VibeIdentity::generate("host").unwrap();
    let viewer = VibeIdentity::generate("viewer").unwrap();
    let mut catalog = build_test_bootstrap();
    catalog.capabilities.virtual_display_capable = false;
    catalog.apps[0].app_uuid = "desktop-main".into();
    let server = Arc::new(
        VibeQuicServer::bind("127.0.0.1:0".parse().unwrap(), identity.clone(), catalog).unwrap(),
    );
    let handle = crate::NEXT_HANDLE_ID.fetch_add(1, Ordering::Relaxed);
    crate::SERVERS.insert(handle, server.clone());
    assert_eq!(vibe_server_enable_host_actions(handle), 0);
    server.authorize_ed25519_pubkey(viewer.ed25519_pubkey, PERM_ALL_DEFAULT);
    let client =
        VibeQuicClient::connect_pinned(server.local_addr(), &viewer, identity.ed25519_pubkey)
            .await
            .unwrap();
    client.fetch_bootstrap("").await.unwrap();
    let mut host = Host::default();
    let mut req = StartSessionRequest {
        app_id: 99,
        width: 1280,
        height: 720,
        fps_x100: 6000,
        codec: CODEC_H264,
        target_max_bitrate_kbps: 12000,
        ..Default::default()
    };
    assert!(
        !pumped(handle, &mut host, client.start_session(&req))
            .await
            .unwrap()
            .accepted
    );
    req.app_id = 2;
    req.host_dpi_scale_percent = 150;
    assert!(
        !pumped(handle, &mut host, client.start_session(&req))
            .await
            .unwrap()
            .accepted
    );
    req.host_dpi_scale_percent = 0;
    server.authorize_ed25519_pubkey(viewer.ed25519_pubkey, PERM_PRESENCE);
    assert!(
        !pumped(handle, &mut host, client.start_session(&req))
            .await
            .unwrap()
            .accepted
    );
    req.adjust_physical_display = true;
    server.authorize_ed25519_pubkey(viewer.ed25519_pubkey, PERM_LAUNCH);
    assert!(
        !pumped(handle, &mut host, client.start_session(&req))
            .await
            .unwrap()
            .accepted
    );
    assert!(host.calls.is_empty());
    server.authorize_ed25519_pubkey(viewer.ed25519_pubkey, PERM_ALL_DEFAULT);
    assert!(
        !pumped(handle, &mut host, client.start_session(&req))
            .await
            .unwrap()
            .accepted
    );
    assert_eq!(host.calls, vec![(2, "app-2".into(), [1280, 720, 6000])]);
    assert!(server.state.streaming_client().is_none());

    host.accept = true;
    let started = pumped(handle, &mut host, client.start_session(&req))
        .await
        .unwrap();
    assert!(started.accepted);
    assert_eq!(vibe_server_display_mode(handle, started.session_id), 3);
    assert_eq!(host.calls.len(), 2);
    let retry = pumped(handle, &mut host, client.start_session(&req))
        .await
        .unwrap();
    assert!(retry.accepted);
    assert_eq!(
        host.calls.last().unwrap().0,
        0,
        "do not relaunch the app on retry"
    );

    let resize = ReconfigureSessionRequest {
        width: 1920,
        height: 1080,
        ..Default::default()
    };
    host.accept = false;
    assert!(
        !pumped(handle, &mut host, client.reconfigure_session(&resize))
            .await
            .unwrap()
            .applied
    );
    assert_eq!(
        host.calls.last().unwrap(),
        &(0, String::new(), [1920, 1080, 6000])
    );
    assert_eq!(server.state.bootstrap.read().unwrap().active_width, 1280);
    host.accept = true;
    assert!(
        pumped(handle, &mut host, client.reconfigure_session(&resize))
            .await
            .unwrap()
            .applied
    );
    assert_eq!(server.state.bootstrap.read().unwrap().active_width, 1920);
    let calls = host.calls.len();
    req.app_id = 1;
    req.adjust_physical_display = false;
    assert!(
        pumped(handle, &mut host, client.start_session(&req))
            .await
            .unwrap()
            .accepted
    );
    assert_eq!(host.calls.len(), calls);
    // A rejected mode must never be presented as an authorization failure.
    host.accept = false;
    req.adjust_physical_display = true;
    let refused = pumped(handle, &mut host, client.start_session(&req))
        .await
        .unwrap();
    assert!(!refused.accepted);
    assert_eq!(refused.error_message, crate::host_actions::MODE_UNSUPPORTED);
    assert_eq!(host.calls.last().unwrap().0, 0);
    server.shutdown();
    crate::SERVERS.remove(&handle);
}
