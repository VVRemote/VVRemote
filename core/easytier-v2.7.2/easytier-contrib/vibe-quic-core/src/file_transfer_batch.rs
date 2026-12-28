//! High-level recursive resumable file/folder upload (`upload_local_path_resumable`) and
//! Host-to-Controller push offer puller (`pull_host_offer_to_local_dir`).

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use quinn::Connection;
use serde_json::json;
mod workers;
pub(crate) use workers::UploadProgress;
use workers::{BatchProgress, run_bounded};

use crate::channels::FileTransferMessage;
use crate::congestion::SharedGccPacingHandle;
use crate::crypto_pair::{hex_decode_32, hex_encode};
use crate::file_transfer::source::{SendFailure, Source};
use crate::file_transfer::staging::{PartLease, StagedFile};
use crate::file_transfer::{
    ACTION_DOWNLOAD_CHUNK, ACTION_DOWNLOAD_EOF, ACTION_ERROR, ACTION_OK, ACTION_UPLOAD_CHUNK,
    ACTION_UPLOAD_COMMIT, ActiveClientFileStream, ERR_CODE_SOURCE_DELETED,
    ERR_CODE_SOURCE_MODIFIED, NOTICE_KIND_COMPLETED, NOTICE_KIND_FAILED, NOTICE_KIND_PROGRESS,
    client_mkdir_remote, client_open_download_stream, client_open_upload_stream,
    client_walk_dir_json, close_uncommitted_upload, recv_file_msg, send_file_msg,
};
use crate::file_transfer_client::next_client_transfer_id;
use crate::file_transfer_fs::{
    HostFileNotice, os_default_downloads_dir, sanitize_relative_transfer_path, staging_paths,
    walk_tree_recursive,
};

fn push_client_notice(q: &Mutex<VecDeque<HostFileNotice>>, notice: HostFileNotice) {
    let mut guard = q.lock().unwrap();
    if notice.kind == NOTICE_KIND_PROGRESS
        && let Some(back) = guard.back_mut()
        && back.kind == NOTICE_KIND_PROGRESS
        && back.transfer_id == notice.transfer_id
    {
        *back = notice;
        return;
    }
    if guard.len() >= 64 {
        guard.pop_front();
    }
    guard.push_back(notice);
}

/// Uploads a local file or directory hierarchy over `conn` with `O(1)` head/tail SHA-256
/// breakpoint resume, empty-folder preservation, and live source modification/deletion checks.
/// Returns `(total_bytes_committed, file_count, last_remote_saved_path)`.
pub async fn upload_local_path_resumable(
    conn: &Connection,
    pacing: Arc<SharedGccPacingHandle>,
    local_path: &Path,
    remote_base_dir: &str,
) -> Result<(u64, u32, String), String> {
    upload_with_progress(conn, pacing, local_path, remote_base_dir, &|_, _| 0).await
}

pub const TRANSFER_CANCELLED: &str = "transfer cancelled";

/// Reports logical bytes sent across the complete tree, including resumed bytes.
/// Return 0 to continue, 1 to cancel and discard the current part, or 2 to
/// pause and keep it for resume. The callback must not wait for the UI.
pub(crate) async fn upload_with_progress(
    conn: &Connection,
    pacing: Arc<SharedGccPacingHandle>,
    local_path: &Path,
    remote_base_dir: &str,
    progress: &(dyn Fn(u64, u64) -> i32 + Sync),
) -> Result<(u64, u32, String), String> {
    upload_with_cancellation(
        conn, pacing, local_path, remote_base_dir, progress, std::future::pending(),
    ).await
}

/// The cancellation future also wakes stalled network reads, without polling
/// the UI or dropping a frame midway through a write. The progress callback
/// retains its existing continue (0), discard (1), and pause (2) semantics.
pub async fn upload_with_cancellation(
    conn: &Connection,
    pacing: Arc<SharedGccPacingHandle>,
    local_path: &Path,
    remote_base_dir: &str,
    progress: &(dyn Fn(u64, u64) -> i32 + Sync),
    cancellation: impl std::future::Future<Output = ()>,
) -> Result<(u64, u32, String), String> {
    let batch = BatchProgress::new(progress);
    let mut upload = std::pin::pin!(upload_tree(conn, pacing, local_path, remote_base_dir, &batch));
    tokio::select! {
        biased;
        result = &mut upload => result,
        () = cancellation => {
            // Re-poll the same workers. They own ABORT/FIN, pending frames
            // and filesystem operations, including in the single-file case.
            batch.cancel();
            upload.await
        }
    }
}

async fn upload_tree(
    conn: &Connection,
    pacing: Arc<SharedGccPacingHandle>,
    local_path: &Path,
    remote_base_dir: &str,
    batch: &BatchProgress<'_>,
) -> Result<(u64, u32, String), String> {
    let root = local_path.to_path_buf();
    let (is_folder, title, dirs, files, batch_total_bytes) =
        tokio::task::spawn_blocking(move || -> Result<_, String> {
            let meta = fs::symlink_metadata(&root)
                .map_err(|e| format!("无法读取本地路径 '{}': {e}", root.display()))?;
            if meta.file_type().is_symlink() {
                return Err("不支持直接传输符号链接".into());
            }
            let leaf = root
                .file_name()
                .map_or_else(|| "item".to_string(), |n| n.to_string_lossy().into_owned());
            if meta.is_dir() {
                let mut d = Vec::new();
                let mut f = Vec::new();
                let mut total = 0u64;
                walk_tree_recursive(&root, &leaf, &mut d, &mut f, &mut total)
                    .map_err(|(_, message)| message)?;
                Ok((true, leaf, d, f, total))
            } else if meta.is_file() {
                let sz = meta.len();
                let item = json!({
                    "rel": leaf,
                    "path": root.to_string_lossy(),
                });
                Ok((false, leaf, Vec::new(), vec![item], sz))
            } else {
                Err("不支持的本地文件类型".into())
            }
        })
        .await
        .map_err(|e| e.to_string())??;

    run_bounded(dirs.iter(), batch, |rel| async move {
        batch.check(batch_total_bytes)?;
        batch
            .network(client_mkdir_remote(conn, remote_base_dir, rel))
            .await
    })
    .await?;
    let Some((last_item, head_files)) = files.split_last() else {
        return Ok((0, 0, String::new()));
    };
    let batch_id = next_client_transfer_id();
    let batch_total = files.len() as u32;
    let committed_bytes = AtomicU64::new(0);
    let send = |(idx, item): (usize, &serde_json::Value)| {
        upload_single_file(
            conn,
            pacing.clone(),
            remote_base_dir,
            item["rel"].as_str().unwrap_or("file.bin").to_owned(),
            PathBuf::from(item["path"].as_str().unwrap_or("")),
            is_folder,
            &title,
            batch_id,
            idx as u32 + 1,
            batch_total,
            &committed_bytes,
            batch_total_bytes,
            batch,
        )
    };
    run_bounded(head_files.iter().enumerate(), batch, send).await?;
    // The host uses the last index to publish the only completion notice.
    let saved = send((head_files.len(), last_item)).await?;
    Ok((committed_bytes.load(Ordering::Relaxed), batch_total, saved))
}

#[allow(clippy::too_many_arguments)]
async fn upload_single_file(
    conn: &Connection,
    pacing: Arc<SharedGccPacingHandle>,
    remote_base_dir: &str,
    rel: String,
    src: PathBuf,
    is_folder: bool,
    title: &str,
    batch_id: u64,
    batch_idx: u32,
    batch_total: u32,
    batch_done_bytes: &AtomicU64,
    batch_total_bytes: u64,
    batch: &BatchProgress<'_>,
) -> Result<String, String> {
    let mut attempt = 0u8;
    loop {
        attempt += 1;
        batch.check(batch_total_bytes)?;
        let source = Source::open(src.clone()).await.map_err(|code| {
            if code == ERR_CODE_SOURCE_DELETED {
                format!("本地源文件 '{}' 已被删除", src.display())
            } else {
                format!("读取本地源文件 '{}' 失败", src.display())
            }
        })?;
        let cur_size = source.size;

        let spec = json!({
            "base_dir": remote_base_dir,
            "rel_path": rel,
            "fp_hex": hex_encode(&source.fingerprint),
            "batch_title": if is_folder { title } else { "" },
            "batch_id": if is_folder { batch_id } else { 0 },
            "batch_idx": batch_idx,
            "batch_total": batch_total,
            "batch_done_bytes": batch_done_bytes.load(Ordering::Acquire),
            "batch_total_bytes": batch_total_bytes,
        })
        .to_string();

        let stream = batch
            .network(client_open_upload_stream(
                conn,
                pacing.clone(),
                &spec,
                cur_size as i64,
            ))
            .await?;
        let ActiveClientFileStream::Upload {
            mut tx,
            mut rx,
            accepted_offset,
            transfer_id,
            ..
        } = stream
        else {
            return Err("unexpected download stream state".into());
        };

        let mut progress = UploadProgress::new(batch, batch_total_bytes);
        if let Err(failure) = source
            .send(
                &mut tx,
                &pacing,
                ACTION_UPLOAD_CHUNK,
                transfer_id,
                accepted_offset,
                Some(&mut progress),
            )
            .await
        {
            progress.rollback();
            let code = match failure {
                SendFailure::Stopped { discard } => {
                    close_uncommitted_upload(&mut tx, &mut rx, transfer_id, discard).await?;
                    return Err(TRANSFER_CANCELLED.into());
                }
                // A transport interruption keeps the partial file for resume.
                SendFailure::Stream(message) => return Err(message),
                SendFailure::Source(code) => code,
            };
            close_uncommitted_upload(&mut tx, &mut rx, transfer_id, true).await?;
            if code == ERR_CODE_SOURCE_DELETED {
                return Err(format!("本地源文件 '{}' 在传输过程中被删除", src.display()));
            }
            if code != ERR_CODE_SOURCE_MODIFIED {
                return Err(format!("读取本地源文件 '{}' 失败", src.display()));
            }
            if attempt >= 2 {
                return Err(format!(
                    "本地源文件 '{}' 在传输期间持续被修改，已中止传输",
                    src.display()
                ));
            }
            continue;
        }

        batch
            .network(send_file_msg(
                &mut tx,
                &FileTransferMessage {
                    transfer_id,
                    action: ACTION_UPLOAD_COMMIT,
                    total_bytes: cur_size,
                    ..Default::default()
                },
            ))
            .await?;
        let _ = tx.finish();
        let resp = batch.network(recv_file_msg(&mut rx)).await?;
        if resp.action != ACTION_OK {
            return Err(format!("远端写入失败: {}", resp.file_name));
        }
        batch_done_bytes.fetch_add(cur_size, Ordering::AcqRel);
        return Ok(resp.file_name);
    }
}

/// Pulls a Host-pushed `NOTICE_HOST_FILE_OFFER` JSON payload into `save_dir` with full folder
/// structure preservation, breakpoint `.part` staging, source-modified reset, source-deleted
/// cleanup, and `HostFileNotice` progress/completion notifications for desktop toast UI.
pub async fn pull_host_offer_to_local_dir(
    conn: &Connection,
    offer_json: &str,
    save_dir: &Path,
    notices: Arc<Mutex<VecDeque<HostFileNotice>>>,
) -> Result<PathBuf, String> {
    let parsed: serde_json::Value =
        serde_json::from_str(offer_json).map_err(|e| format!("invalid offer json: {e}"))?;
    let offer_id = parsed["offer_id"].as_u64().unwrap_or(0);
    if offer_id == 0 {
        return Err("missing offer_id".into());
    }
    let fallback_title = parsed["title"].as_str().unwrap_or("接收文件").to_string();

    let walk_raw = client_walk_dir_json(conn, &format!("offer:{offer_id}")).await?;
    let walk: serde_json::Value =
        serde_json::from_str(&walk_raw).map_err(|e| format!("invalid offer walk: {e}"))?;
    save_manifest(
        conn,
        save_dir,
        notices,
        walk,
        offer_id,
        fallback_title,
        [0xA5u8; 32],
        &|_, _| 0,
    )
    .await
}

fn download_dir(dir: PathBuf) -> PathBuf {
    if dir.as_os_str().is_empty() {
        os_default_downloads_dir().join("VVRemote")
    } else {
        dir
    }
}

// Never merge a folder with an existing directory or follow local links.
// Folder lookup and the collision search can both touch remote volumes.
async fn select_download_target(
    dir: PathBuf,
    name: String,
    directory: bool,
) -> Result<(PathBuf, String), String> {
    tokio::task::spawn_blocking(move || {
        let base = download_dir(dir);
        let split = if directory {
            name.len()
        } else {
            name.rfind('.').filter(|&i| i != 0).unwrap_or(name.len())
        };
        let (stem, ext) = name.split_at(split);
        for n in 0..=10000 {
            let leaf = if n == 0 {
                name.clone()
            } else {
                format!("{stem} ({n}){ext}")
            };
            match fs::symlink_metadata(base.join(&leaf)) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((base, leaf)),
                Err(e) => return Err(e.to_string()),
                Ok(_) => {}
            }
        }
        Err("目标目录没有可用的文件名".into())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Fetch a selected item via the authenticated file channel. The local target
/// is always rooted in the controller's receive directory.
pub async fn download_remote_item(
    conn: &Connection,
    peer: [u8; 32],
    remote: &str,
    directory: bool,
    save_dir: &Path,
    notices: Arc<Mutex<VecDeque<HostFileNotice>>>,
) -> Result<PathBuf, String> {
    download_with_progress(conn, peer, remote, directory, save_dir, notices, &|_, _| 0).await
}

pub async fn download_with_progress(
    conn: &Connection,
    peer: [u8; 32],
    remote: &str,
    directory: bool,
    save_dir: &Path,
    notices: Arc<Mutex<VecDeque<HostFileNotice>>>,
    progress: &(dyn Fn(u64, u64) -> i32 + Sync),
) -> Result<PathBuf, String> {
    if progress(0, 0) != 0 {
        return Err(TRANSFER_CANCELLED.into());
    }
    let name = remote
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("");
    let valid = sanitize_relative_transfer_path(name).ok_or("无效的远端文件名")?;
    if remote.starts_with("offer:") || valid.components().count() != 1 {
        return Err("无效的文件选择".into());
    }
    let mut walk = if directory {
        let json = client_walk_dir_json(conn, remote).await?;
        serde_json::from_str::<serde_json::Value>(&json).map_err(|e| e.to_string())?
    } else {
        json!({"ok":true,"is_folder":false,"root_name":name,
               "dirs":[],"files":[{"rel":name,"path":remote}]})
    };
    if walk["ok"] != true || walk["root_name"] != name || !walk["files"].is_array() {
        return Err("远端目录已变更，请刷新后重试".into());
    }
    let (base, root) =
        select_download_target(save_dir.to_owned(), name.to_owned(), directory).await?;
    let remap = |value: &mut serde_json::Value| -> Result<(), String> {
        let raw = value.as_str().ok_or("缺少相对路径")?;
        let checked = sanitize_relative_transfer_path(raw).ok_or("无效的目录项")?;
        let tail = checked
            .strip_prefix(&valid)
            .map_err(|_| "目录项超出所选目录")?;
        if !directory && !tail.as_os_str().is_empty() {
            return Err("无效的文件路径".into());
        }
        let mapped = if tail.as_os_str().is_empty() {
            PathBuf::from(&root)
        } else {
            Path::new(&root).join(tail)
        };
        *value = json!(mapped.to_string_lossy());
        Ok(())
    };
    for dir in walk["dirs"].as_array_mut().ok_or("缺少目录清单")? {
        remap(dir)?;
    }
    for file in walk["files"].as_array_mut().ok_or("缺少文件清单")? {
        remap(&mut file["rel"])?;
    }
    walk["root_name"] = json!(root);
    save_manifest(conn, &base, notices, walk, 0, root, peer, progress).await
}

#[allow(clippy::too_many_arguments)]
async fn save_manifest(
    conn: &Connection,
    save_dir: &Path,
    notices: Arc<Mutex<VecDeque<HostFileNotice>>>,
    walk: serde_json::Value,
    offer_id: u64,
    fallback_title: String,
    peer_tag: [u8; 32],
    progress: &(dyn Fn(u64, u64) -> i32 + Sync),
) -> Result<PathBuf, String> {
    if progress(0, 0) != 0 {
        return Err(TRANSFER_CANCELLED.into());
    }
    let title = walk["root_name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(&fallback_title)
        .to_string();
    let is_folder = walk["is_folder"].as_bool().unwrap_or(false);
    let total_bytes = walk["total_bytes"].as_u64().unwrap_or(0);
    let dirs = walk["dirs"].as_array().cloned().unwrap_or_default();
    let files = walk["files"].as_array().cloned().unwrap_or_default();
    let total_files = (files.len() as u32).max(1);

    let dir = save_dir.to_owned();
    let base_dir = tokio::task::spawn_blocking(move || -> Result<PathBuf, String> {
        let base = download_dir(dir);
        fs::create_dir_all(&base).map_err(|e| e.to_string())?;
        for d in dirs {
            if let Some(rel_s) = d.as_str()
                && let Some(clean) = sanitize_relative_transfer_path(rel_s)
            {
                fs::create_dir_all(base.join(clean)).map_err(|e| e.to_string())?;
            }
        }
        Ok(base)
    })
    .await
    .map_err(|e| e.to_string())??;

    let base_str = base_dir.to_string_lossy().into_owned();
    push_client_notice(
        &notices,
        HostFileNotice {
            transfer_id: offer_id,
            kind: NOTICE_KIND_PROGRESS,
            is_folder,
            title: title.clone(),
            saved_path: base_str.clone(),
            folder_path: base_str.clone(),
            done_bytes: 0,
            total_bytes,
            done_files: 0,
            total_files,
        },
    );

    let batch = BatchProgress::new(progress);
    let done_files = AtomicU32::new(0);
    let tick = Mutex::new(Instant::now());
    let mut targets = HashSet::new();
    let tasks = files
        .iter()
        .map(|file| {
            let rel = file["rel"]
                .as_str()
                .and_then(sanitize_relative_transfer_path)
                .ok_or("无效的目录项")?;
            let target = base_dir.join(rel);
            if !targets.insert(target.clone()) {
                return Err("重复的文件路径");
            }
            Ok((target, file["path"].as_str().ok_or("缺少文件路径")?))
        })
        .collect::<Result<Vec<_>, &str>>()?;
    let emit = |kind, label: String, done_bytes| {
        push_client_notice(
            &notices,
            HostFileNotice {
                transfer_id: offer_id,
                kind,
                is_folder,
                title: label,
                saved_path: base_str.clone(),
                folder_path: base_str.clone(),
                done_bytes,
                total_bytes,
                done_files: done_files.load(Ordering::Relaxed),
                total_files,
            },
        );
    };
    let update = || {
        let mut last = tick.lock().unwrap();
        if last.elapsed() >= Duration::from_millis(90) {
            *last = Instant::now();
            emit(NOTICE_KIND_PROGRESS, title.clone(), batch.high_water());
        }
    };
    let (base, tracker, update, completed) = (&base_dir, &batch, &update, &done_files);
    let first_committed = run_bounded(tasks.iter(), &batch, |(target, remote_path)| async move {
        let staged = staging_paths(base, &peer_tag, target);
        let saved = download_single_file(
            conn,
            target,
            remote_path,
            staged,
            offer_id,
            total_bytes,
            total_files == 1,
            tracker,
            update,
        )
        .await?;
        completed.fetch_add(1, Ordering::Relaxed);
        Ok(saved)
    })
    .await
    .map_err(|error| {
        let reason = if error.starts_with("ERR:3:") {
            "远端源文件已被删除"
        } else {
            "传输中断"
        };
        emit(
            NOTICE_KIND_FAILED,
            format!("{title} ({reason})"),
            batch.high_water(),
        );
        error
    })?;
    let final_done_bytes = batch.bytes();
    let final_target = if is_folder {
        let candidate = sanitize_relative_transfer_path(&title)
            .and_then(|p| p.components().next().map(|c| base_dir.join(c.as_os_str())));
        tokio::task::spawn_blocking(move || candidate.filter(|p| p.exists()))
            .await
            .map_err(|e| e.to_string())?
            .unwrap_or_else(|| base_dir.clone())
    } else {
        first_committed.unwrap_or_else(|| base_dir.clone())
    };
    let final_s = final_target.to_string_lossy().into_owned();
    let folder_s = if is_folder {
        final_s.clone()
    } else {
        final_target
            .parent()
            .unwrap_or(&base_dir)
            .to_string_lossy()
            .into_owned()
    };

    push_client_notice(
        &notices,
        HostFileNotice {
            transfer_id: offer_id,
            kind: NOTICE_KIND_COMPLETED,
            is_folder,
            title,
            saved_path: final_s,
            folder_path: folder_s,
            done_bytes: final_done_bytes,
            total_bytes: total_bytes.max(final_done_bytes),
            done_files: total_files,
            total_files,
        },
    );
    Ok(final_target)
}

#[allow(clippy::too_many_arguments)]
async fn download_single_file(
    conn: &Connection,
    target: &Path,
    remote_path: &str,
    (part_path, meta_path): (PathBuf, PathBuf),
    offer_id: u64,
    total_bytes: u64,
    single: bool,
    batch: &BatchProgress<'_>,
    update: &(dyn Fn() + Sync),
) -> Result<PathBuf, String> {
    let mut attempt = 0;
    'attempt: loop {
        batch.check(total_bytes)?;
        attempt += 1;
        let lease = PartLease::acquire(&part_path)?;
        let part = part_path.clone();
        let meta = meta_path.clone();
        let (resume_off, exp_size, exp_fp) = tokio::task::spawn_blocking(move || {
            let cur_len = fs::metadata(&part).map_or(0, |m| m.len());
            if cur_len > 0
                && let Ok(raw) = fs::read_to_string(&meta)
                && let Some((sz, fp)) = raw.trim().split_once('|')
                && let Ok(size) = sz.parse::<u64>()
                && let Ok(fp) = hex_decode_32(fp)
            {
                return (cur_len, size, fp.to_vec());
            }
            (0, 0, Vec::new())
        })
        .await
        .map_err(|e| e.to_string())?;
        let req = json!({"path": remote_path, "offer_id":offer_id, "resume_offset":resume_off})
            .to_string();
        let opened = match batch
            .network(client_open_download_stream(conn, &req, exp_size, &exp_fp))
            .await
        {
            Ok(stream) => stream,
            Err(e) => {
                // A sibling can invalidate this active resume while we await META.
                if e.starts_with("ERR:3:") || batch.stopped() == 1 {
                    tokio::task::spawn_blocking(move || {
                        let _lease = lease;
                        let _ = fs::remove_file(part_path);
                        let _ = fs::remove_file(meta_path);
                    })
                    .await
                    .map_err(|e| e.to_string())?;
                }
                return Err(e);
            }
        };
        let ActiveClientFileStream::Download {
            mut rx,
            total_bytes: file_total,
            effective_offset,
            restarted,
            fingerprint,
            ..
        } = opened
        else {
            return Err("unexpected upload stream state".into());
        };
        if effective_offset > file_total
            || effective_offset > resume_off
            || (restarted && effective_offset != 0)
        {
            return Err("invalid download offset".into());
        }
        let mut part = StagedFile::open_download(
            lease,
            part_path.clone(),
            meta_path.clone(),
            effective_offset,
            restarted,
            file_total,
            hex_encode(&fingerprint),
        )
        .await?;
        let mut written = effective_offset;
        batch.add(written);
        let total = if single { file_total } else { total_bytes };
        loop {
            let stop = batch.report(total);
            if stop != 0 {
                if stop == 1 {
                    part.discard().await?;
                }
                return Err(TRANSFER_CANCELLED.into());
            }
            let frame = match batch.network(recv_file_msg(&mut rx)).await {
                // Use the same discard/resume policy as between chunks.
                Err(_) if batch.stopped() != 0 => continue,
                result => result?,
            };
            match frame.action {
                ACTION_DOWNLOAD_CHUNK => {
                    let n = frame.chunk_bytes.len() as u64;
                    if frame.chunk_offset != written || n > file_total - written {
                        return Err("non-contiguous download".into());
                    }
                    if n != 0 {
                        part = part.write(frame.chunk_bytes).await?;
                        written += n;
                        batch.add(n);
                        update();
                    }
                }
                ACTION_DOWNLOAD_EOF => break,
                ACTION_ERROR => {
                    part.discard().await?;
                    batch.rollback(written);
                    if frame.chunk_offset == ERR_CODE_SOURCE_MODIFIED && attempt < 2 {
                        continue 'attempt;
                    }
                    return Err(format!("ERR:{}:{}", frame.chunk_offset, frame.file_name));
                }
                _ => return Err("unexpected download frame".into()),
            }
        }
        if written != file_total {
            return Err("incomplete download before EOF".into());
        }
        let stop = batch.report(total);
        if stop != 0 {
            if stop == 1 {
                part.discard().await?;
            }
            return Err(TRANSFER_CANCELLED.into());
        }
        return part.commit(target.to_owned()).await;
    }
}
