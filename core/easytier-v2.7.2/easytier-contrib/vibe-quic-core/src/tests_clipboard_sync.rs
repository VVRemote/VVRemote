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

#[derive(Default)]
struct BinaryLocal {
    payload: Mutex<Option<crate::clipboard_sync::ClipboardPayload>>,
    reads: AtomicUsize,
    writes: AtomicUsize,
}

impl ClipboardIo for BinaryLocal {
    fn read_payload(&self, _automatic: bool) -> Option<crate::clipboard_sync::ClipboardPayload> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.payload.lock().unwrap().clone()
    }

    fn write_payload(&self, payload: &crate::clipboard_sync::ClipboardPayload) -> bool {
        self.writes.fetch_add(1, Ordering::SeqCst);
        *self.payload.lock().unwrap() = Some(payload.clone());
        true
    }
}

fn synthetic_png(size: usize) -> Vec<u8> {
    assert!(size >= 8);
    let mut data = vec![0u8; size];
    data[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    for (i, byte) in data.iter_mut().enumerate().skip(8) {
        *byte = ((i * 31 + 17) & 0xff) as u8;
    }
    data
}

#[test]
fn chunking_and_validation_boundaries() {
    use crate::clipboard_sync::{
        CLIPBOARD_CHUNK_BYTES, ClipboardPayload, MAX_IMAGE_PNG_BYTES, MAX_TEXT_BYTES,
        encode_payload_chunks,
    };

    // UTF-8 text up to 256 KiB stays single-chunk for backward compatibility.
    let big_text = ClipboardPayload::text("a".repeat(MAX_TEXT_BYTES));
    let text_chunks = encode_payload_chunks(&big_text, 7).unwrap();
    assert_eq!(text_chunks.len(), 1);
    assert_eq!(text_chunks[0].chunk_offset, 0);
    assert_eq!(text_chunks[0].total_bytes as usize, MAX_TEXT_BYTES);

    // 8 MiB exact boundary PNG is accepted and split into 128 x 64 KiB chunks.
    let max_png = ClipboardPayload::png(synthetic_png(MAX_IMAGE_PNG_BYTES));
    let png_chunks = encode_payload_chunks(&max_png, 9).unwrap();
    assert_eq!(png_chunks.len(), MAX_IMAGE_PNG_BYTES / CLIPBOARD_CHUNK_BYTES);
    for (i, chunk) in png_chunks.iter().enumerate() {
        assert_eq!(chunk.sequence, 9);
        assert_eq!(chunk.chunk_offset as usize, i * CLIPBOARD_CHUNK_BYTES);
        assert_eq!(chunk.data.len(), CLIPBOARD_CHUNK_BYTES);
        assert_eq!(chunk.total_bytes as usize, MAX_IMAGE_PNG_BYTES);
        assert_eq!(chunk.sha256, png_chunks[0].sha256);
    }

    // 8 MiB + 1 byte PNG is rejected.
    let oversized_png = ClipboardPayload::png(synthetic_png(MAX_IMAGE_PNG_BYTES + 1));
    assert!(encode_payload_chunks(&oversized_png, 10).is_err());

    // Non-PNG bytes with image/png MIME are rejected.
    let bogus_png = ClipboardPayload::png(vec![0x00; 64]);
    assert!(encode_payload_chunks(&bogus_png, 11).is_err());

    // Unsupported MIME type is rejected.
    let bad_mime = ClipboardPayload {
        mime_type: "text/uri-list".into(),
        data: b"file:///tmp/a.png\r\n".to_vec(),
    };
    assert!(encode_payload_chunks(&bad_mime, 12).is_err());
}

#[tokio::test]
async fn chunked_png_sync_live_feed_boundary_and_oneshot() {
    use crate::clipboard_sync::{ClipboardPayload, MAX_IMAGE_PNG_BYTES};

    let host = VibeIdentity::generate("png-host").unwrap();
    let viewer = VibeIdentity::generate("png-viewer").unwrap();
    let server = VibeQuicServer::bind(
        "127.0.0.1:0".parse().unwrap(),
        host.clone(),
        build_test_bootstrap(),
    )
    .unwrap();
    let io = Arc::new(BinaryLocal::default());
    server.set_clipboard_io(Some(io.clone()));
    server.authorize_ed25519_pubkey(viewer.ed25519_pubkey, PERM_ALL_DEFAULT);

    let client = VibeQuicClient::connect_pinned(server.local_addr(), &viewer, host.ed25519_pubkey)
        .await
        .unwrap();
    client.fetch_bootstrap("").await.unwrap();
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

    // Subscribe to live clipboard feed.
    client.start_clipboard_feed().await.unwrap();

    // 1. Live write & read of a multi-chunk 512 KiB + 137 byte PNG.
    let sample = ClipboardPayload::png(synthetic_png(512 * 1024 + 137));
    client.write_clipboard_payload(&sample).await.unwrap();
    assert_eq!(io.writes.load(Ordering::SeqCst), 1);
    let read_back = client.read_clipboard_payload().await.unwrap();
    assert_eq!(read_back, sample);

    // 2. Host clipboard_changed broadcasts Arc<ClipboardPayload> and streams 1 MiB PNG chunks cleanly.
    let pushed = ClipboardPayload::png(synthetic_png(1024 * 1024 + 33));
    *io.payload.lock().unwrap() = Some(pushed.clone());
    assert!(server.clipboard_changed());
    let received = timeout(Duration::from_secs(5), client.next_clipboard_payload())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(received, pushed);

    // 3. Exact 8 MiB PNG boundary write and read succeeds; 8 MiB + 1 byte is rejected.
    let exact_8m = ClipboardPayload::png(synthetic_png(MAX_IMAGE_PNG_BYTES));
    client.write_clipboard_payload(&exact_8m).await.unwrap();
    assert_eq!(client.read_clipboard_payload().await.unwrap(), exact_8m);

    let too_big = ClipboardPayload::png(synthetic_png(MAX_IMAGE_PNG_BYTES + 1));
    assert!(client.write_clipboard_payload(&too_big).await.is_err());

    // 4. One-shot ALPN_VIBE_CLIPBOARD transfer supports chunked PNG.
    let tools = VibeIdentity::generate("png-tools").unwrap();
    server.authorize_ed25519_pubkey(tools.ed25519_pubkey, PERM_CLIPBOARD);
    let oneshot_png = ClipboardPayload::png(synthetic_png(300 * 1024 + 5));
    assert!(
        VibeQuicClient::transfer_clipboard_payload_once(
            server.local_addr(),
            &tools,
            host.ed25519_pubkey,
            ControllerRoute::System,
            Some(&oneshot_png),
        )
        .await
        .unwrap()
        .is_none()
    );
    let pulled = VibeQuicClient::transfer_clipboard_payload_once(
        server.local_addr(),
        &tools,
        host.ed25519_pubkey,
        ControllerRoute::System,
        None,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(pulled, oneshot_png);

    client.send_graceful_teardown().await.unwrap();
}

#[tokio::test]
async fn malformed_chunks_sha256_mismatch_and_midstream_revocation_are_rejected() {
    use crate::channels::{
        CHANNEL_CLIPBOARD, ClipboardMessage, EXT_FRAME_CLIPBOARD, recv_extension_message_raw,
        send_extension_message, write_channel_open_header,
    };
    use crate::clipboard_sync::{ClipboardPayload, encode_payload_chunks};
    use prost::Message;

    let host = VibeIdentity::generate("sec-host").unwrap();
    let viewer = VibeIdentity::generate("sec-viewer").unwrap();
    let server = VibeQuicServer::bind(
        "127.0.0.1:0".parse().unwrap(),
        host.clone(),
        build_test_bootstrap(),
    )
    .unwrap();
    let io = Arc::new(BinaryLocal::default());
    server.set_clipboard_io(Some(io.clone()));
    let allow = |perms| server.authorize_ed25519_pubkey(viewer.ed25519_pubkey, perms);
    allow(PERM_ALL_DEFAULT);

    let client = VibeQuicClient::connect_pinned(server.local_addr(), &viewer, host.ed25519_pubkey)
        .await
        .unwrap();
    client.fetch_bootstrap("").await.unwrap();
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

    let sample = ClipboardPayload::png(synthetic_png(200 * 1024));
    let base_chunks = encode_payload_chunks(&sample, 1).unwrap();
    assert!(base_chunks.len() >= 3);

    // Helper to send raw ClipboardMessage chunks and read the server's reply action.
    let send_raw_chunks = |chunks: Vec<ClipboardMessage>| {
        let conn = client.connection.clone();
        async move {
            let (mut tx, mut rx) = conn.open_bi().await.unwrap();
            write_channel_open_header(&mut tx, CHANNEL_CLIPBOARD, 0)
                .await
                .unwrap();
            for chunk in &chunks {
                send_extension_message(&mut tx, EXT_FRAME_CLIPBOARD, chunk)
                    .await
                    .unwrap();
            }
            let _ = tx.finish();
            let (ty, bytes) = recv_extension_message_raw(&mut rx).await.unwrap();
            assert_eq!(ty, EXT_FRAME_CLIPBOARD);
            ClipboardMessage::decode(bytes).unwrap().action
        }
    };

    // 1. Out-of-order chunk_offset (swap chunks 1 and 2) -> DECLINED (5).
    let mut swapped = base_chunks.clone();
    swapped.swap(1, 2);
    assert_eq!(send_raw_chunks(swapped).await, 5);
    assert_eq!(io.writes.load(Ordering::SeqCst), 0);

    // 2. SHA-256 mismatch (corrupt 1 byte of last chunk data) -> DECLINED (5).
    let mut bad_hash = base_chunks.clone();
    bad_hash.last_mut().unwrap().data[0] ^= 0xff;
    assert_eq!(send_raw_chunks(bad_hash).await, 5);
    assert_eq!(io.writes.load(Ordering::SeqCst), 0);

    // 3. PERM_CLIPBOARD revoked mid-stream between chunk 0 and chunk 1 -> DECLINED (5).
    {
        let (mut tx, mut rx) = client.connection.open_bi().await.unwrap();
        write_channel_open_header(&mut tx, CHANNEL_CLIPBOARD, 0)
            .await
            .unwrap();
        send_extension_message(&mut tx, EXT_FRAME_CLIPBOARD, &base_chunks[0])
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
        allow(PERM_ALL_DEFAULT & !PERM_CLIPBOARD);
        for chunk in &base_chunks[1..] {
            let _ = send_extension_message(&mut tx, EXT_FRAME_CLIPBOARD, chunk).await;
        }
        let _ = tx.finish();
        let (ty, bytes) = recv_extension_message_raw(&mut rx).await.unwrap();
        assert_eq!(ty, EXT_FRAME_CLIPBOARD);
        assert_eq!(ClipboardMessage::decode(bytes).unwrap().action, 5);
        assert_eq!(io.writes.load(Ordering::SeqCst), 0);
    }

    client.send_graceful_teardown().await.unwrap();
}

#[test]
fn ffi_payload_roundtrip_text_and_4mib_png() {
    use crate::clipboard_sync::{MIME_IMAGE_PNG, MIME_TEXT_UTF8};
    use crate::ffi_clipboard::{
        VibeClipboardPayload, vibe_client_clipboard_subscribe,
        vibe_client_receive_clipboard_payload, vibe_free_clipboard_payload,
        vibe_server_bind_clipboard_payload_io, vibe_server_clipboard_changed,
    };
    use crate::ffi_desktop_ext::vibe_client_send_clipboard_payload;
    use crate::{CLIENTS, NEXT_HANDLE_ID, SERVERS, VIBE_RUNTIME};
    use std::ffi::{CStr, CString, c_char};
    use std::sync::OnceLock;

    static HOST_STORE: OnceLock<Mutex<Option<(String, Vec<u8>)>>> = OnceLock::new();
    let store = HOST_STORE.get_or_init(|| Mutex::new(None));
    *store.lock().unwrap() = None;

    unsafe extern "C" fn host_read(
        mime_buf: *mut c_char,
        mime_cap: usize,
        data_buf: *mut u8,
        data_cap: usize,
        _automatic: i32,
    ) -> isize {
        let guard = HOST_STORE.get().unwrap().lock().unwrap();
        let Some((mime, data)) = guard.as_ref() else {
            return -1;
        };
        if mime.len() + 1 > mime_cap || data.len() > data_cap {
            return -1;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(mime.as_ptr(), mime_buf as *mut u8, mime.len());
            *mime_buf.add(mime.len()) = 0;
            std::ptr::copy_nonoverlapping(data.as_ptr(), data_buf, data.len());
        }
        data.len() as isize
    }

    unsafe extern "C" fn host_write(
        mime_type: *const c_char,
        data: *const u8,
        len: usize,
    ) -> i32 {
        let Ok(mime) = unsafe { CStr::from_ptr(mime_type) }.to_str() else {
            return 0;
        };
        let bytes = unsafe { std::slice::from_raw_parts(data, len) }.to_vec();
        *HOST_STORE.get().unwrap().lock().unwrap() = Some((mime.to_string(), bytes));
        1
    }

    let (server_h, client_h) = VIBE_RUNTIME.block_on(async {
        let host = VibeIdentity::generate("ffi-clip-host").unwrap();
        let viewer = VibeIdentity::generate("ffi-clip-viewer").unwrap();
        let server = Arc::new(
            VibeQuicServer::bind(
                "127.0.0.1:0".parse().unwrap(),
                host.clone(),
                build_test_bootstrap(),
            )
            .unwrap(),
        );
        server.authorize_ed25519_pubkey(viewer.ed25519_pubkey, PERM_ALL_DEFAULT);
        let client = Arc::new(
            VibeQuicClient::connect_pinned(server.local_addr(), &viewer, host.ed25519_pubkey)
                .await
                .unwrap(),
        );
        client.fetch_bootstrap("").await.unwrap();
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
        let sh = NEXT_HANDLE_ID.fetch_add(1, Ordering::Relaxed);
        let ch = NEXT_HANDLE_ID.fetch_add(1, Ordering::Relaxed);
        SERVERS.insert(sh, server);
        CLIENTS.insert(ch, client);
        (sh, ch)
    });

    assert_eq!(
        unsafe {
            vibe_server_bind_clipboard_payload_io(server_h, Some(host_read), Some(host_write))
        },
        0
    );
    assert_eq!(vibe_client_clipboard_subscribe(client_h, 1), 0);

    // 1. Client -> Host 4 MiB PNG via vibe_client_send_clipboard_payload, then Host -> Client pull.
    let png_4m = synthetic_png(4 * 1024 * 1024 + 55);
    let mime_png = CString::new(MIME_IMAGE_PNG).unwrap();
    assert_eq!(
        unsafe {
            vibe_client_send_clipboard_payload(
                client_h,
                mime_png.as_ptr(),
                png_4m.as_ptr(),
                png_4m.len(),
            )
        },
        0
    );
    let mut got = VibeClipboardPayload {
        mime_type: std::ptr::null_mut(),
        data: std::ptr::null_mut(),
        len: 0,
    };
    assert_eq!(
        unsafe { vibe_client_receive_clipboard_payload(client_h, 0, &mut got) },
        0
    );
    assert_eq!(
        unsafe { CStr::from_ptr(got.mime_type) }.to_str().unwrap(),
        MIME_IMAGE_PNG
    );
    assert_eq!(
        unsafe { std::slice::from_raw_parts(got.data, got.len) },
        png_4m.as_slice()
    );
    unsafe { vibe_free_clipboard_payload(&mut got) };
    assert!(got.mime_type.is_null() && got.data.is_null() && got.len == 0);

    // 2. Host -> Client push (event-driven subscription) of 4 MiB PNG via vibe_server_clipboard_changed.
    let pushed_png = synthetic_png(4 * 1024 * 1024 + 99);
    *store.lock().unwrap() = Some((MIME_IMAGE_PNG.to_string(), pushed_png.clone()));
    assert_eq!(vibe_server_clipboard_changed(server_h), 1);
    assert_eq!(
        unsafe { vibe_client_receive_clipboard_payload(client_h, 1, &mut got) },
        0
    );
    assert_eq!(
        unsafe { CStr::from_ptr(got.mime_type) }.to_str().unwrap(),
        MIME_IMAGE_PNG
    );
    assert_eq!(
        unsafe { std::slice::from_raw_parts(got.data, got.len) },
        pushed_png.as_slice()
    );
    unsafe { vibe_free_clipboard_payload(&mut got) };

    // 3. UTF-8 text via payload FFI.
    let mime_txt = CString::new(MIME_TEXT_UTF8).unwrap();
    let msg = "FFI UTF-8 剪贴板";
    assert_eq!(
        unsafe {
            vibe_client_send_clipboard_payload(client_h, mime_txt.as_ptr(), msg.as_ptr(), msg.len())
        },
        0
    );
    assert_eq!(
        unsafe { vibe_client_receive_clipboard_payload(client_h, 0, &mut got) },
        0
    );
    assert_eq!(
        unsafe { CStr::from_ptr(got.mime_type) }.to_str().unwrap(),
        MIME_TEXT_UTF8
    );
    assert_eq!(
        unsafe { std::slice::from_raw_parts(got.data, got.len) },
        msg.as_bytes()
    );
    unsafe { vibe_free_clipboard_payload(&mut got) };

    assert_eq!(vibe_client_clipboard_subscribe(client_h, 0), 0);
    assert_eq!(
        unsafe { vibe_server_bind_clipboard_payload_io(server_h, None, None) },
        0
    );
    if let Some((_, client)) = CLIENTS.remove(&client_h) {
        let _ = VIBE_RUNTIME.block_on(client.send_graceful_teardown());
    }
    SERVERS.remove(&server_h);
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
