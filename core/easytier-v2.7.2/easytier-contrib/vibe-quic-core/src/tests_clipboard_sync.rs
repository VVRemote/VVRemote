use crate::clipboard_sync::{ClipboardIo, MAX_TEXT_BYTES};
use crate::controller_route::ControllerRoute;
use crate::crypto_pair::VibeIdentity;
use crate::endpoint::{VibeQuicClient, VibeQuicServer};
use crate::protocol::{PERM_ALL_DEFAULT, PERM_CLIPBOARD, StartSessionRequest};
use crate::tests::build_test_bootstrap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;
use tokio::time::timeout;

#[derive(Default)]
struct Local {
    value: Mutex<String>,
    reads: AtomicUsize,
    writes: AtomicUsize,
}
impl ClipboardIo for Local {
    fn read(&self, _automatic: bool) -> Option<String> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        Some(self.value.lock().unwrap().clone())
    }
    fn write(&self, text: &str) -> bool {
        if text == "reject" {
            return false;
        }
        self.writes.fetch_add(1, Ordering::SeqCst);
        *self.value.lock().unwrap() = text.to_string();
        true
    }
}

#[tokio::test]
async fn clipboard_is_event_driven_authorized_and_cancellable() {
    let host = VibeIdentity::generate("test-host").unwrap();
    let viewer = VibeIdentity::generate("test-viewer").unwrap();
    let server = VibeQuicServer::bind(
        "127.0.0.1:0".parse().unwrap(),
        host.clone(),
        build_test_bootstrap(),
    )
    .unwrap();
    let io = Arc::new(Local::default());
    server.set_clipboard_io(Some(io.clone()));
    let allow = |permissions| server.authorize_ed25519_pubkey(viewer.ed25519_pubkey, permissions);
    allow(PERM_ALL_DEFAULT);
    let client = VibeQuicClient::connect_pinned(server.local_addr(), &viewer, host.ed25519_pubkey)
        .await
        .unwrap();
    client.fetch_bootstrap("").await.unwrap();
    assert!(client.start_clipboard_feed().await.is_err());
    assert!(client.write_clipboard_text("no launch").await.is_err());
    let session = client
        .start_session(&StartSessionRequest {
            app_id: 1,
            width: 1280,
            height: 720,
            fps_x100: 6000,
            codec: crate::media_caps::CODEC_H264,
            target_max_bitrate_kbps: 12000,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(session.accepted);
    assert!(!server.clipboard_changed());
    client.start_clipboard_feed().await.unwrap();
    assert_eq!(io.reads.load(Ordering::SeqCst), 0);
    assert!(
        timeout(Duration::from_millis(60), client.next_clipboard_text())
            .await
            .is_err()
    );
    assert_eq!(io.reads.load(Ordering::SeqCst), 0);
    assert!(client.write_clipboard_text("reject").await.is_err());
    for invalid in ["", "a\0b", &"x".repeat(MAX_TEXT_BYTES + 1)] {
        assert!(client.write_clipboard_text(invalid).await.is_err());
    }
    let text = "剪贴板🚀\nVVRemote";
    client.write_clipboard_text(text).await.unwrap();
    assert_eq!(io.writes.load(Ordering::SeqCst), 1);
    assert_eq!(client.read_clipboard_text().await.unwrap(), text);
    *io.value.lock().unwrap() = "changed".into();
    assert!(server.clipboard_changed());
    assert_eq!(
        timeout(Duration::from_secs(1), client.next_clipboard_text())
            .await
            .unwrap()
            .unwrap(),
        "changed"
    );
    let wait = async {
        tokio::time::sleep(Duration::from_millis(25)).await;
        client.stop_clipboard_feed();
    };
    let (end, _) = timeout(Duration::from_secs(1), async {
        tokio::join!(client.next_clipboard_text(), wait)
    })
    .await
    .unwrap();
    assert!(end.is_err());
    client.start_clipboard_feed().await.unwrap();
    allow(PERM_ALL_DEFAULT & !PERM_CLIPBOARD);
    let reads = io.reads.load(Ordering::SeqCst);
    assert!(!server.clipboard_changed());
    assert!(client.read_clipboard_text().await.is_err());
    assert!(client.write_clipboard_text("private").await.is_err());
    assert_eq!(io.reads.load(Ordering::SeqCst), reads);
    assert_eq!(io.writes.load(Ordering::SeqCst), 1);
    let (_, result) = timeout(Duration::from_secs(1), async {
        tokio::join!(
            client.send_graceful_teardown(),
            client.next_clipboard_text()
        )
    })
    .await
    .unwrap();
    assert!(result.is_err());
}

#[tokio::test]
async fn workbench_transfers_are_acknowledged_and_do_not_take_over_the_stream() {
    let host = VibeIdentity::generate("test-host").unwrap();
    let owner = VibeIdentity::generate("owner").unwrap();
    let tools = VibeIdentity::generate("tools").unwrap();
    let server = VibeQuicServer::bind(
        "127.0.0.1:0".parse().unwrap(),
        host.clone(),
        build_test_bootstrap(),
    )
    .unwrap();
    let io = Arc::new(Local::default());
    server.set_clipboard_io(Some(io.clone()));
    server.authorize_ed25519_pubkey(owner.ed25519_pubkey, PERM_ALL_DEFAULT);
    let client = VibeQuicClient::connect_pinned(server.local_addr(), &owner, host.ed25519_pubkey)
        .await
        .unwrap();
    client.fetch_bootstrap("").await.unwrap();
    let active = || {
        server
            .state
            .active_connection
            .read()
            .unwrap()
            .as_ref()
            .unwrap()
            .conn
            .stable_id()
    };
    let original = active();
    let transfer = |text| {
        VibeQuicClient::transfer_clipboard_once(
            server.local_addr(),
            &tools,
            host.ed25519_pubkey,
            ControllerRoute::System,
            text,
        )
    };
    assert!(transfer(Some("not allowed")).await.is_err());
    server.authorize_ed25519_pubkey(tools.ed25519_pubkey, PERM_CLIPBOARD);
    assert!(transfer(Some("from tools")).await.unwrap().is_none());
    assert_eq!(transfer(None).await.unwrap().as_deref(), Some("from tools"));
    assert_eq!(active(), original);
    assert_eq!(io.writes.load(Ordering::SeqCst), 1);
    client.send_graceful_teardown().await.unwrap();
}

#[test]
fn standalone_clipboard_ffi_checks_permissions_and_returns_owned_utf8() {
    use crate::{vibe_clipboard_transfer_once, vibe_free_string, vibe_identity_destroy};
    use std::ffi::{CStr, CString};
    use std::ptr::{null, null_mut};

    let host = VibeIdentity::generate("loopback").unwrap();
    let server = crate::ffi_block_on(async {
        VibeQuicServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            host.clone(),
            build_test_bootstrap(),
        )
        .unwrap()
    });
    let io = Arc::new(Local::default());
    server.set_clipboard_io(Some(io.clone()));
    let address = CString::new(server.local_addr().to_string()).unwrap();
    let key = CString::new(host.ed25519_pubkey_hex()).unwrap();
    let viewer = unsafe { crate::vibe_identity_generate(c"viewer".as_ptr(), null_mut()) };
    let peer = crate::IDENTITIES.get(&viewer).unwrap().ed25519_pubkey;
    let transfer = |text, output| unsafe {
        vibe_clipboard_transfer_once(address.as_ptr(), viewer, key.as_ptr(), text, output)
    };
    let mut output = null_mut();
    let data = c"跨端 sync";
    assert_eq!(transfer(data.as_ptr(), &mut output), -2);
    assert!(output.is_null());
    server.authorize_ed25519_pubkey(peer, PERM_CLIPBOARD);
    assert_eq!(transfer(c"".as_ptr(), &mut output), -2);
    assert_eq!(transfer(data.as_ptr(), &mut output), 0);
    assert!(output.is_null());
    assert_eq!(transfer(null(), &mut output), 0);
    assert!(!output.is_null());
    assert_eq!(unsafe { CStr::from_ptr(output) }, data);
    vibe_free_string(output);
    server.authorize_ed25519_pubkey(peer, PERM_ALL_DEFAULT & !PERM_CLIPBOARD);
    assert_eq!(transfer(null(), &mut output), -2);
    assert!(output.is_null());
    assert_eq!(io.writes.load(Ordering::SeqCst), 1);
    assert_eq!(io.reads.load(Ordering::SeqCst), 1);
    vibe_identity_destroy(viewer);
}
