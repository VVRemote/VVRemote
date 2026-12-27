//! Client-side standalone `ALPN_VIBE_FILE` session, directory/tree RPCs, and resumable
//! upload/download stream state machines.

use std::net::SocketAddr;
use std::sync::Arc;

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
use crate::file_transfer_fs::now_unix_ms;
use crate::protocol::ALPN_VIBE_FILE;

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

    pub async fn connect_any(
        candidates: &[SocketAddr],
        identity: &VibeIdentity,
        pinned_ed25519: [u8; 32],
        route: ControllerRoute,
    ) -> Result<Self, String> {
        if crate::crypto_pair::constant_time_eq_32(&identity.ed25519_pubkey, &pinned_ed25519) {
            return Err(crate::protocol::VibeError::SelfLoopbackForbidden.to_string());
        }
        let mut unique: Vec<SocketAddr> = Vec::with_capacity(candidates.len());
        for &addr in candidates {
            if !unique.contains(&addr) {
                unique.push(addr);
            }
        }
        if unique.is_empty() {
            return Err("no candidate addresses".to_string());
        }
        tokio::time::timeout(std::time::Duration::from_millis(3_500), async {
            if unique.len() == 1 {
                Self::connect(unique[0], identity, pinned_ed25519, route).await
            } else {
                let id_owned = identity.clone();
                crate::client::race_staggered(
                    unique,
                    crate::client::CANDIDATE_STAGGER,
                    crate::client::MAX_CONCURRENT_RACE_SOCKETS,
                    move |addr| {
                        let id = id_owned.clone();
                        async move { Self::connect(addr, &id, pinned_ed25519, route).await }
                    },
                )
                .await
            }
        })
        .await
        .map_err(|_| "file session QUIC connect timed out".to_string())?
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
    let tid = now_unix_ms();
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
            transfer_id: now_unix_ms(),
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
        ACTION_DOWNLOAD_CHUNK, ACTION_DOWNLOAD_EOF, ACTION_UPLOAD_CHUNK,
        ACTION_UPLOAD_COMMIT, FILE_CHUNK_BYTES, NOTICE_KIND_COMPLETED, NOTICE_KIND_FAILED,
        NOTICE_KIND_PROGRESS, compute_file_fingerprint,
        pull_host_offer_to_local_dir, upload_local_path_resumable,
    };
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
        let session = StandaloneFileSession::connect(
            addr,
            &client_id,
            server_pub,
            ControllerRoute::System,
        )
        .await
        .unwrap();

        let roots_js = client_list_dir_json(&session.connection, "").await.unwrap();
        let roots_v: serde_json::Value = serde_json::from_str(&roots_js).unwrap();
        assert_eq!(roots_v["mode"], "roots");
        assert!(!roots_v["drives"].as_array().unwrap().is_empty());
        let downloads = tmp.join("picked");
        let folder = crate::file_transfer::download_remote_item(
            &session.connection, server_pub, &host_src.join("FolderA").to_string_lossy(),
            true, &downloads, Default::default(),
        ).await.unwrap();
        assert_eq!(fs::read(folder.join("SubB/payload.bin")).unwrap(), sample_data);
        assert!(folder.join("EmptyDir").is_dir());
        fs::write(downloads.join("payload.bin"), b"local").unwrap();
        let received = crate::file_transfer::download_remote_item(
            &session.connection, server_pub, &src_file.to_string_lossy(), false,
            &downloads, Default::default(),
        ).await.unwrap();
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
        let rejected = client_open_upload_stream(
            &session.connection, session.pacing.clone(), &invalid, 8,
        ).await;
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
            close_uncommitted_upload(tx, rx, transfer_id, false).await.unwrap();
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
            &session.connection, session.pacing.clone(), &spec_1, sample_data.len() as i64,
        ).await.unwrap();
        let ActiveClientFileStream::Upload { mut tx, mut rx, transfer_id, .. } = canceled else {
            panic!("expected upload");
        };
        send_file_msg(&mut tx, &FileTransferMessage {
            transfer_id,
            action: ACTION_UPLOAD_CHUNK,
            chunk_bytes: vec![5; 42],
            ..Default::default()
        }).await.unwrap();
        close_uncommitted_upload(&mut tx, &mut rx, transfer_id, true).await.unwrap();
        let progress = server.pop_file_notice().unwrap();
        assert_eq!((progress.kind, progress.done_bytes), (NOTICE_KIND_PROGRESS, 42));
        assert_eq!(server.pop_file_notice().unwrap().kind, NOTICE_KIND_FAILED);
        assert_eq!(fs::read(host_recv.join("UploadedFolder/Nested/data.bin")).unwrap(), sample_data);
        assert!(fs::read_dir(&host_recv).unwrap().all(|entry| {
            !entry.unwrap().file_name().to_string_lossy().starts_with(".vsp_part_")
        }));

        // 3. Resumable Download + Source Modified Reset + Source Deleted Detection
        let (orig_sz, _, orig_fp) = compute_file_fingerprint(&src_file).unwrap();
        let dl_req_resume = json!({
            "path": src_file.to_string_lossy(),
            "resume_offset": 70_000u64,
        })
        .to_string();
        let dl1 = client_open_download_stream(
            &session.connection,
            &dl_req_resume,
            orig_sz,
            &orig_fp,
        )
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
        let dl_mod = client_open_download_stream(
            &session.connection,
            &dl_req_resume,
            orig_sz,
            &orig_fp,
        )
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
        let other = json!({"offer_id": offer_id, "path": host_recv.join("UploadedFolder/Nested/data.bin")});
        let denied = client_open_download_stream(
            &stream_client.connection, &other.to_string(), 0, &[],
        ).await;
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
            client_id.ed25519_pubkey, PERM_ALL_DEFAULT & !crate::protocol::PERM_FILE,
        );
        let denied = client_open_upload_stream(
            &session.connection, session.pacing.clone(), &spec_1, sample_data.len() as i64,
        ).await;
        assert!(matches!(denied, Err(e) if e.starts_with("ERR:2:")));
        let _ = stream_client.send_graceful_teardown().await;
        session.close();
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn standalone_file_session_connect_any_races_past_blackhole_and_reuses_handle() {
        use std::time::{Duration, Instant};
        use crate::endpoint::VibeQuicServer;
        use crate::protocol::PERM_ALL_DEFAULT;
        use crate::tests::build_test_bootstrap;

        let server_id = VibeIdentity::generate("file-race-host").unwrap();
        let client_id = VibeIdentity::generate("file-race-client").unwrap();
        let server = VibeQuicServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            server_id.clone(),
            build_test_bootstrap(),
        )
        .unwrap();
        server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);

        let blackhole = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let candidates = vec![blackhole.local_addr().unwrap(), server.local_addr()];

        let started = Instant::now();
        let session = StandaloneFileSession::connect_any(
            &candidates,
            &client_id,
            server_id.ed25519_pubkey,
            ControllerRoute::System,
        )
        .await
        .expect("StandaloneFileSession::connect_any must connect via index-1 server");
        let connect_elapsed = started.elapsed();
        assert!(
            connect_elapsed < Duration::from_millis(600),
            "expected file session race within 600 ms, took {:?}",
            connect_elapsed
        );

        // Reuse the single open handle across 5 consecutive directory listings.
        for _ in 0..5 {
            let roots_js = client_list_dir_json(&session.connection, "").await.unwrap();
            let parsed: serde_json::Value = serde_json::from_str(&roots_js).unwrap();
            assert_eq!(parsed["ok"], true);
            assert_eq!(parsed["mode"], "roots");
        }
        let total_elapsed = started.elapsed();
        assert!(
            total_elapsed < Duration::from_millis(700),
            "expected connect + 5 reused listings within 700 ms, took {:?}",
            total_elapsed
        );

        session.close();
        drop(blackhole);
    }
}
