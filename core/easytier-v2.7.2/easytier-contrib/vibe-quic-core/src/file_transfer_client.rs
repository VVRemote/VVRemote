//! Client-side standalone `ALPN_VIBE_FILE` session, directory/tree RPCs, and resumable
//! upload/download stream state machines.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use quinn::{Connection, Endpoint, RecvStream, SendStream, VarInt};
use serde_json::json;

use crate::channels::{CHANNEL_FILE, FileTransferMessage, write_channel_open_header};
use crate::client::VibeQuicClient;
use crate::congestion::{KeepAliveTier, SharedGccPacingHandle};
use crate::controller_route::ControllerRoute;
use crate::crypto_pair::VibeIdentity;
use crate::file_transfer::{
    ACTION_DOWNLOAD_META, ACTION_DOWNLOAD_REQ, ACTION_LIST_DIR_REQ, ACTION_LIST_DIR_RESP,
    ACTION_MKDIR_REQ, ACTION_OK, ACTION_UPLOAD_ABORT, ACTION_UPLOAD_OPEN, ACTION_UPLOAD_RESUME_ACK,
    ACTION_WALK_DIR_REQ, ACTION_WALK_DIR_RESP, recv_file_msg, send_file_msg,
};
use crate::protocol::ALPN_VIBE_FILE;

static NEXT_CLIENT_TRANSFER_ID: AtomicU64 = AtomicU64::new(1);

pub(crate) fn next_client_transfer_id() -> u64 {
    NEXT_CLIENT_TRANSFER_ID.fetch_add(1, Ordering::Relaxed)
}

pub struct StandaloneFileSession {
    pub endpoint: Endpoint,
    pub connection: Connection,
    pub pacing: Arc<SharedGccPacingHandle>,
}

impl StandaloneFileSession {
    pub async fn connect(
        server_addr: SocketAddr,
        identity: &VibeIdentity,
        pinned_ed25519: [u8; 32],
        route: ControllerRoute,
    ) -> Result<Self, String> {
        let bind = if server_addr.is_ipv6() {
            "[::]:0"
        } else {
            "0.0.0.0:0"
        };
        let socket = crate::transport::VibeHybridUdpSocket::bind_hybrid(bind.parse().unwrap(), 2)
            .map_err(|e| e.to_string())?;
        socket.set_client_canonical_remote(Some(server_addr));
        let (endpoint, connection, pacing, _) = VibeQuicClient::pinned_transport(
            socket,
            server_addr,
            identity,
            pinned_ed25519,
            KeepAliveTier::ForegroundPresence,
            route,
            ALPN_VIBE_FILE,
        )
        .await?;
        Ok(Self {
            endpoint,
            connection,
            pacing,
        })
    }

    pub fn close(&self) {
        self.connection
            .close(VarInt::from_u32(0), b"file-session-closed");
    }
}

pub async fn client_list_dir_json(conn: &Connection, path: &str) -> Result<String, String> {
    let (mut tx, mut rx) = conn.open_bi().await.map_err(|e| e.to_string())?;
    write_channel_open_header(&mut tx, CHANNEL_FILE, 0).await?;
    send_file_msg(
        &mut tx,
        &FileTransferMessage {
            action: ACTION_LIST_DIR_REQ,
            file_name: path.to_string(),
            ..Default::default()
        },
    )
    .await?;
    let _ = tx.finish();
    let resp = recv_file_msg(&mut rx).await?;
    if resp.action == ACTION_LIST_DIR_RESP {
        String::from_utf8(resp.chunk_bytes).map_err(|e| e.to_string())
    } else {
        Err(format!("ERR:{}:{}", resp.chunk_offset, resp.file_name))
    }
}

pub async fn client_walk_dir_json(conn: &Connection, spec: &str) -> Result<String, String> {
    let (mut tx, mut rx) = conn.open_bi().await.map_err(|e| e.to_string())?;
    write_channel_open_header(&mut tx, CHANNEL_FILE, 0).await?;
    send_file_msg(
        &mut tx,
        &FileTransferMessage {
            action: ACTION_WALK_DIR_REQ,
            file_name: spec.to_string(),
            ..Default::default()
        },
    )
    .await?;
    let _ = tx.finish();
    let resp = recv_file_msg(&mut rx).await?;
    if resp.action == ACTION_WALK_DIR_RESP {
        String::from_utf8(resp.chunk_bytes).map_err(|e| e.to_string())
    } else {
        Err(format!("ERR:{}:{}", resp.chunk_offset, resp.file_name))
    }
}

pub async fn client_mkdir_remote(
    conn: &Connection,
    base_dir: &str,
    rel_dir: &str,
) -> Result<(), String> {
    let (mut tx, mut rx) = conn.open_bi().await.map_err(|e| e.to_string())?;
    write_channel_open_header(&mut tx, CHANNEL_FILE, 0).await?;
    send_file_msg(
        &mut tx,
        &FileTransferMessage {
            action: ACTION_MKDIR_REQ,
            file_name: json!({"base_dir": base_dir, "rel_path": rel_dir}).to_string(),
            ..Default::default()
        },
    )
    .await?;
    let _ = tx.finish();
    let resp = recv_file_msg(&mut rx).await?;
    if resp.action == ACTION_OK {
        Ok(())
    } else {
        Err(format!("ERR:{}:{}", resp.chunk_offset, resp.file_name))
    }
}

pub enum ActiveClientFileStream {
    Upload {
        tx: SendStream,
        rx: RecvStream,
        pacing: Arc<SharedGccPacingHandle>,
        transfer_id: u64,
        accepted_offset: u64,
        current_offset: u64,
        expected_total: i64,
    },
    Download {
        rx: RecvStream,
        total_bytes: u64,
        effective_offset: u64,
        restarted: bool,
        mtime_ms: u64,
        fingerprint: Vec<u8>,
        stash: Vec<u8>,
        stash_pos: usize,
        eof_reached: bool,
    },
}

pub async fn client_open_upload_stream(
    conn: &Connection,
    pacing: Arc<SharedGccPacingHandle>,
    spec_json: &str,
    expected_bytes: i64,
) -> Result<ActiveClientFileStream, String> {
    let (mut tx, mut rx) = conn.open_bi().await.map_err(|e| e.to_string())?;
    write_channel_open_header(&mut tx, CHANNEL_FILE, 0).await?;
    let tid = next_client_transfer_id();
    send_file_msg(
        &mut tx,
        &FileTransferMessage {
            transfer_id: tid,
            action: ACTION_UPLOAD_OPEN,
            file_name: spec_json.to_string(),
            total_bytes: if expected_bytes >= 0 {
                expected_bytes as u64
            } else {
                0
            },
            chunk_offset: if expected_bytes < 0 { u64::MAX } else { 0 },
            ..Default::default()
        },
    )
    .await?;
    let ack = recv_file_msg(&mut rx).await?;
    if ack.action != ACTION_UPLOAD_RESUME_ACK {
        return Err(format!("ERR:{}:{}", ack.chunk_offset, ack.file_name));
    }
    Ok(ActiveClientFileStream::Upload {
        tx,
        rx,
        pacing,
        transfer_id: tid,
        accepted_offset: ack.chunk_offset,
        current_offset: ack.chunk_offset,
        expected_total: expected_bytes,
    })
}

/// The next attempt uses the same staging key. Wait for pending writes (FIN)
/// or removal (ABORT acknowledgement) before reopening it. Bound the wait
/// for a peer that went offline during a pause or cancellation.
pub(crate) async fn close_uncommitted_upload(
    tx: &mut SendStream,
    rx: &mut RecvStream,
    transfer_id: u64,
    discard: bool,
) -> Result<(), String> {
    if discard {
        send_file_msg(
            tx,
            &FileTransferMessage {
                transfer_id,
                action: ACTION_UPLOAD_ABORT,
                ..Default::default()
            },
        )
        .await?;
    }
    tx.finish().map_err(|e| e.to_string())?;
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        if discard {
            let ack = recv_file_msg(rx).await?;
            if ack.action != ACTION_OK {
                return Err(format!("ERR:{}:{}", ack.chunk_offset, ack.file_name));
            }
        } else {
            rx.read_to_end(0).await.map_err(|e| e.to_string())?;
        }
        Ok(())
    })
    .await
    .map_err(|_| "upload close timed out".to_string())?
}

pub async fn client_open_download_stream(
    conn: &Connection,
    req_json: &str,
    expected_size: u64,
    expected_fp: &[u8],
) -> Result<ActiveClientFileStream, String> {
    let (mut tx, mut rx) = conn.open_bi().await.map_err(|e| e.to_string())?;
    write_channel_open_header(&mut tx, CHANNEL_FILE, 0).await?;
    send_file_msg(
        &mut tx,
        &FileTransferMessage {
            transfer_id: next_client_transfer_id(),
            action: ACTION_DOWNLOAD_REQ,
            file_name: req_json.to_string(),
            total_bytes: expected_size,
            sha256: expected_fp.to_vec(),
            ..Default::default()
        },
    )
    .await?;
    let _ = tx.finish();
    let meta = recv_file_msg(&mut rx).await?;
    if meta.action != ACTION_DOWNLOAD_META {
        return Err(format!("ERR:{}:{}", meta.chunk_offset, meta.file_name));
    }
    let parsed: serde_json::Value = serde_json::from_str(&meta.file_name).unwrap_or_default();
    let mtime_ms = parsed["mtime_ms"].as_u64().unwrap_or(0);
    let restarted = parsed["restarted"].as_bool().unwrap_or(false);
    Ok(ActiveClientFileStream::Download {
        rx,
        total_bytes: meta.total_bytes,
        effective_offset: meta.chunk_offset,
        restarted,
        mtime_ms,
        fingerprint: meta.sha256,
        stash: Vec::new(),
        stash_pos: 0,
        eof_reached: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::Duration;

    use crate::file_transfer::{
        ACTION_DOWNLOAD_CHUNK, ACTION_DOWNLOAD_EOF, ACTION_UPLOAD_CHUNK, ACTION_UPLOAD_COMMIT,
        FILE_CHUNK_BYTES, NOTICE_KIND_COMPLETED, NOTICE_KIND_FAILED, NOTICE_KIND_PROGRESS,
        compute_file_fingerprint, pull_host_offer_to_local_dir, upload_local_path_resumable,
    };
    use crate::file_transfer_fs::now_unix_ms;
    use crate::protocol::PERM_ALL_DEFAULT;
    use crate::server::VibeQuicServer;
    use crate::tests::build_test_bootstrap;

    #[tokio::test]
    async fn resumable_upload_download_mutation_deletion_and_folder_hierarchy() {
        let tmp = std::env::temp_dir().join(format!("vsp_ft_test_{}", now_unix_ms()));
        let host_recv = tmp.join("host_recv");
        let host_src = tmp.join("host_src");
        fs::create_dir_all(&host_recv).unwrap();
        fs::create_dir_all(host_src.join("FolderA/SubB")).unwrap();
        fs::create_dir_all(host_src.join("FolderA/EmptyDir")).unwrap();

        // More than two disk batches, with an unaligned final chunk.
        let sample_data: Vec<u8> = (0..10 * FILE_CHUNK_BYTES + 71)
            .map(|i| (i % 251) as u8)
            .collect();
        let src_file = host_src.join("FolderA/SubB/payload.bin");
        fs::write(&src_file, &sample_data).unwrap();

        let server_id = VibeIdentity::generate("host-ft").unwrap();
        let client_id = VibeIdentity::generate("ctrl-ft").unwrap();
        let server_pub = server_id.ed25519_pubkey;
        let server = VibeQuicServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            server_id,
            build_test_bootstrap(),
        )
        .unwrap();
        server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);
        server.set_file_transfer_dir(Some(host_recv.clone()));
        let addr = server.local_addr();

        // 1. Standalone non-evicting ALPN_VIBE_FILE session: roots + walk_dir
        let session =
            StandaloneFileSession::connect(addr, &client_id, server_pub, ControllerRoute::System)
                .await
                .unwrap();

        let roots_js = client_list_dir_json(&session.connection, "").await.unwrap();
        let roots_v: serde_json::Value = serde_json::from_str(&roots_js).unwrap();
        assert_eq!(roots_v["mode"], "roots");
        assert!(!roots_v["drives"].as_array().unwrap().is_empty());
        let downloads = tmp.join("picked");
        let folder = crate::file_transfer::download_remote_item(
            &session.connection,
            server_pub,
            &host_src.join("FolderA").to_string_lossy(),
            true,
            &downloads,
            Default::default(),
        )
        .await
        .unwrap();
        assert_eq!(
            fs::read(folder.join("SubB/payload.bin")).unwrap(),
            sample_data
        );
        assert!(folder.join("EmptyDir").is_dir());
        fs::write(downloads.join("payload.bin"), b"local").unwrap();
        let received = crate::file_transfer::download_remote_item(
            &session.connection,
            server_pub,
            &src_file.to_string_lossy(),
            false,
            &downloads,
            Default::default(),
        )
        .await
        .unwrap();
        assert_eq!(fs::read(downloads.join("payload.bin")).unwrap(), b"local");
        assert_eq!(fs::read(received).unwrap(), sample_data);

        let walk_js = client_walk_dir_json(
            &session.connection,
            &host_src.join("FolderA").to_string_lossy(),
        )
        .await
        .unwrap();
        let walk_v: serde_json::Value = serde_json::from_str(&walk_js).unwrap();
        assert_eq!(walk_v["files"].as_array().unwrap().len(), 1);
        assert_eq!(walk_v["files"][0]["rel"], "FolderA/SubB/payload.bin");
        assert!(
            walk_v["dirs"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d.as_str() == Some("FolderA/EmptyDir"))
        );

        // 2. Breakpoint Resumable Upload (50 KB -> drop -> resume from 50 KB)
        let invalid = json!({"rel_path": "../invalid.bin"}).to_string();
        let rejected =
            client_open_upload_stream(&session.connection, session.pacing.clone(), &invalid, 8)
                .await;
        assert!(matches!(rejected, Err(e) if e.starts_with("ERR:1:")));
        assert!(!tmp.join("invalid.bin").exists());
        let fp_hex = "11".repeat(32);
        let spec_1 = json!({
            "rel_path": "UploadedFolder/Nested/data.bin",
            "fp_hex": fp_hex,
        })
        .to_string();
        let mut up1 = client_open_upload_stream(
            &session.connection,
            session.pacing.clone(),
            &spec_1,
            sample_data.len() as i64,
        )
        .await
        .unwrap();
        if let ActiveClientFileStream::Upload {
            ref mut tx,
            ref mut rx,
            accepted_offset,
            transfer_id,
            ..
        } = up1
        {
            assert_eq!(accepted_offset, 0);
            send_file_msg(
                tx,
                &FileTransferMessage {
                    transfer_id,
                    action: ACTION_UPLOAD_CHUNK,
                    total_bytes: sample_data.len() as u64,
                    chunk_offset: 0,
                    chunk_bytes: sample_data[..50_000].to_vec(),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
            close_uncommitted_upload(tx, rx, transfer_id, false)
                .await
                .unwrap();
        }
        drop(up1);

        let mut up2 = client_open_upload_stream(
            &session.connection,
            session.pacing.clone(),
            &spec_1,
            sample_data.len() as i64,
        )
        .await
        .unwrap();
        if let ActiveClientFileStream::Upload {
            ref mut tx,
            ref mut rx,
            accepted_offset,
            transfer_id,
            ..
        } = up2
        {
            assert_eq!(accepted_offset, 50_000);
            let mut off = 50_000usize;
            while off < sample_data.len() {
                let end = (off + FILE_CHUNK_BYTES).min(sample_data.len());
                send_file_msg(
                    tx,
                    &FileTransferMessage {
                        transfer_id,
                        action: ACTION_UPLOAD_CHUNK,
                        total_bytes: sample_data.len() as u64,
                        chunk_offset: off as u64,
                        chunk_bytes: sample_data[off..end].to_vec(),
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
                off = end;
            }
            send_file_msg(
                tx,
                &FileTransferMessage {
                    transfer_id,
                    action: ACTION_UPLOAD_COMMIT,
                    total_bytes: sample_data.len() as u64,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
            let _ = tx.finish();
            let ack = recv_file_msg(rx).await.unwrap();
            assert_eq!(ack.action, ACTION_OK);
        }
        assert_eq!(
            fs::read(host_recv.join("UploadedFolder/Nested/data.bin")).unwrap(),
            sample_data
        );
        let mut saw_completed_notice = false;
        while let Some(n) = server.pop_file_notice() {
            if n.kind == NOTICE_KIND_COMPLETED {
                saw_completed_notice = true;
            }
        }
        assert!(saw_completed_notice);

        let canceled = client_open_upload_stream(
            &session.connection,
            session.pacing.clone(),
            &spec_1,
            sample_data.len() as i64,
        )
        .await
        .unwrap();
        let ActiveClientFileStream::Upload {
            mut tx,
            mut rx,
            transfer_id,
            ..
        } = canceled
        else {
            panic!("expected upload");
        };
        send_file_msg(
            &mut tx,
            &FileTransferMessage {
                transfer_id,
                action: ACTION_UPLOAD_CHUNK,
                chunk_bytes: vec![5; 42],
                ..Default::default()
            },
        )
        .await
        .unwrap();
        close_uncommitted_upload(&mut tx, &mut rx, transfer_id, true)
            .await
            .unwrap();
        let progress = server.pop_file_notice().unwrap();
        assert_eq!(
            (progress.kind, progress.done_bytes),
            (NOTICE_KIND_PROGRESS, 42)
        );
        assert_eq!(server.pop_file_notice().unwrap().kind, NOTICE_KIND_FAILED);
        assert_eq!(
            fs::read(host_recv.join("UploadedFolder/Nested/data.bin")).unwrap(),
            sample_data
        );
        assert!(fs::read_dir(&host_recv).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".vsp_part_")
        }));

        // 3. Resumable Download + Source Modified Reset + Source Deleted Detection
        let (orig_sz, _, orig_fp) = compute_file_fingerprint(&src_file).unwrap();
        let dl_req_resume = json!({
            "path": src_file.to_string_lossy(),
            "resume_offset": 70_000u64,
        })
        .to_string();
        let dl1 =
            client_open_download_stream(&session.connection, &dl_req_resume, orig_sz, &orig_fp)
                .await
                .unwrap();
        if let ActiveClientFileStream::Download {
            mut rx,
            effective_offset,
            restarted,
            ..
        } = dl1
        {
            assert_eq!(effective_offset, 70_000);
            assert!(!restarted);
            let mut rest = Vec::new();
            loop {
                let m = recv_file_msg(&mut rx).await.unwrap();
                if m.action == ACTION_DOWNLOAD_CHUNK {
                    rest.extend_from_slice(&m.chunk_bytes);
                } else if m.action == ACTION_DOWNLOAD_EOF {
                    break;
                } else {
                    panic!("unexpected frame {}", m.action);
                }
            }
            assert_eq!(rest.as_slice(), &sample_data[70_000..]);
        }

        // Modify source file -> attempting resume with old fingerprint MUST reset to offset 0!
        let mut mutated = sample_data.clone();
        mutated[10] ^= 0xFF;
        fs::write(&src_file, &mutated).unwrap();
        let dl_mod =
            client_open_download_stream(&session.connection, &dl_req_resume, orig_sz, &orig_fp)
                .await
                .unwrap();
        if let ActiveClientFileStream::Download {
            mut rx,
            effective_offset,
            restarted,
            ..
        } = dl_mod
        {
            assert_eq!(effective_offset, 0);
            assert!(restarted);
            // Wait for the final source check before deleting the file.
            // Windows keeps a deleted path pending while a reader is open.
            loop {
                let frame = recv_file_msg(&mut rx).await.unwrap();
                if frame.action == ACTION_DOWNLOAD_EOF {
                    break;
                }
                assert_eq!(frame.action, ACTION_DOWNLOAD_CHUNK);
            }
        }

        // Delete source file -> MUST fail with ERR_CODE_SOURCE_DELETED (3)!
        fs::remove_file(&src_file).unwrap();
        let dl_del = client_open_download_stream(&session.connection, &dl_req_resume, 0, &[]).await;
        assert!(matches!(dl_del, Err(ref e) if e.starts_with("ERR:3:")));

        // 4. High-level folder upload + Host->Controller push offer & auto-pull
        fs::write(&src_file, &sample_data).unwrap();
        let (sent_b, sent_cnt, _) = upload_local_path_resumable(
            &session.connection,
            session.pacing.clone(),
            &host_src.join("FolderA"),
            "",
        )
        .await
        .unwrap();
        assert_eq!(sent_b, sample_data.len() as u64);
        assert_eq!(sent_cnt, 1);
        assert!(host_recv.join("FolderA/EmptyDir").is_dir());
        assert_eq!(
            fs::read(host_recv.join("FolderA/SubB/payload.bin")).unwrap(),
            sample_data
        );

        let stream_client = VibeQuicClient::connect_pinned(addr, &client_id, server_pub)
            .await
            .unwrap();
        let _ = stream_client.fetch_bootstrap("").await.unwrap();
        let offer_id = server
            .push_files_to_active_controller(vec![host_src.join("FolderA")])
            .await
            .unwrap();
        assert!(offer_id > 0);
        let other =
            json!({"offer_id": offer_id, "path": host_recv.join("UploadedFolder/Nested/data.bin")});
        let denied =
            client_open_download_stream(&stream_client.connection, &other.to_string(), 0, &[])
                .await;
        assert!(matches!(denied, Err(e) if e.starts_with("ERR:2:")));
        let mut offer_js = None;
        for _ in 0..40 {
            if let Some(s) = stream_client.host_file_offers_q.lock().unwrap().pop_front() {
                offer_js = Some(s);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let offer_js = offer_js.expect("controller must receive NOTICE_HOST_FILE_OFFER");
        let ctrl_recv = tmp.join("ctrl_recv");
        pull_host_offer_to_local_dir(
            &stream_client.connection,
            &offer_js,
            &ctrl_recv,
            stream_client.client_file_notices_q.clone(),
        )
        .await
        .unwrap();
        assert!(ctrl_recv.join("FolderA/EmptyDir").is_dir());
        assert_eq!(
            fs::read(ctrl_recv.join("FolderA/SubB/payload.bin")).unwrap(),
            sample_data
        );
        let notices: Vec<_> = stream_client
            .client_file_notices_q
            .lock()
            .unwrap()
            .drain(..)
            .collect();
        assert!(notices.iter().any(|n| n.kind == NOTICE_KIND_COMPLETED));

        // Standalone streams also honor grants changed after the connection opened.
        server.authorize_ed25519_pubkey(
            client_id.ed25519_pubkey,
            PERM_ALL_DEFAULT & !crate::protocol::PERM_FILE,
        );
        let denied = client_open_upload_stream(
            &session.connection,
            session.pacing.clone(),
            &spec_1,
            sample_data.len() as i64,
        )
        .await;
        assert!(matches!(denied, Err(e) if e.starts_with("ERR:2:")));
        let _ = stream_client.send_graceful_teardown().await;
        session.close();
        let _ = fs::remove_dir_all(&tmp);
    }

    struct DelayStats {
        total_delay_us: AtomicU64,
        packets: AtomicU64,
    }

    struct UdpDelayProxy {
        local_addr: SocketAddr,
        stats: Arc<DelayStats>,
        _stop: tokio::sync::oneshot::Sender<()>,
    }

    impl UdpDelayProxy {
        async fn start(server_addr: SocketAddr, rtt: Duration) -> Self {
            let one_way = rtt / 2;
            let client_facing = Arc::new(
                tokio::net::UdpSocket::bind("127.0.0.1:0")
                    .await
                    .expect("bind proxy client socket"),
            );
            let local_addr = client_facing.local_addr().unwrap();
            let server_facing = Arc::new(
                tokio::net::UdpSocket::bind("127.0.0.1:0")
                    .await
                    .expect("bind proxy server socket"),
            );
            server_facing.connect(server_addr).await.unwrap();

            let (c2s_tx, mut c2s_rx) = tokio::sync::mpsc::unbounded_channel::<(
                tokio::time::Instant,
                tokio::time::Instant,
                Vec<u8>,
            )>();
            let (s2c_tx, mut s2c_rx) = tokio::sync::mpsc::unbounded_channel::<(
                tokio::time::Instant,
                tokio::time::Instant,
                Vec<u8>,
            )>();
            let client_peer: Arc<std::sync::Mutex<Option<SocketAddr>>> =
                Arc::new(std::sync::Mutex::new(None));
            let stats = Arc::new(DelayStats {
                total_delay_us: AtomicU64::new(0),
                packets: AtomicU64::new(0),
            });
            let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();

            let sf_send = server_facing.clone();
            let c2s_stats = stats.clone();
            let c2s_fwd = tokio::spawn(async move {
                while let Some((enqueued, due, buf)) = c2s_rx.recv().await {
                    let now = tokio::time::Instant::now();
                    if due > now {
                        tokio::time::sleep_until(due).await;
                    }
                    let actual_delay =
                        tokio::time::Instant::now().saturating_duration_since(enqueued);
                    c2s_stats
                        .total_delay_us
                        .fetch_add(actual_delay.as_micros() as u64, Ordering::Relaxed);
                    c2s_stats.packets.fetch_add(1, Ordering::Relaxed);
                    let _ = sf_send.send(&buf).await;
                }
            });

            let cf_send = client_facing.clone();
            let peer_for_s2c = client_peer.clone();
            let s2c_stats = stats.clone();
            let s2c_fwd = tokio::spawn(async move {
                while let Some((enqueued, due, buf)) = s2c_rx.recv().await {
                    let now = tokio::time::Instant::now();
                    if due > now {
                        tokio::time::sleep_until(due).await;
                    }
                    let actual_delay =
                        tokio::time::Instant::now().saturating_duration_since(enqueued);
                    s2c_stats
                        .total_delay_us
                        .fetch_add(actual_delay.as_micros() as u64, Ordering::Relaxed);
                    s2c_stats.packets.fetch_add(1, Ordering::Relaxed);
                    let target = *peer_for_s2c.lock().unwrap();
                    if let Some(addr) = target {
                        let _ = cf_send.send_to(&buf, addr).await;
                    }
                }
            });

            tokio::spawn(async move {
                let mut c_buf = vec![0u8; 65536];
                let mut s_buf = vec![0u8; 65536];
                loop {
                    tokio::select! {
                        _ = &mut stop_rx => break,
                        res = client_facing.recv_from(&mut c_buf) => {
                            if let Ok((n, src)) = res {
                                *client_peer.lock().unwrap() = Some(src);
                                let enqueued = tokio::time::Instant::now();
                                let _ = c2s_tx.send((
                                    enqueued,
                                    enqueued + one_way,
                                    c_buf[..n].to_vec(),
                                ));
                            }
                        }
                        res = server_facing.recv(&mut s_buf) => {
                            if let Ok(n) = res {
                                let enqueued = tokio::time::Instant::now();
                                let _ = s2c_tx.send((
                                    enqueued,
                                    enqueued + one_way,
                                    s_buf[..n].to_vec(),
                                ));
                            }
                        }
                    }
                }
                c2s_fwd.abort();
                s2c_fwd.abort();
            });

            Self {
                local_addr,
                stats,
                _stop: stop_tx,
            }
        }

        fn addr(&self) -> SocketAddr {
            self.local_addr
        }

        fn measured_rtt(&self) -> Duration {
            let packets = self.stats.packets.load(Ordering::Relaxed);
            if packets == 0 {
                return Duration::ZERO;
            }
            let avg_one_way_us = self.stats.total_delay_us.load(Ordering::Relaxed) / packets;
            Duration::from_micros(avg_one_way_us.saturating_mul(2))
        }
    }

    async fn run_500_file_bench(rtt_ms: u64) {
        let file_count = 500usize;
        let file_size = 4 * 1024usize;
        let total_bytes = (file_count * file_size) as u64;
        let runs = std::env::var("BENCH_RUNS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(3);
        let mut up_times = Vec::with_capacity(runs);
        let mut dn_times = Vec::with_capacity(runs);

        for run in 0..runs {
            let tmp = std::env::temp_dir().join(format!(
                "vsp_bench_{}ms_r{}_{}",
                rtt_ms,
                run,
                now_unix_ms()
            ));
            let src_dir = tmp.join("src_folder");
            let host_recv = tmp.join("host_recv");
            let ctrl_recv = tmp.join("ctrl_recv");
            fs::create_dir_all(&src_dir).unwrap();
            fs::create_dir_all(&host_recv).unwrap();
            fs::create_dir_all(&ctrl_recv).unwrap();

            let payload: Vec<u8> = (0..file_size).map(|i| (i % 251) as u8).collect();
            for i in 0..file_count {
                fs::write(src_dir.join(format!("f_{i:04}.bin")), &payload).unwrap();
            }

            let server_id = VibeIdentity::generate("bench-host").unwrap();
            let client_id = VibeIdentity::generate("bench-ctrl").unwrap();
            let server_pub = server_id.ed25519_pubkey;
            let server = VibeQuicServer::bind(
                "127.0.0.1:0".parse().unwrap(),
                server_id,
                build_test_bootstrap(),
            )
            .unwrap();
            server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);
            server.set_file_transfer_dir(Some(host_recv.clone()));
            let proxy =
                UdpDelayProxy::start(server.local_addr(), Duration::from_millis(rtt_ms)).await;

            let session = StandaloneFileSession::connect(
                proxy.addr(),
                &client_id,
                server_pub,
                ControllerRoute::System,
            )
            .await
            .unwrap();

            let t0 = std::time::Instant::now();
            let (up_b, up_cnt, _) = upload_local_path_resumable(
                &session.connection,
                session.pacing.clone(),
                &src_dir,
                "",
            )
            .await
            .unwrap();
            let up_elapsed = t0.elapsed();
            assert_eq!(up_b, total_bytes);
            assert_eq!(up_cnt, file_count as u32);

            let t1 = std::time::Instant::now();
            let saved = crate::file_transfer::download_remote_item(
                &session.connection,
                server_pub,
                &host_recv.join("src_folder").to_string_lossy(),
                true,
                &ctrl_recv,
                Default::default(),
            )
            .await
            .unwrap();
            let dn_elapsed = t1.elapsed();
            assert!(saved.join("f_0499.bin").exists());

            up_times.push(up_elapsed.as_secs_f64());
            dn_times.push(dn_elapsed.as_secs_f64());
            println!(
                "[bench rtt={}ms run={}] upload={:.3}s ({:.1} KiB/s) download={:.3}s ({:.1} KiB/s)",
                rtt_ms,
                run + 1,
                up_elapsed.as_secs_f64(),
                (total_bytes as f64 / 1024.0) / up_elapsed.as_secs_f64(),
                dn_elapsed.as_secs_f64(),
                (total_bytes as f64 / 1024.0) / dn_elapsed.as_secs_f64(),
            );

            session.close();
            drop(proxy);
            let _ = fs::remove_dir_all(&tmp);
        }

        up_times.sort_by(|a, b| a.total_cmp(b));
        dn_times.sort_by(|a, b| a.total_cmp(b));
        let up_med = up_times[runs / 2];
        let dn_med = dn_times[runs / 2];
        println!(
            "[bench rtt={}ms MEDIAN] upload={:.3}s ({:.1} KiB/s) download={:.3}s ({:.1} KiB/s) | up_runs={:?} dn_runs={:?}",
            rtt_ms,
            up_med,
            (total_bytes as f64 / 1024.0) / up_med,
            dn_med,
            (total_bytes as f64 / 1024.0) / dn_med,
            up_times,
            dn_times,
        );
    }

    #[tokio::test]
    #[ignore]
    async fn bench_batch_500_files_20ms_rtt() {
        run_500_file_bench(20).await;
    }

    #[tokio::test]
    #[ignore]
    async fn bench_batch_500_files_50ms_rtt() {
        run_500_file_bench(50).await;
    }

    #[tokio::test]
    #[ignore]
    async fn bench_batch_500_files_100ms_rtt() {
        run_500_file_bench(100).await;
    }

    #[tokio::test]
    async fn batch_transfer_concurrency_outperforms_serial_by_at_least_4x() {
        // Use a 200 ms RTT (100 ms one-way, well above Windows's 15.625 ms timer tick)
        // with 24 files and 24 empty dirs (96 serial RTTs vs 15 concurrent RTT waves)
        // so network RTT cleanly dominates even under ~25-30 ms/file Windows NTFS and
        // Windows Defender overhead while keeping total test wall time ~3-4.7 s.
        let rtt = Duration::from_millis(200);
        let file_count = 24usize;
        let empty_dir_count = 24usize;
        let tmp = std::env::temp_dir().join(format!(
            "vsp_ft_conc_{}_{}",
            std::process::id(),
            next_client_transfer_id()
        ));
        let src_dir = tmp.join("batch_root");
        let host_recv = tmp.join("host_recv");
        let ctrl_recv = tmp.join("ctrl_recv");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&host_recv).unwrap();
        fs::create_dir_all(&ctrl_recv).unwrap();

        for d in 0..empty_dir_count {
            fs::create_dir_all(src_dir.join(format!("empty_dir_{d:02}"))).unwrap();
        }
        let payload: Vec<u8> = (0..4096).map(|i| (i % 251) as u8).collect();
        for f in 0..file_count {
            fs::write(src_dir.join(format!("file_{f:03}.bin")), &payload).unwrap();
        }

        let server_id = VibeIdentity::generate("conc-host").unwrap();
        let client_id = VibeIdentity::generate("conc-ctrl").unwrap();
        let server_pub = server_id.ed25519_pubkey;
        let server = VibeQuicServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            server_id,
            build_test_bootstrap(),
        )
        .unwrap();
        server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);
        server.set_file_transfer_dir(Some(host_recv.clone()));
        let proxy = UdpDelayProxy::start(server.local_addr(), rtt).await;

        let session = StandaloneFileSession::connect(
            proxy.addr(),
            &client_id,
            server_pub,
            ControllerRoute::System,
        )
        .await
        .unwrap();

        let t0 = std::time::Instant::now();
        let (up_bytes, up_files, _) =
            upload_local_path_resumable(&session.connection, session.pacing.clone(), &src_dir, "")
                .await
                .unwrap();
        assert_eq!(up_bytes, (file_count * payload.len()) as u64);
        assert_eq!(up_files, file_count as u32);

        let saved_dir = crate::file_transfer::download_remote_item(
            &session.connection,
            server_pub,
            &host_recv.join("batch_root").to_string_lossy(),
            true,
            &ctrl_recv,
            Default::default(),
        )
        .await
        .unwrap();
        let total_elapsed = t0.elapsed();

        for d in 0..empty_dir_count {
            assert!(
                host_recv
                    .join(format!("batch_root/empty_dir_{d:02}"))
                    .is_dir()
            );
            assert!(saved_dir.join(format!("empty_dir_{d:02}")).is_dir());
        }
        for f in 0..file_count {
            assert_eq!(
                fs::read(host_recv.join(format!("batch_root/file_{f:03}.bin"))).unwrap(),
                payload
            );
            assert_eq!(
                fs::read(saved_dir.join(format!("file_{f:03}.bin"))).unwrap(),
                payload
            );
        }

        // Serial floor uses the actual effective RTT measured through UdpDelayProxy
        // (immune to Windows 15.625 ms timer quantization):
        // (24 mkdir * 1 RTT + 24 uploads * 2 RTT + 24 downloads * 1 RTT) = 96 RTTs.
        let effective_rtt = proxy.measured_rtt().max(rtt);
        let serial_floor =
            effective_rtt * (empty_dir_count as u32 + 2 * file_count as u32 + file_count as u32);
        let speedup = serial_floor.as_secs_f64() / total_elapsed.as_secs_f64();
        println!(
            "[batch_concurrency] nominal_rtt={:?} effective_rtt={:?} quinn_rtt={:?} serial_floor={:?} elapsed={:?} speedup={:.2}x",
            rtt,
            effective_rtt,
            session.connection.rtt(),
            serial_floor,
            total_elapsed,
            speedup,
        );
        assert!(
            total_elapsed * 4 < serial_floor,
            "expected >= 4x speedup over serial floor {:?} (effective_rtt {:?}), got {:?} ({:.2}x)",
            serial_floor,
            effective_rtt,
            total_elapsed,
            speedup
        );

        session.close();
        drop(proxy);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn host_completion_notice_waits_for_large_file_commit() {
        let tmp = std::env::temp_dir().join(format!(
            "vsp_ft_order_{}_{}",
            std::process::id(),
            next_client_transfer_id()
        ));
        let src_dir = tmp.join("order_batch");
        let host_recv = tmp.join("host_recv");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&host_recv).unwrap();

        let large_data: Vec<u8> = (0..(2 * 1024 * 1024)).map(|i| (i % 251) as u8).collect();
        let tiny_data: Vec<u8> = vec![0xAB; 1024];
        fs::write(src_dir.join("00_large.bin"), &large_data).unwrap();
        for i in 0..20 {
            fs::write(src_dir.join(format!("tiny_{i:02}.bin")), &tiny_data).unwrap();
        }

        let server_id = VibeIdentity::generate("order-host").unwrap();
        let client_id = VibeIdentity::generate("order-ctrl").unwrap();
        let server_pub = server_id.ed25519_pubkey;
        let server = Arc::new(
            VibeQuicServer::bind(
                "127.0.0.1:0".parse().unwrap(),
                server_id,
                build_test_bootstrap(),
            )
            .unwrap(),
        );
        server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);
        server.set_file_transfer_dir(Some(host_recv.clone()));
        let proxy = UdpDelayProxy::start(server.local_addr(), Duration::from_millis(10)).await;

        let session = StandaloneFileSession::connect(
            proxy.addr(),
            &client_id,
            server_pub,
            ControllerRoute::System,
        )
        .await
        .unwrap();

        let large_dst = host_recv.join("order_batch/00_large.bin");
        let stop_poll = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_poll_c = stop_poll.clone();
        let server_c = server.clone();
        let large_dst_c = large_dst.clone();
        let host_recv_c = host_recv.clone();

        let monitor = tokio::spawn(async move {
            let mut completed_count = 0usize;
            loop {
                while let Some(notice) = server_c.pop_file_notice() {
                    if notice.kind == NOTICE_KIND_COMPLETED {
                        completed_count += 1;
                        assert!(
                            large_dst_c.exists(),
                            "NOTICE_KIND_COMPLETED emitted before 2 MiB file existed at final path"
                        );
                        assert_eq!(
                            fs::metadata(&large_dst_c).unwrap().len(),
                            (2 * 1024 * 1024) as u64,
                            "2 MiB file incomplete when NOTICE_KIND_COMPLETED was emitted"
                        );
                        for i in 0..20 {
                            assert!(
                                host_recv_c
                                    .join(format!("order_batch/tiny_{i:02}.bin"))
                                    .exists(),
                                "tiny_{i:02}.bin missing when NOTICE_KIND_COMPLETED was emitted"
                            );
                        }
                    }
                }
                if stop_poll_c.load(Ordering::Acquire) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            completed_count
        });

        let (sent_bytes, sent_files, _) =
            upload_local_path_resumable(&session.connection, session.pacing.clone(), &src_dir, "")
                .await
                .unwrap();
        stop_poll.store(true, Ordering::Release);
        let mut completed_count = monitor.await.unwrap();
        while let Some(notice) = server.pop_file_notice() {
            if notice.kind == NOTICE_KIND_COMPLETED {
                completed_count += 1;
                assert!(large_dst.exists());
            }
        }

        assert_eq!(sent_files, 21);
        assert_eq!(sent_bytes, (large_data.len() + 20 * tiny_data.len()) as u64);
        assert_eq!(
            completed_count, 1,
            "expected exactly one host completion notice"
        );
        assert_eq!(fs::read(&large_dst).unwrap(), large_data);

        session.close();
        drop(proxy);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn download_source_deleted_mid_batch_aborts_cleanly_with_single_failed_notice() {
        let tmp = std::env::temp_dir().join(format!(
            "vsp_ft_cancel_{}_{}",
            std::process::id(),
            next_client_transfer_id()
        ));
        let host_src = tmp.join("host_src/cancel_folder");
        let ctrl_recv = tmp.join("ctrl_recv");
        fs::create_dir_all(&host_src).unwrap();
        fs::create_dir_all(&ctrl_recv).unwrap();

        let payload: Vec<u8> = (0..(128 * 1024)).map(|i| (i % 251) as u8).collect();
        for i in 0..24 {
            fs::write(host_src.join(format!("f_{i:02}.bin")), &payload).unwrap();
        }

        let server_id = VibeIdentity::generate("cancel-host").unwrap();
        let client_id = VibeIdentity::generate("cancel-ctrl").unwrap();
        let server_pub = server_id.ed25519_pubkey;
        let server = VibeQuicServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            server_id,
            build_test_bootstrap(),
        )
        .unwrap();
        server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);
        let proxy = UdpDelayProxy::start(server.local_addr(), Duration::from_millis(20)).await;

        let session = StandaloneFileSession::connect(
            proxy.addr(),
            &client_id,
            server_pub,
            ControllerRoute::System,
        )
        .await
        .unwrap();

        let notices = Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
        let notices_watch = notices.clone();
        let victim = host_src.join("f_20.bin");
        let deleter = tokio::spawn(async move {
            // Wait until walk_dir has completed and save_manifest has pushed the initial
            // NOTICE_KIND_PROGRESS, then delete a file that workers have not committed yet.
            for _ in 0..200 {
                if !notices_watch.lock().unwrap().is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            let _ = fs::remove_file(&victim);
        });

        let res = crate::file_transfer::download_remote_item(
            &session.connection,
            server_pub,
            &host_src.to_string_lossy(),
            true,
            &ctrl_recv,
            notices.clone(),
        )
        .await;
        deleter.await.unwrap();

        assert!(
            matches!(res, Err(ref e) if e.starts_with("ERR:3:")),
            "expected ERR_CODE_SOURCE_DELETED (ERR:3:), got {:?}",
            res
        );

        let drained: Vec<_> = notices.lock().unwrap().drain(..).collect();
        let failed_count = drained
            .iter()
            .filter(|n| n.kind == NOTICE_KIND_FAILED)
            .count();
        let completed_count = drained
            .iter()
            .filter(|n| n.kind == NOTICE_KIND_COMPLETED)
            .count();
        assert_eq!(
            failed_count, 1,
            "expected exactly one NOTICE_KIND_FAILED, got {failed_count}"
        );
        assert_eq!(
            completed_count, 0,
            "must not emit NOTICE_KIND_COMPLETED on failure"
        );

        let leftover_staging: Vec<_> = fs::read_dir(&ctrl_recv)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with(".vsp_part_"))
            .collect();
        assert!(
            leftover_staging.is_empty(),
            "expected cleaned staging files on ERR_CODE_SOURCE_DELETED, found {:?}",
            leftover_staging
        );

        session.close();
        drop(proxy);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn client_transfer_ids_are_strictly_monotonic_and_unique() {
        let mut prev = next_client_transfer_id();
        assert!(prev > 0);
        for _ in 0..1024 {
            let cur = next_client_transfer_id();
            assert!(cur > prev, "transfer_id must be strictly increasing");
            prev = cur;
        }
    }
}
