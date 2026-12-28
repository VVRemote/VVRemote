use super::*;
use crate::channels::read_channel_open_header;
use crate::crypto_pair::{DeviceGrant, PinnedClientCertVerifier, ring_crypto_provider};
use crate::file_transfer::{
    ACTION_ERROR, ERR_CODE_DISK_IO, ERR_CODE_SOURCE_DELETED, download_with_progress,
};
use crate::file_transfer_fs::staging_paths;
use tokio::sync::Notify;
use tokio::time::timeout;

// Keep the real pinned client and file protocol, but control the order of
// responses on the two QUIC streams independently.
async fn connect() -> (Endpoint, Connection, StandaloneFileSession, [u8; 32]) {
    let host = VibeIdentity::generate("stalled-host").unwrap();
    let client = VibeIdentity::generate("stalled-client").unwrap();
    let grants = Arc::new(dashmap::DashMap::new());
    grants.insert(
        client.ed25519_pubkey,
        DeviceGrant {
            permissions_mask: crate::protocol::PERM_FILE,
        },
    );
    let mut tls = rustls::ServerConfig::builder_with_provider(ring_crypto_provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_client_cert_verifier(Arc::new(PinnedClientCertVerifier::new(grants, false)))
        .with_single_cert(host.cert_chain(), host.private_key())
        .unwrap();
    tls.alpn_protocols = vec![ALPN_VIBE_FILE.to_vec()];
    let crypto = quinn::crypto::rustls::QuicServerConfig::try_from(tls).unwrap();
    let server = Endpoint::server(
        quinn::ServerConfig::with_crypto(Arc::new(crypto)),
        "127.0.0.1:0".parse().unwrap(),
    )
    .unwrap();
    let (session, peer) = tokio::join!(
        StandaloneFileSession::connect(
            server.local_addr().unwrap(),
            &client,
            host.ed25519_pubkey,
            ControllerRoute::System,
        ),
        async { server.accept().await.unwrap().await.unwrap() },
    );
    (server, peer, session.unwrap(), host.ed25519_pubkey)
}

async fn request(peer: &Connection, action: u32) -> (SendStream, FileTransferMessage) {
    let (tx, mut rx) = peer.accept_bi().await.unwrap();
    assert_eq!(
        read_channel_open_header(&mut rx).await.unwrap().0,
        CHANNEL_FILE
    );
    let msg = recv_file_msg(&mut rx).await.unwrap();
    assert_eq!(msg.action, action);
    (tx, msg)
}

async fn fail_sibling(peer: &Connection, wrote: &Notify, code: u64, resuming: bool) -> SendStream {
    let (mut walk, _) = request(peer, ACTION_WALK_DIR_REQ).await;
    let manifest = json!({
        "ok": true, "root_name": "batch", "is_folder": true, "dirs": [], "total_bytes": 16,
        "files": [
            {"rel": "batch/stalled", "path": "batch/stalled"},
            {"rel": "batch/failed", "path": "batch/failed"}
        ]
    });
    send_file_msg(
        &mut walk,
        &FileTransferMessage {
            action: ACTION_WALK_DIR_RESP,
            chunk_bytes: serde_json::to_vec(&manifest).unwrap(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    walk.finish().unwrap();

    let mut a = request(peer, ACTION_DOWNLOAD_REQ).await;
    let mut b = request(peer, ACTION_DOWNLOAD_REQ).await;
    let path = |msg: &FileTransferMessage| {
        serde_json::from_str::<serde_json::Value>(&msg.file_name).unwrap()["path"].clone()
    };
    if path(&a.1) == "batch/failed" {
        std::mem::swap(&mut a, &mut b);
    }
    assert_eq!(path(&a.1), "batch/stalled");
    assert_eq!(path(&b.1), "batch/failed");
    if resuming {
        // The client has acquired this staging lease, but has not received
        // the metadata reply required to reopen the existing partial file.
        let spec: serde_json::Value = serde_json::from_str(&a.1.file_name).unwrap();
        assert_eq!(spec["resume_offset"], 4);
        assert_eq!(a.1.sha256, vec![0x4a; 32]);
    } else {
        send_file_msg(
            &mut a.0,
            &FileTransferMessage {
                action: ACTION_DOWNLOAD_META,
                transfer_id: a.1.transfer_id,
                total_bytes: 8,
                sha256: vec![0x4a; 32],
                ..Default::default()
            },
        )
        .await
        .unwrap();
        send_file_msg(
            &mut a.0,
            &FileTransferMessage {
                action: ACTION_DOWNLOAD_CHUNK,
                transfer_id: a.1.transfer_id,
                chunk_bytes: b"part".to_vec(),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        // Progress is reported after StagedFile::write. No sleeps or assumptions
        // about which worker opened first, or how long the disk write took.
        wrote.notified().await;
    }
    send_file_msg(
        &mut b.0,
        &FileTransferMessage {
            action: ACTION_ERROR,
            transfer_id: b.1.transfer_id,
            chunk_offset: code,
            file_name: "first failure".into(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    b.0.finish().unwrap();
    a.0
}

async fn check_stalled_download(code: u64, resuming: bool) {
    let (_server, peer, session, key) = timeout(Duration::from_secs(10), connect()).await.unwrap();
    let dir = std::env::temp_dir().join(format!(
        "vsp_stalled_{}_{}_{}",
        std::process::id(),
        now_unix_ms(),
        next_client_transfer_id()
    ));
    let target = dir.join("batch").join("stalled");
    let (part, meta) = staging_paths(&dir, &key, &target);
    if resuming {
        fs::create_dir_all(&dir).unwrap();
        fs::write(&part, b"part").unwrap();
        fs::write(&meta, format!("8|{}", "4a".repeat(32))).unwrap();
    }
    let wrote = Notify::new();
    let progress = |done, _| {
        if done == 4 {
            wrote.notify_one();
        }
        0
    };
    let notices = Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
    let result = {
        let download = download_with_progress(
            &session.connection,
            key,
            "batch",
            true,
            &dir,
            notices.clone(),
            &progress,
        );
        tokio::pin!(download);
        let stalled = tokio::select! {
            result = &mut download => panic!("download ended before the injected error: {result:?}"),
            stream = timeout(Duration::from_secs(10), fail_sibling(&peer, &wrote, code, resuming)) =>
                stream.expect("both active requests and a staged partial file"),
        };
        // Keep the first stream open and silent throughout the drain.
        let result = timeout(Duration::from_secs(2), &mut download).await;
        assert!(session.connection.close_reason().is_none());
        drop(stalled);
        result
    };
    let bytes = fs::read(&part);
    let metadata = fs::read_to_string(&meta);
    let committed = target.exists() || dir.join("batch").join("failed").exists();
    fs::remove_dir_all(&dir).unwrap();
    session.close();
    let error = result
        .expect("first failure must wake a blocked sibling")
        .unwrap_err();
    assert_eq!(error, format!("ERR:{code}:first failure"));
    assert!(!committed);
    if code == ERR_CODE_SOURCE_DELETED {
        assert_eq!(bytes.unwrap_err().kind(), std::io::ErrorKind::NotFound);
        assert_eq!(metadata.unwrap_err().kind(), std::io::ErrorKind::NotFound);
    } else {
        assert_eq!(bytes.unwrap(), b"part");
        assert_eq!(metadata.unwrap(), format!("8|{}", "4a".repeat(32)));
    }
    let notices = notices.lock().unwrap();
    assert_eq!(
        notices
            .iter()
            .filter(|n| n.kind == NOTICE_KIND_FAILED)
            .count(),
        1
    );
    assert!(notices.iter().all(|n| n.kind != NOTICE_KIND_COMPLETED));
}

#[tokio::test]
async fn stalled_download_discards_partial_on_sibling_source_deletion() {
    check_stalled_download(ERR_CODE_SOURCE_DELETED, false).await;
}

#[tokio::test]
async fn stalled_download_keeps_resume_data_on_sibling_io_error() {
    check_stalled_download(ERR_CODE_DISK_IO, false).await;
}

#[tokio::test]
async fn stalled_resume_disposes_only_obsolete_partials_before_metadata_arrives() {
    check_stalled_download(ERR_CODE_DISK_IO, true).await;
    check_stalled_download(ERR_CODE_SOURCE_DELETED, true).await;
}

#[tokio::test]
async fn a_single_silent_upload_cancels_without_closing_the_file_session() {
    use crate::file_transfer::{TRANSFER_CANCELLED, upload_with_cancellation};
    let (_server, peer, session, _) = timeout(Duration::from_secs(10), connect()).await.unwrap();
    let file = std::env::temp_dir().join(format!(
        "vsp_stalled_upload_{}_{}_{}",
        std::process::id(),
        now_unix_ms(),
        next_client_transfer_id()
    ));
    fs::write(&file, b"test payload").unwrap();
    let (tx, mut rx) = tokio::sync::watch::channel(false);
    let upload = upload_with_cancellation(
        &session.connection,
        session.pacing.clone(),
        &file,
        "",
        &|_, _| 0,
        async move {
            rx.changed().await.unwrap();
        },
    );
    tokio::pin!(upload);
    // Hold both stream halves open after receiving OPEN. There is no sibling,
    // transport failure or progress callback to wake the pending reply.
    let (_silent_tx, _silent_rx) = tokio::select! {
        result = &mut upload => panic!("upload ended before OPEN: {result:?}"),
        streams = timeout(Duration::from_secs(5), async {
            let (tx, mut rx) = peer.accept_bi().await.unwrap();
            assert_eq!(read_channel_open_header(&mut rx).await.unwrap().0, CHANNEL_FILE);
            let open = recv_file_msg(&mut rx).await.unwrap();
            assert_eq!(open.action, ACTION_UPLOAD_OPEN);
            (tx, rx)
        }) => streams.expect("host must receive OPEN"),
    };
    tx.send(true).unwrap();
    let result = timeout(Duration::from_secs(1), &mut upload).await;
    fs::remove_file(&file).unwrap();
    assert_eq!(
        result.expect("cancel wakes a silent stream").unwrap_err(),
        TRANSFER_CANCELLED
    );
    assert!(session.connection.close_reason().is_none());

    let (list, ()) = timeout(Duration::from_secs(2), async {
        tokio::join!(client_list_dir_json(&session.connection, ""), async {
            let (mut tx, _) = request(&peer, ACTION_LIST_DIR_REQ).await;
            send_file_msg(
                &mut tx,
                &FileTransferMessage {
                    action: ACTION_LIST_DIR_RESP,
                    chunk_bytes: b"{}".to_vec(),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
            tx.finish().unwrap();
        })
    })
    .await
    .expect("a subsequent request must reuse the same session");
    assert_eq!(list.unwrap(), "{}");
    session.close();
}
