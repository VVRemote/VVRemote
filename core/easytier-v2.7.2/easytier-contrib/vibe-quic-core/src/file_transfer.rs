//! Server-side bidirectional QUIC stream handlers (`vsp.file.v1` & `vibe-file/1`) and
//! Host-to-Controller file/folder push dispatcher.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use prost::Message;
use quinn::{Connection, RecvStream, SendStream};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::channels::{
    CHANNEL_FILE, EXT_FRAME_FILE, FileTransferMessage, SCAVENGER_FILE_STREAM_PRIORITY,
    read_channel_open_header, recv_extension_message_raw, send_extension_message,
};
use crate::crypto_pair::DeviceGrant;
use crate::protocol::{
    FRAME_SESSION_CONTROL, NOTICE_HOST_FILE_OFFER, PERM_FILE, SessionControlNotice,
    write_control_frame,
};
use crate::server::VibeServerState;

pub(crate) mod source;
pub(crate) mod staging;

use source::{SendFailure, Source};
use staging::StagedFile;

pub use crate::file_transfer_batch::*;
pub use crate::file_transfer_client::*;
pub use crate::file_transfer_fs::*;

pub const FILE_CHUNK_BYTES: usize = 64 * 1024;

pub const ACTION_LIST_DIR_REQ: u32 = 10;
pub const ACTION_LIST_DIR_RESP: u32 = 11;
pub const ACTION_WALK_DIR_REQ: u32 = 12;
pub const ACTION_WALK_DIR_RESP: u32 = 13;
pub const ACTION_MKDIR_REQ: u32 = 14;
pub const ACTION_DOWNLOAD_REQ: u32 = 15;
pub const ACTION_DOWNLOAD_META: u32 = 16;
pub const ACTION_DOWNLOAD_CHUNK: u32 = 17;
pub const ACTION_DOWNLOAD_EOF: u32 = 18;
pub const ACTION_UPLOAD_OPEN: u32 = 19;
pub const ACTION_UPLOAD_RESUME_ACK: u32 = 20;
pub const ACTION_UPLOAD_CHUNK: u32 = 21;
pub const ACTION_UPLOAD_COMMIT: u32 = 22;
pub const ACTION_UPLOAD_ABORT: u32 = 23;
pub const ACTION_OK: u32 = 24;
pub const ACTION_ERROR: u32 = 25;

pub const ERR_CODE_GENERIC: u64 = 1;
pub const ERR_CODE_PERMISSION: u64 = 2;
pub const ERR_CODE_SOURCE_DELETED: u64 = 3;
pub const ERR_CODE_SOURCE_MODIFIED: u64 = 4;
pub const ERR_CODE_DISK_IO: u64 = 5;

pub const NOTICE_KIND_PROGRESS: u32 = 1;
pub const NOTICE_KIND_COMPLETED: u32 = 2;
pub const NOTICE_KIND_FAILED: u32 = 3;

#[derive(Debug, Default, Serialize, Deserialize)]
struct UploadOpenSpec {
    #[serde(default)]
    base_dir: String,
    #[serde(default)]
    rel_path: String,
    #[serde(default)]
    fp_hex: String,
    #[serde(default)]
    batch_title: String,
    #[serde(default)]
    batch_id: u64,
    #[serde(default)]
    batch_idx: u32,
    #[serde(default)]
    batch_total: u32,
    #[serde(default)]
    batch_done_bytes: u64,
    #[serde(default)]
    batch_total_bytes: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct DownloadReqSpec {
    #[serde(default)]
    path: String,
    #[serde(default)]
    offer_id: u64,
    #[serde(default)]
    resume_offset: u64,
}

pub(crate) async fn send_file_msg(tx: &mut SendStream, msg: &FileTransferMessage) -> Result<(), String> {
    send_extension_message(tx, EXT_FRAME_FILE, msg).await
}

// A cancelled download (including a directory listing) should leave the
// shared budget queue as soon as the receiver drops its stream.
async fn wait_for_download(
    tx: &SendStream, pacing: &crate::congestion::SharedGccPacingHandle, bytes: usize,
) -> Result<(), String> {
    tokio::select! {
        biased;
        () = pacing.wait_for_file_budget(bytes) => Ok(()),
        _ = tx.stopped() => Err(TRANSFER_CANCELLED.into()),
    }
}

pub(crate) async fn recv_file_msg(rx: &mut RecvStream) -> Result<FileTransferMessage, String> {
    let (ty, raw) = recv_extension_message_raw(rx).await?;
    if ty != EXT_FRAME_FILE {
        return Err("unexpected frame type on file channel".into());
    }
    FileTransferMessage::decode(raw).map_err(|e| e.to_string())
}

fn err_msg(code: u64, detail: impl Into<String>) -> FileTransferMessage {
    FileTransferMessage {
        action: ACTION_ERROR,
        chunk_offset: code,
        file_name: detail.into(),
        ..Default::default()
    }
}

fn verify_offer_access(
    hub: &HostFileHub,
    offer_id: u64,
    peer: [u8; 32],
    target: &Path,
) -> bool {
    let Some(rec) = hub.offers.get(&offer_id) else {
        return false;
    };
    if let Some(expected_peer) = rec.peer_ed25519
        && expected_peer != peer
    {
        return false;
    }
    rec.items
        .iter()
        .any(|allowed| target == allowed || target.starts_with(allowed))
}

pub(crate) async fn serve_file_connection(
    conn: &Connection,
    state: Arc<VibeServerState>,
    peer: [u8; 32],
    grant: DeviceGrant,
) -> Result<(), String> {
    if (grant.permissions_mask & PERM_FILE) == 0 {
        return Err("file transfer permission not granted".into());
    }
    loop {
        let accepted = tokio::select! {
            biased;
            _ = conn.closed() => break,
            bi = conn.accept_bi() => bi,
        };
        let Ok((mut tx, mut rx)) = accepted else { break };
        let st = state.clone();
        tokio::spawn(async move {
            if let Ok((ch, _)) = read_channel_open_header(&mut rx).await
                && ch == CHANNEL_FILE
            {
                let _ = serve_bi_stream_after_header(&mut tx, &mut rx, st, peer, grant).await;
            }
            let _ = tx.finish();
        });
    }
    Ok(())
}

pub(crate) async fn serve_bi_stream_after_header(
    tx: &mut SendStream,
    rx: &mut RecvStream,
    state: Arc<VibeServerState>,
    peer: [u8; 32],
    grant: DeviceGrant,
) -> Result<(), String> {
    // QUIC priority is local to the sender, including on a peer-opened stream.
    tx.set_priority(SCAVENGER_FILE_STREAM_PRIORITY).map_err(|e| e.to_string())?;
    let current_perms = state
        .authorized_ed25519
        .get(&peer)
        .map_or(0, |g| g.permissions_mask & grant.permissions_mask);
    if (current_perms & PERM_FILE) == 0 {
        return send_file_msg(tx, &err_msg(ERR_CODE_PERMISSION, "file transfer permission denied")).await;
    }
    let req = recv_file_msg(rx).await?;
    state.note_device_access(peer);
    match req.action {
        ACTION_LIST_DIR_REQ => {
            let hub = state.file_hub.clone();
            let path = req.file_name;
            let res = tokio::task::spawn_blocking(move || list_directory_json(&hub, &path))
                .await
                .map_err(|e| e.to_string())?;
            match res {
                Ok(json_str) => {
                    wait_for_download(tx, &state.pacing_handle, json_str.len()).await?;
                    send_file_msg(
                        tx,
                        &FileTransferMessage {
                            transfer_id: req.transfer_id,
                            action: ACTION_LIST_DIR_RESP,
                            chunk_bytes: json_str.into_bytes(),
                            ..Default::default()
                        },
                    )
                    .await
                }
                Err((code, msg)) => send_file_msg(tx, &err_msg(code, msg)).await,
            }
        }
        ACTION_WALK_DIR_REQ => {
            let hub = state.file_hub.clone();
            let spec = req.file_name;
            let res = tokio::task::spawn_blocking(move || walk_directory_or_offer_json(&hub, &spec))
                .await
                .map_err(|e| e.to_string())?;
            match res {
                Ok(json_str) => {
                    wait_for_download(tx, &state.pacing_handle, json_str.len()).await?;
                    send_file_msg(
                        tx,
                        &FileTransferMessage {
                            transfer_id: req.transfer_id,
                            action: ACTION_WALK_DIR_RESP,
                            chunk_bytes: json_str.into_bytes(),
                            ..Default::default()
                        },
                    )
                    .await
                }
                Err((code, msg)) => send_file_msg(tx, &err_msg(code, msg)).await,
            }
        }
        ACTION_MKDIR_REQ => {
            let spec: UploadOpenSpec = serde_json::from_str(&req.file_name).unwrap_or_default();
            let Some(rel) = sanitize_relative_transfer_path(&spec.rel_path) else {
                return send_file_msg(tx, &err_msg(ERR_CODE_GENERIC, "invalid relative folder path")).await;
            };
            let hub = state.file_hub.clone();
            let res = tokio::task::spawn_blocking(move || {
                let base = if spec.base_dir.trim().is_empty() {
                    hub.effective_default_dir()
                } else {
                    PathBuf::from(spec.base_dir.trim())
                };
                fs::create_dir_all(base.join(rel))
            })
            .await
            .map_err(|e| e.to_string())?;
            match res {
                Ok(()) => {
                    send_file_msg(
                        tx,
                        &FileTransferMessage {
                            action: ACTION_OK,
                            ..Default::default()
                        },
                    )
                    .await
                }
                Err(e) => send_file_msg(tx, &err_msg(ERR_CODE_DISK_IO, e.to_string())).await,
            }
        }
        ACTION_DOWNLOAD_REQ => handle_download_stream(tx, state, peer, req).await,
        ACTION_UPLOAD_OPEN => handle_upload_stream(tx, rx, state, peer, req).await,
        _ => send_file_msg(tx, &err_msg(ERR_CODE_GENERIC, "unknown file action")).await,
    }
}

async fn handle_download_stream(
    tx: &mut SendStream,
    state: Arc<VibeServerState>,
    peer: [u8; 32],
    req: FileTransferMessage,
) -> Result<(), String> {
    let spec: DownloadReqSpec = serde_json::from_str(&req.file_name).unwrap_or(DownloadReqSpec {
        path: req.file_name.clone(),
        offer_id: 0,
        resume_offset: req.chunk_offset,
    });
    let target = PathBuf::from(spec.path.trim());
    if spec.offer_id > 0 && !verify_offer_access(&state.file_hub, spec.offer_id, peer, &target) {
        return send_file_msg(tx, &err_msg(ERR_CODE_PERMISSION, "unauthorized offer path")).await;
    }

    let source = match Source::open(target).await {
        Ok(source) => source,
        Err(code) => return send_file_msg(tx, &err_msg(code, "source file unavailable")).await,
    };
    let (cur_size, cur_mtime_ms, cur_fp) = (source.size, source.mtime_ms, source.fingerprint);

    let can_resume = spec.resume_offset > 0
        && spec.resume_offset <= cur_size
        && req.total_bytes == cur_size
        && req.sha256.as_slice() == cur_fp.as_slice();
    let start_offset = if can_resume { spec.resume_offset } else { 0 };
    let restarted = spec.resume_offset > 0 && !can_resume;

    send_file_msg(
        tx,
        &FileTransferMessage {
            transfer_id: req.transfer_id,
            action: ACTION_DOWNLOAD_META,
            file_name: json!({"mtime_ms": cur_mtime_ms, "restarted": restarted}).to_string(),
            total_bytes: cur_size,
            chunk_offset: start_offset,
            sha256: cur_fp.to_vec(),
            chunk_bytes: Vec::new(),
        },
    )
    .await?;

    match source.send(
        tx,
        &state.pacing_handle,
        ACTION_DOWNLOAD_CHUNK,
        req.transfer_id,
        start_offset,
        None,
    ).await {
        Err(SendFailure::Stopped { .. }) => return Err(TRANSFER_CANCELLED.into()),
        Err(SendFailure::Stream(message)) => return Err(message),
        Err(SendFailure::Source(code)) => {
            let detail = match code {
                ERR_CODE_SOURCE_DELETED => "source deleted during transfer",
                ERR_CODE_SOURCE_MODIFIED => "source modified during transfer",
                _ => "source read failed",
            };
            return send_file_msg(tx, &err_msg(code, detail)).await;
        }
        Ok(()) => {}
    }
    send_file_msg(
        tx,
        &FileTransferMessage {
            transfer_id: req.transfer_id,
            action: ACTION_DOWNLOAD_EOF,
            total_bytes: cur_size,
            chunk_offset: cur_size,
            sha256: cur_fp.to_vec(),
            ..Default::default()
        },
    )
    .await
}

async fn handle_upload_stream(
    tx: &mut SendStream,
    rx: &mut RecvStream,
    state: Arc<VibeServerState>,
    peer: [u8; 32],
    open_req: FileTransferMessage,
) -> Result<(), String> {
    let spec: UploadOpenSpec = serde_json::from_str(&open_req.file_name).unwrap_or(UploadOpenSpec {
        rel_path: open_req.file_name.clone(),
        ..Default::default()
    });
    let Some(rel_path) = sanitize_relative_transfer_path(&spec.rel_path) else {
        return send_file_msg(tx, &err_msg(ERR_CODE_GENERIC, "invalid upload path")).await;
    };
    let expected_i64 = if open_req.chunk_offset == u64::MAX {
        -1i64
    } else {
        open_req.total_bytes as i64
    };
    let (mut part, base_dir, accepted_offset) = match StagedFile::open_upload(
        state.file_hub.clone(), peer, &spec, &rel_path, expected_i64,
    ).await {
        Ok(opened) => opened,
        Err(e) => return send_file_msg(tx, &err_msg(ERR_CODE_DISK_IO, e)).await,
    };
    let final_target = base_dir.join(&rel_path);

    send_file_msg(
        tx,
        &FileTransferMessage {
            transfer_id: open_req.transfer_id,
            action: ACTION_UPLOAD_RESUME_ACK,
            chunk_offset: accepted_offset,
            ..Default::default()
        },
    )
    .await?;

    let is_folder_batch = spec.batch_total > 1 || rel_path.components().count() > 1;
    let notice_id = if spec.batch_id != 0 {
        spec.batch_id
    } else if open_req.transfer_id != 0 {
        open_req.transfer_id
    } else {
        state.file_hub.next_transfer_id()
    };
    let display_title = if !spec.batch_title.is_empty() {
        spec.batch_title.clone()
    } else if is_folder_batch {
        rel_path
            .components()
            .next()
            .map_or_else(|| "文件夹".into(), |c| c.as_os_str().to_string_lossy().into_owned())
    } else {
        final_target
            .file_name()
            .map_or_else(|| "文件".into(), |n| n.to_string_lossy().into_owned())
    };
    let batch_root_dir = if is_folder_batch {
        rel_path
            .components()
            .next()
            .map(|c| base_dir.join(c.as_os_str()))
            .unwrap_or_else(|| base_dir.clone())
    } else {
        base_dir.clone()
    };

    let mut written = accepted_offset;
    let mut last_notice_tp = Instant::now() - Duration::from_millis(200);

    loop {
        let frame = recv_file_msg(rx).await?;
        match frame.action {
            ACTION_UPLOAD_CHUNK => {
                if frame.chunk_offset != written {
                    return send_file_msg(tx, &err_msg(ERR_CODE_GENERIC, "non-contiguous chunk offset")).await;
                }
                let n = frame.chunk_bytes.len();
                state.pacing_handle.notify_bulk_stream_activity(n);
                if n > 0 {
                    part = match part.write(frame.chunk_bytes).await {
                        Ok(next) => next,
                        Err(e) => return send_file_msg(tx, &err_msg(ERR_CODE_DISK_IO, e)).await,
                    };
                }
                written += n as u64;
                if last_notice_tp.elapsed() >= Duration::from_millis(120) {
                    last_notice_tp = Instant::now();
                    let agg_done = spec.batch_done_bytes.saturating_add(written);
                    let agg_total = if spec.batch_total_bytes > 0 {
                        spec.batch_total_bytes
                    } else {
                        open_req.total_bytes
                    };
                    state.file_hub.push_notice(HostFileNotice {
                        transfer_id: notice_id,
                        kind: NOTICE_KIND_PROGRESS,
                        is_folder: is_folder_batch,
                        title: display_title.clone(),
                        saved_path: final_target.to_string_lossy().into_owned(),
                        folder_path: batch_root_dir.to_string_lossy().into_owned(),
                        done_bytes: agg_done,
                        total_bytes: agg_total,
                        done_files: spec.batch_idx,
                        total_files: spec.batch_total.max(1),
                    });
                }
            }
            ACTION_UPLOAD_ABORT => {
                part.discard().await?;
                state.file_hub.push_notice(HostFileNotice {
                    transfer_id: notice_id,
                    kind: NOTICE_KIND_FAILED,
                    is_folder: is_folder_batch,
                    title: display_title,
                    saved_path: String::new(),
                    folder_path: base_dir.to_string_lossy().into_owned(),
                    done_bytes: written,
                    total_bytes: open_req.total_bytes,
                    done_files: spec.batch_idx,
                    total_files: spec.batch_total.max(1),
                });
                return send_file_msg(
                    tx,
                    &FileTransferMessage {
                        action: ACTION_OK,
                        ..Default::default()
                    },
                )
                .await;
            }
            ACTION_UPLOAD_COMMIT => {
                if expected_i64 >= 0 && written != expected_i64 as u64 {
                    return send_file_msg(tx, &err_msg(ERR_CODE_SOURCE_MODIFIED, "size mismatch on commit")).await;
                }
                let committed = match part.commit(final_target).await {
                    Ok(p) => p,
                    Err(e) => return send_file_msg(tx, &err_msg(ERR_CODE_DISK_IO, e)).await,
                };
                let is_batch_last = spec.batch_total <= 1 || spec.batch_idx >= spec.batch_total;
                if is_batch_last {
                    let target_s = if is_folder_batch {
                        batch_root_dir.to_string_lossy().into_owned()
                    } else {
                        committed.to_string_lossy().into_owned()
                    };
                    let agg_total = if spec.batch_total_bytes > 0 {
                        spec.batch_total_bytes
                    } else {
                        written
                    };
                    state.file_hub.push_notice(HostFileNotice {
                        transfer_id: notice_id,
                        kind: NOTICE_KIND_COMPLETED,
                        is_folder: is_folder_batch,
                        title: display_title,
                        saved_path: target_s.clone(),
                        folder_path: target_s,
                        done_bytes: agg_total,
                        total_bytes: agg_total,
                        done_files: spec.batch_total.max(1),
                        total_files: spec.batch_total.max(1),
                    });
                }
                return send_file_msg(
                    tx,
                    &FileTransferMessage {
                        transfer_id: open_req.transfer_id,
                        action: ACTION_OK,
                        file_name: committed.to_string_lossy().into_owned(),
                        total_bytes: written,
                        ..Default::default()
                    },
                )
                .await;
            }
            _ => return send_file_msg(tx, &err_msg(ERR_CODE_GENERIC, "unexpected upload frame")).await,
        }
    }
}

impl crate::server::VibeQuicServer {
    pub fn set_file_transfer_dir(&self, dir: Option<PathBuf>) {
        self.state.file_hub.set_default_dir(dir);
    }

    pub fn pop_file_notice(&self) -> Option<HostFileNotice> {
        self.state.file_hub.pop_notice()
    }

    pub async fn push_files_to_active_controller(&self, paths: Vec<PathBuf>) -> Result<u64, String> {
        if paths.is_empty() {
            return Err("未选择要发送的文件或文件夹".into());
        }
        let (conn, peer) = {
            let active = self.state.active_connection.read().unwrap();
            let Some(client) = active.as_ref().filter(|c| c.conn.close_reason().is_none()) else {
                return Err("当前没有已连接的控制端设备".into());
            };
            if (client.permissions(&self.state) & PERM_FILE) == 0 {
                return Err("当前控制端未被授予文件传输权限".into());
            }
            (client.conn.clone(), client.pubkey)
        };

        let paths_for_stat = paths.clone();
        let (valid_items, title, is_folder, total_bytes, file_count) =
            tokio::task::spawn_blocking(move || {
                let mut valid = Vec::new();
                let mut total_b = 0u64;
                let mut f_cnt = 0u32;
                let mut any_dir = false;
                for p in paths_for_stat {
                    if let Ok(meta) = fs::symlink_metadata(&p)
                        && !meta.file_type().is_symlink()
                    {
                        if meta.is_dir() {
                            any_dir = true;
                            let mut d = Vec::new();
                            let mut f = Vec::new();
                            walk_tree_recursive(&p, "r", &mut d, &mut f, &mut total_b)
                                .map_err(|(_, message)| message)?;
                            f_cnt = f_cnt.saturating_add(f.len() as u32);
                            valid.push(p);
                        } else if meta.is_file() {
                            total_b = total_b.saturating_add(meta.len());
                            f_cnt = f_cnt.saturating_add(1);
                            valid.push(p);
                        }
                    }
                }
                if valid.len() != paths.len() {
                    return Err("所选文件或文件夹已删除或无法读取，请重新选择".to_string());
                }
                let first_name = valid
                    .first()
                    .and_then(|p| p.file_name())
                    .map_or_else(|| "文件".to_string(), |n| n.to_string_lossy().into_owned());
                let summary_title = if valid.len() > 1 {
                    format!("{first_name} 等 {} 项", valid.len())
                } else {
                    first_name
                };
                Ok((valid, summary_title, any_dir || paths.len() > 1, total_b, f_cnt))
            })
            .await
            .map_err(|e| e.to_string())??;

        if valid_items.is_empty() {
            return Err("所选文件或文件夹不存在".into());
        }

        let offer_id = self.state.file_hub.next_transfer_id();
        self.state.file_hub.offers.insert(
            offer_id,
            HostPushOfferRecord {
                offer_id,
                peer_ed25519: Some(peer),
                items: valid_items,
                title: title.clone(),
                is_folder,
                total_bytes,
                file_count,
            },
        );

        let payload = json!({
            "offer_id": offer_id,
            "title": title,
            "is_folder": is_folder,
            "total_bytes": total_bytes,
            "file_count": file_count,
        })
        .to_string()
        .into_bytes();

        let notice = SessionControlNotice {
            kind: NOTICE_HOST_FILE_OFFER,
            target_max_bitrate_kbps: 0,
            ltr_slot_id: 0,
            corrupted_frame_id: 0,
            extra_payload: payload,
        };
        let (mut send, _recv) = conn.open_bi().await.map_err(|e| e.to_string())?;
        write_control_frame(&mut send, FRAME_SESSION_CONTROL, &notice).await?;
        let _ = send.finish();
        Ok(offer_id)
    }
}
