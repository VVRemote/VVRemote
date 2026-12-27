//! Server-side bidirectional QUIC stream handlers (`vsp.file.v1` & `vibe-file/1`) and
//! Host-to-Controller file/folder push dispatcher.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use prost::Message;
use quinn::{Connection, RecvStream, SendStream};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::channels::{
    CHANNEL_FILE, EXT_FRAME_FILE, FileTransferMessage, read_channel_open_header,
    recv_extension_message_raw, send_extension_message,
};
use crate::crypto_pair::DeviceGrant;
use crate::protocol::{
    FRAME_SESSION_CONTROL, NOTICE_HOST_FILE_OFFER, PERM_FILE, SessionControlNotice,
    write_control_frame,
};
use crate::server::VibeServerState;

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

#[derive(Debug, Serialize, Deserialize)]
struct StagingMeta {
    size: i64,
    fp_hex: String,
    updated_ms: u64,
}

pub(crate) async fn send_file_msg(tx: &mut SendStream, msg: &FileTransferMessage) -> Result<(), String> {
    send_extension_message(tx, EXT_FRAME_FILE, msg).await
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
            let base = if spec.base_dir.trim().is_empty() {
                state.file_hub.effective_default_dir()
            } else {
                PathBuf::from(spec.base_dir.trim())
            };
            let full = base.join(rel);
            let res = tokio::task::spawn_blocking(move || fs::create_dir_all(&full))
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

    let target_for_fp = target.clone();
    let fp_res = tokio::task::spawn_blocking(move || compute_file_fingerprint(&target_for_fp))
        .await
        .map_err(|e| e.to_string())?;
    let (cur_size, cur_mtime_ms, cur_fp) = match fp_res {
        Ok(v) => v,
        Err(code) => return send_file_msg(tx, &err_msg(code, "source file unavailable")).await,
    };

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

    let mut file = match File::open(&target) {
        Ok(f) => f,
        Err(_) => return send_file_msg(tx, &err_msg(ERR_CODE_SOURCE_DELETED, "source file deleted")).await,
    };
    if start_offset > 0 && file.seek(SeekFrom::Start(start_offset)).is_err() {
        return send_file_msg(tx, &err_msg(ERR_CODE_SOURCE_MODIFIED, "seek failed")).await;
    }

    let mut offset = start_offset;
    let mut buf = vec![0u8; FILE_CHUNK_BYTES];
    while offset < cur_size {
        let want = ((cur_size - offset) as usize).min(FILE_CHUNK_BYTES);
        let n = match file.read(&mut buf[..want]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => {
                return send_file_msg(tx, &err_msg(ERR_CODE_SOURCE_DELETED, "read interrupted")).await;
            }
        };
        state.pacing_handle.notify_bulk_stream_activity(n);
        send_file_msg(
            tx,
            &FileTransferMessage {
                transfer_id: req.transfer_id,
                action: ACTION_DOWNLOAD_CHUNK,
                total_bytes: cur_size,
                chunk_offset: offset,
                chunk_bytes: buf[..n].to_vec(),
                ..Default::default()
            },
        )
        .await?;
        offset += n as u64;
    }

    let target_check = target.clone();
    let post_check = tokio::task::spawn_blocking(move || compute_file_fingerprint(&target_check))
        .await
        .map_err(|e| e.to_string())?;
    match post_check {
        Err(code) => send_file_msg(tx, &err_msg(code, "source deleted during transfer")).await,
        Ok((after_sz, after_mt, after_fp))
            if offset != cur_size
                || after_sz != cur_size
                || after_mt != cur_mtime_ms
                || after_fp != cur_fp =>
        {
            send_file_msg(
                tx,
                &err_msg(ERR_CODE_SOURCE_MODIFIED, "source modified during transfer"),
            )
            .await
        }
        Ok(_) => {
            send_file_msg(
                tx,
                &FileTransferMessage {
                    transfer_id: req.transfer_id,
                    action: ACTION_DOWNLOAD_EOF,
                    total_bytes: cur_size,
                    chunk_offset: offset,
                    sha256: cur_fp.to_vec(),
                    ..Default::default()
                },
            )
            .await
        }
    }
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
    let base_dir = if spec.base_dir.trim().is_empty() {
        state.file_hub.effective_default_dir()
    } else {
        PathBuf::from(spec.base_dir.trim())
    };
    if fs::create_dir_all(&base_dir).is_err() {
        return send_file_msg(tx, &err_msg(ERR_CODE_DISK_IO, "cannot create target directory")).await;
    }

    let final_target = base_dir.join(&rel_path);
    let (part_path, meta_path) = staging_paths(&base_dir, &peer, &final_target);
    let expected_i64 = if open_req.chunk_offset == u64::MAX {
        -1i64
    } else {
        open_req.total_bytes as i64
    };

    let mut accepted_offset = 0u64;
    if expected_i64 >= 0
        && !spec.fp_hex.is_empty()
        && let Ok(meta_raw) = fs::read_to_string(&meta_path)
        && let Ok(saved_meta) = serde_json::from_str::<StagingMeta>(&meta_raw)
        && saved_meta.size == expected_i64
        && saved_meta.fp_hex == spec.fp_hex
        && let Ok(pm) = fs::metadata(&part_path)
        && pm.len() <= expected_i64 as u64
    {
        accepted_offset = pm.len();
    }

    let mut part_file = if accepted_offset > 0 {
        let mut f = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&part_path)
            .map_err(|e| e.to_string())?;
        f.seek(SeekFrom::Start(accepted_offset))
            .map_err(|e| e.to_string())?;
        f
    } else {
        let f = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&part_path)
            .map_err(|e| e.to_string())?;
        let m = StagingMeta {
            size: expected_i64,
            fp_hex: spec.fp_hex.clone(),
            updated_ms: now_unix_ms(),
        };
        if let Ok(js) = serde_json::to_string(&m) {
            let _ = fs::write(&meta_path, js);
        }
        f
    };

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
                state
                    .pacing_handle
                    .notify_bulk_stream_activity(frame.chunk_bytes.len());
                if !frame.chunk_bytes.is_empty()
                    && part_file.write_all(&frame.chunk_bytes).is_err()
                {
                    return send_file_msg(tx, &err_msg(ERR_CODE_DISK_IO, "disk write failed")).await;
                }
                written += frame.chunk_bytes.len() as u64;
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
                drop(part_file);
                let _ = fs::remove_file(&part_path);
                let _ = fs::remove_file(&meta_path);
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
                let _ = part_file.flush();
                drop(part_file);
                if expected_i64 >= 0 && written != expected_i64 as u64 {
                    return send_file_msg(tx, &err_msg(ERR_CODE_SOURCE_MODIFIED, "size mismatch on commit")).await;
                }
                let _ = fs::remove_file(&meta_path);
                let committed = match commit_part_to_destination(&part_path, &final_target) {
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
