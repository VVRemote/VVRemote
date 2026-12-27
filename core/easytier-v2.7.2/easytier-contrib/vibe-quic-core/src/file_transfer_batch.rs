//! High-level recursive resumable file/folder upload (`upload_local_path_resumable`) and
//! Host-to-Controller push offer puller (`pull_host_offer_to_local_dir`).

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use quinn::Connection;
use serde_json::json;
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinSet;

use crate::channels::FileTransferMessage;
use crate::congestion::SharedGccPacingHandle;
use crate::crypto_pair::{hex_decode_32, hex_encode};
use crate::file_transfer::source::{SendFailure, Source};
use crate::file_transfer::staging::StagedFile;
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

pub(crate) const BATCH_STREAM_CONCURRENCY: usize = 8;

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

    let sem = Arc::new(Semaphore::new(BATCH_STREAM_CONCURRENCY));
    let (mkdir_cancel_tx, mkdir_cancel_rx) = watch::channel(false);
    let mut mkdir_tasks: JoinSet<Result<(), String>> = JoinSet::new();
    for empty_rel in dirs {
        let permit = loop {
            tokio::select! {
                biased;
                Some(joined) = mkdir_tasks.join_next(), if !mkdir_tasks.is_empty() => {
                    match joined {
                        Ok(Ok(())) => {}
                        Ok(Err(e)) => {
                            let _ = mkdir_cancel_tx.send(true);
                            while mkdir_tasks.join_next().await.is_some() {}
                            return Err(e);
                        }
                        Err(e) => {
                            let _ = mkdir_cancel_tx.send(true);
                            while mkdir_tasks.join_next().await.is_some() {}
                            return Err(e.to_string());
                        }
                    }
                }
                permit = sem.clone().acquire_owned() => {
                    break permit.map_err(|_| "mkdir semaphore closed".to_string())?;
                }
            }
        };
        let conn = conn.clone();
        let base_dir = remote_base_dir.to_string();
        let mut cancel_rx = mkdir_cancel_rx.clone();
        mkdir_tasks.spawn(async move {
            let _permit = permit;
            if *cancel_rx.borrow() {
                return Ok(());
            }
            tokio::select! {
                biased;
                _ = wait_cancel(&mut cancel_rx) => Ok(()),
                res = client_mkdir_remote(&conn, &base_dir, &empty_rel) => res,
            }
        });
    }
    while let Some(joined) = mkdir_tasks.join_next().await {
        match joined {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                let _ = mkdir_cancel_tx.send(true);
                while mkdir_tasks.join_next().await.is_some() {}
                return Err(e);
            }
            Err(e) => {
                let _ = mkdir_cancel_tx.send(true);
                while mkdir_tasks.join_next().await.is_some() {}
                return Err(e.to_string());
            }
        }
    }

    if files.is_empty() {
        return Ok((0, 0, String::new()));
    }

    let batch_id = next_client_transfer_id();
    let batch_total = files.len() as u32;
    let batch_done_bytes = Arc::new(AtomicU64::new(0));
    let (head_files, last_slice) = files.split_at(files.len() - 1);
    let last_item = &last_slice[0];

    let (upload_cancel_tx, upload_cancel_rx) = watch::channel(false);
    let mut upload_tasks: JoinSet<Result<Option<String>, String>> = JoinSet::new();
    for (idx, item) in head_files.iter().enumerate() {
        let permit = loop {
            tokio::select! {
                biased;
                Some(joined) = upload_tasks.join_next(), if !upload_tasks.is_empty() => {
                    match joined {
                        Ok(Ok(_)) => {}
                        Ok(Err(e)) => {
                            let _ = upload_cancel_tx.send(true);
                            while upload_tasks.join_next().await.is_some() {}
                            return Err(e);
                        }
                        Err(e) => {
                            let _ = upload_cancel_tx.send(true);
                            while upload_tasks.join_next().await.is_some() {}
                            return Err(e.to_string());
                        }
                    }
                }
                permit = sem.clone().acquire_owned() => {
                    break permit.map_err(|_| "upload semaphore closed".to_string())?;
                }
            }
        };
        let conn = conn.clone();
        let pacing = pacing.clone();
        let base_dir = remote_base_dir.to_string();
        let rel = item["rel"].as_str().unwrap_or("file.bin").to_string();
        let src = PathBuf::from(item["path"].as_str().unwrap_or(""));
        let title_c = title.clone();
        let done_bytes = batch_done_bytes.clone();
        let batch_idx = (idx as u32) + 1;
        let mut cancel_rx = upload_cancel_rx.clone();
        upload_tasks.spawn(async move {
            let _permit = permit;
            upload_single_file(
                &conn,
                pacing,
                &base_dir,
                rel,
                src,
                is_folder,
                &title_c,
                batch_id,
                batch_idx,
                batch_total,
                &done_bytes,
                batch_total_bytes,
                &mut cancel_rx,
            )
            .await
        });
    }
    while let Some(joined) = upload_tasks.join_next().await {
        match joined {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => {
                let _ = upload_cancel_tx.send(true);
                while upload_tasks.join_next().await.is_some() {}
                return Err(e);
            }
            Err(e) => {
                let _ = upload_cancel_tx.send(true);
                while upload_tasks.join_next().await.is_some() {}
                return Err(e.to_string());
            }
        }
    }

    // Upload and commit the final file (batch_idx == batch_total) only after all earlier
    // files have committed, preserving host completion detection in handle_upload_stream.
    let last_rel = last_item["rel"].as_str().unwrap_or("file.bin").to_string();
    let last_src = PathBuf::from(last_item["path"].as_str().unwrap_or(""));
    let mut last_cancel_rx = upload_cancel_rx.clone();
    let last_saved_path = upload_single_file(
        conn,
        pacing,
        remote_base_dir,
        last_rel,
        last_src,
        is_folder,
        &title,
        batch_id,
        batch_total,
        batch_total,
        &batch_done_bytes,
        batch_total_bytes,
        &mut last_cancel_rx,
    )
    .await?
    .unwrap_or_default();

    Ok((
        batch_done_bytes.load(Ordering::Acquire),
        batch_total,
        last_saved_path,
    ))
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
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<Option<String>, String> {
    let mut attempt = 0u8;
    loop {
        if *cancel_rx.borrow() {
            return Ok(None);
        }
        attempt += 1;
        let source = Source::open(src.clone()).await.map_err(|code| {
            if code == ERR_CODE_SOURCE_DELETED {
                format!("本地源文件 '{}' 已被删除", src.display())
            } else {
                format!("读取本地源文件 '{}' 失败", src.display())
            }
        })?;
        if *cancel_rx.borrow() {
            drop(source);
            return Ok(None);
        }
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

        let stream = tokio::select! {
            biased;
            _ = wait_cancel(cancel_rx) => {
                drop(source);
                return Ok(None);
            }
            res = client_open_upload_stream(conn, pacing.clone(), &spec, cur_size as i64) => res?,
        };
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

        match source
            .send_cancellable(
                &mut tx,
                &pacing,
                ACTION_UPLOAD_CHUNK,
                transfer_id,
                accepted_offset,
                cancel_rx,
            )
            .await
        {
            Ok(true) => {}
            Ok(false) => return Ok(None),
            Err(failure) => {
                let code = match failure {
                    // A transport interruption keeps the partial file for resume.
                    SendFailure::Stream(message) => return Err(message),
                    SendFailure::Source(code) => code,
                };
                tokio::select! {
                    biased;
                    _ = wait_cancel(cancel_rx) => return Ok(None),
                    res = close_uncommitted_upload(&mut tx, &mut rx, transfer_id, true) => res?,
                }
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
        }

        let commit_msg = FileTransferMessage {
            transfer_id,
            action: ACTION_UPLOAD_COMMIT,
            total_bytes: cur_size,
            ..Default::default()
        };
        tokio::select! {
            biased;
            _ = wait_cancel(cancel_rx) => return Ok(None),
            res = send_file_msg(&mut tx, &commit_msg) => res?,
        }
        let _ = tx.finish();
        let resp = tokio::select! {
            biased;
            _ = wait_cancel(cancel_rx) => return Ok(None),
            res = recv_file_msg(&mut rx) => res?,
        };
        if resp.action != ACTION_OK {
            return Err(format!("远端写入失败: {}", resp.file_name));
        }
        batch_done_bytes.fetch_add(cur_size, Ordering::AcqRel);
        return Ok(Some(resp.file_name));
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
    save_manifest(conn, &base, notices, walk, 0, root, peer).await
}

async fn save_manifest(
    conn: &Connection,
    save_dir: &Path,
    notices: Arc<Mutex<VecDeque<HostFileNotice>>>,
    walk: serde_json::Value,
    offer_id: u64,
    fallback_title: String,
    peer_tag: [u8; 32],
) -> Result<PathBuf, String> {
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

    let done_bytes_agg = Arc::new(AtomicU64::new(0));
    let done_files_agg = Arc::new(AtomicU32::new(0));
    let progress_gate = Arc::new(Mutex::new((Instant::now(), 0u64)));
    let sem = Arc::new(Semaphore::new(BATCH_STREAM_CONCURRENCY));
    let (cancel_tx, cancel_rx) = watch::channel(DownloadCancel::None);
    let mut dl_tasks: JoinSet<Result<DownloadWorkerOutcome, DownloadWorkerError>> = JoinSet::new();
    let mut active_staging: HashMap<usize, (PathBuf, PathBuf)> = HashMap::new();
    let mut first_committed: Option<(usize, PathBuf)> = None;

    macro_rules! abort_and_fail {
        ($err:expr, $failed_title:expr, $is_source_deleted:expr) => {{
            // Signal cooperative cancellation and drain all workers WITHOUT calling
            // `abort_all()`. Aborting a Tokio task does not wait for an in-flight
            // `spawn_blocking` closure inside `StagedFile` to finish and close its
            // `std::fs::File` handle, which causes `ERROR_SHARING_VIOLATION` on
            // Windows when cleaning up `.part`/`.meta` files.
            let cancel_mode = if $is_source_deleted {
                DownloadCancel::SourceDeleted
            } else {
                DownloadCancel::Abort
            };
            let _ = cancel_tx.send(cancel_mode);
            while let Some(joined) = dl_tasks.join_next().await {
                if let Ok(Ok(DownloadWorkerOutcome::Committed(done_idx, _))) = joined {
                    active_staging.remove(&done_idx);
                }
            }
            if $is_source_deleted {
                let to_clean: Vec<(PathBuf, PathBuf)> = active_staging.into_values().collect();
                let _ = tokio::task::spawn_blocking(move || {
                    for (part, meta) in to_clean {
                        let _ = fs::remove_file(part);
                        let _ = fs::remove_file(meta);
                    }
                })
                .await;
            }
            let failed_notice_title: String = $failed_title;
            push_client_notice(
                &notices,
                HostFileNotice {
                    transfer_id: offer_id,
                    kind: NOTICE_KIND_FAILED,
                    is_folder,
                    title: failed_notice_title,
                    saved_path: base_str.clone(),
                    folder_path: base_str.clone(),
                    done_bytes: done_bytes_agg.load(Ordering::Acquire),
                    total_bytes,
                    done_files: done_files_agg.load(Ordering::Acquire),
                    total_files,
                },
            );
            return Err($err);
        }};
    }

    for (f_idx, f_val) in files.iter().enumerate() {
        let rel_s = f_val["rel"].as_str().unwrap_or("file.bin");
        let remote_path = f_val["path"].as_str().unwrap_or("").to_string();
        let Some(clean_rel) = sanitize_relative_transfer_path(rel_s) else {
            continue;
        };
        let target_path = base_dir.join(&clean_rel);
        let (part_path, meta_path) = staging_paths(&base_dir, &peer_tag, &target_path);

        let permit = loop {
            tokio::select! {
                biased;
                Some(joined) = dl_tasks.join_next(), if !dl_tasks.is_empty() => {
                    match joined {
                        Ok(Ok(DownloadWorkerOutcome::Committed(done_idx, committed))) => {
                            active_staging.remove(&done_idx);
                            if first_committed.as_ref().is_none_or(|(prev, _)| done_idx < *prev) {
                                first_committed = Some((done_idx, committed));
                            }
                        }
                        Ok(Ok(DownloadWorkerOutcome::Cancelled)) => {}
                        Ok(Err(werr)) => {
                            abort_and_fail!(werr.err, werr.failed_title, werr.is_source_deleted);
                        }
                        Err(e) => {
                            abort_and_fail!(e.to_string(), format!("{title} (传输中断)"), false);
                        }
                    }
                }
                permit = sem.clone().acquire_owned() => {
                    break permit.map_err(|_| "download semaphore closed".to_string())?;
                }
            }
        };

        active_staging.insert(f_idx, (part_path.clone(), meta_path.clone()));
        let conn = conn.clone();
        let notices_c = notices.clone();
        let title_c = title.clone();
        let base_str_c = base_str.clone();
        let done_bytes_c = done_bytes_agg.clone();
        let done_files_c = done_files_agg.clone();
        let progress_gate_c = progress_gate.clone();
        let mut worker_cancel_rx = cancel_rx.clone();

        dl_tasks.spawn(async move {
            let _permit = permit;
            let mut attempt = 0u8;
            'attempt: loop {
                if *worker_cancel_rx.borrow() != DownloadCancel::None {
                    return Ok(DownloadWorkerOutcome::Cancelled);
                }
                attempt += 1;
                let (resume_off, exp_size, exp_fp) = {
                    let p_c = part_path.clone();
                    let m_c = meta_path.clone();
                    tokio::task::spawn_blocking(move || {
                        let cur_len = fs::metadata(&p_c).map_or(0, |m| m.len());
                        if cur_len > 0
                            && let Ok(raw_m) = fs::read_to_string(&m_c)
                            && let Some((sz_s, fp_s)) = raw_m.trim().split_once('|')
                            && let Ok(sz) = sz_s.parse::<u64>()
                            && let Ok(fp) = hex_decode_32(fp_s)
                        {
                            return (cur_len, sz, fp.to_vec());
                        }
                        (0u64, 0u64, Vec::new())
                    })
                    .await
                    .unwrap_or((0, 0, Vec::new()))
                };

                if *worker_cancel_rx.borrow() != DownloadCancel::None {
                    return Ok(DownloadWorkerOutcome::Cancelled);
                }

                let req_js = json!({
                    "path": remote_path,
                    "offer_id": offer_id,
                    "resume_offset": resume_off,
                })
                .to_string();

                let opened = tokio::select! {
                    biased;
                    _ = wait_download_cancel(&mut worker_cancel_rx) => {
                        return Ok(DownloadWorkerOutcome::Cancelled);
                    }
                    res = client_open_download_stream(&conn, &req_js, exp_size, &exp_fp) => {
                        match res {
                            Ok(s) => s,
                            Err(e) => {
                                let is_deleted = e.starts_with("ERR:3:");
                                if is_deleted {
                                    let (part, meta) = (part_path.clone(), meta_path.clone());
                                    let _ = tokio::task::spawn_blocking(move || {
                                        let _ = fs::remove_file(part);
                                        let _ = fs::remove_file(meta);
                                    })
                                    .await;
                                }
                                return Err(DownloadWorkerError {
                                    err: e,
                                    failed_title: format!("{title_c} (源文件已删除或不可读)"),
                                    is_source_deleted: is_deleted,
                                });
                            }
                        }
                    }
                };

                if *worker_cancel_rx.borrow() != DownloadCancel::None {
                    return Ok(DownloadWorkerOutcome::Cancelled);
                }

                let ActiveClientFileStream::Download {
                    mut rx,
                    total_bytes: file_total,
                    effective_offset,
                    restarted,
                    fingerprint,
                    ..
                } = opened
                else {
                    return Err(DownloadWorkerError {
                        err: "unexpected upload stream state".into(),
                        failed_title: format!("{title_c} (传输中断)"),
                        is_source_deleted: false,
                    });
                };

                let mut part_file = StagedFile::open_download(
                    part_path.clone(),
                    meta_path.clone(),
                    effective_offset,
                    restarted,
                    file_total,
                    hex_encode(&fingerprint),
                )
                .await
                .map_err(|e| DownloadWorkerError {
                    err: e,
                    failed_title: format!("{title_c} (传输中断)"),
                    is_source_deleted: false,
                })?;

                let cancel = *worker_cancel_rx.borrow();
                match cancel {
                    DownloadCancel::None => {}
                    DownloadCancel::SourceDeleted => {
                        let _ = part_file.discard().await;
                        return Ok(DownloadWorkerOutcome::Cancelled);
                    }
                    DownloadCancel::Abort => {
                        drop(part_file);
                        return Ok(DownloadWorkerOutcome::Cancelled);
                    }
                }

                let mut cur_written = effective_offset;
                let mut worker_added = effective_offset;
                if effective_offset > 0 {
                    done_bytes_c.fetch_add(effective_offset, Ordering::AcqRel);
                }

                loop {
                    let frame = tokio::select! {
                        biased;
                        mode = wait_download_cancel(&mut worker_cancel_rx) => {
                            if mode == DownloadCancel::SourceDeleted {
                                let _ = part_file.discard().await;
                            } else {
                                drop(part_file);
                            }
                            return Ok(DownloadWorkerOutcome::Cancelled);
                        }
                        res = recv_file_msg(&mut rx) => res.map_err(|e| DownloadWorkerError {
                            err: e,
                            failed_title: format!("{title_c} (传输中断)"),
                            is_source_deleted: false,
                        })?,
                    };
                    match frame.action {
                        ACTION_DOWNLOAD_CHUNK => {
                            if frame.chunk_bytes.is_empty() {
                                continue;
                            }
                            let n = frame.chunk_bytes.len() as u64;
                            part_file = part_file.write(frame.chunk_bytes).await.map_err(|e| {
                                DownloadWorkerError {
                                    err: e,
                                    failed_title: format!("{title_c} (传输中断)"),
                                    is_source_deleted: false,
                                }
                            })?;
                            let cancel = *worker_cancel_rx.borrow();
                            match cancel {
                                DownloadCancel::None => {}
                                DownloadCancel::SourceDeleted => {
                                    let _ = part_file.discard().await;
                                    return Ok(DownloadWorkerOutcome::Cancelled);
                                }
                                DownloadCancel::Abort => {
                                    drop(part_file);
                                    return Ok(DownloadWorkerOutcome::Cancelled);
                                }
                            }
                            cur_written += n;
                            worker_added += n;
                            let cur_done = done_bytes_c.fetch_add(n, Ordering::AcqRel) + n;
                            let mut tick = progress_gate_c.lock().unwrap();
                            if tick.0.elapsed() >= Duration::from_millis(90) {
                                tick.0 = Instant::now();
                                let reported_bytes = cur_done.max(tick.1);
                                tick.1 = reported_bytes;
                                let done_files = done_files_c.load(Ordering::Acquire);
                                push_client_notice(
                                    &notices_c,
                                    HostFileNotice {
                                        transfer_id: offer_id,
                                        kind: NOTICE_KIND_PROGRESS,
                                        is_folder,
                                        title: title_c.clone(),
                                        saved_path: base_str_c.clone(),
                                        folder_path: base_str_c.clone(),
                                        done_bytes: reported_bytes,
                                        total_bytes,
                                        done_files,
                                        total_files,
                                    },
                                );
                            }
                        }
                        ACTION_DOWNLOAD_EOF => break,
                        ACTION_ERROR => {
                            let _ = part_file.discard().await;
                            if worker_added > 0 {
                                done_bytes_c.fetch_sub(worker_added, Ordering::AcqRel);
                            }
                            if frame.chunk_offset == ERR_CODE_SOURCE_MODIFIED && attempt < 2 {
                                if *worker_cancel_rx.borrow() != DownloadCancel::None {
                                    return Ok(DownloadWorkerOutcome::Cancelled);
                                }
                                continue 'attempt;
                            }
                            let is_deleted = frame.chunk_offset == ERR_CODE_SOURCE_DELETED;
                            let reason = if is_deleted {
                                "远端源文件已被删除"
                            } else {
                                "传输中断"
                            };
                            return Err(DownloadWorkerError {
                                err: format!("ERR:{}:{}", frame.chunk_offset, frame.file_name),
                                failed_title: format!("{title_c} ({reason})"),
                                is_source_deleted: is_deleted,
                            });
                        }
                        _ => {
                            return Err(DownloadWorkerError {
                                err: "unexpected download frame".into(),
                                failed_title: format!("{title_c} (传输中断)"),
                                is_source_deleted: false,
                            });
                        }
                    }
                }

                if cur_written != file_total {
                    return Err(DownloadWorkerError {
                        err: "incomplete download before EOF".into(),
                        failed_title: format!("{title_c} (传输中断)"),
                        is_source_deleted: false,
                    });
                }
                let cancel = *worker_cancel_rx.borrow();
                match cancel {
                    DownloadCancel::None => {}
                    DownloadCancel::SourceDeleted => {
                        let _ = part_file.discard().await;
                        return Ok(DownloadWorkerOutcome::Cancelled);
                    }
                    DownloadCancel::Abort => {
                        drop(part_file);
                        return Ok(DownloadWorkerOutcome::Cancelled);
                    }
                }
                let committed = part_file.commit(target_path.clone()).await.map_err(|e| {
                    DownloadWorkerError {
                        err: e,
                        failed_title: format!("{title_c} (传输中断)"),
                        is_source_deleted: false,
                    }
                })?;
                done_files_c.fetch_add(1, Ordering::AcqRel);
                return Ok(DownloadWorkerOutcome::Committed(f_idx, committed));
            }
        });
    }

    while let Some(joined) = dl_tasks.join_next().await {
        match joined {
            Ok(Ok(DownloadWorkerOutcome::Committed(done_idx, committed))) => {
                active_staging.remove(&done_idx);
                if first_committed
                    .as_ref()
                    .is_none_or(|(prev, _)| done_idx < *prev)
                {
                    first_committed = Some((done_idx, committed));
                }
            }
            Ok(Ok(DownloadWorkerOutcome::Cancelled)) => {}
            Ok(Err(werr)) => {
                abort_and_fail!(werr.err, werr.failed_title, werr.is_source_deleted);
            }
            Err(e) => {
                abort_and_fail!(e.to_string(), format!("{title} (传输中断)"), false);
            }
        }
    }

    let final_done_bytes = done_bytes_agg.load(Ordering::Acquire);
    let final_target = if is_folder {
        let candidate = sanitize_relative_transfer_path(&title)
            .and_then(|p| p.components().next().map(|c| base_dir.join(c.as_os_str())));
        tokio::task::spawn_blocking(move || candidate.filter(|p| p.exists()))
            .await
            .map_err(|e| e.to_string())?
            .unwrap_or_else(|| base_dir.clone())
    } else {
        first_committed
            .map(|(_, path)| path)
            .unwrap_or_else(|| base_dir.clone())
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

async fn wait_cancel(rx: &mut watch::Receiver<bool>) {
    let _ = rx.wait_for(|&c| c).await;
}

async fn wait_download_cancel(rx: &mut watch::Receiver<DownloadCancel>) -> DownloadCancel {
    rx.wait_for(|&c| c != DownloadCancel::None)
        .await
        .map(|r| *r)
        .unwrap_or(DownloadCancel::Abort)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DownloadCancel {
    None,
    Abort,
    SourceDeleted,
}

enum DownloadWorkerOutcome {
    Committed(usize, PathBuf),
    Cancelled,
}

struct DownloadWorkerError {
    err: String,
    failed_title: String,
    is_source_deleted: bool,
}
