//! High-level recursive resumable file/folder upload (`upload_local_path_resumable`) and
//! Host-to-Controller push offer puller (`pull_host_offer_to_local_dir`).

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use quinn::Connection;
use serde_json::json;

use crate::channels::FileTransferMessage;
use crate::congestion::SharedGccPacingHandle;
use crate::crypto_pair::{hex_decode_32, hex_encode};
use crate::file_transfer::{
    ACTION_DOWNLOAD_CHUNK, ACTION_DOWNLOAD_EOF, ACTION_ERROR, ACTION_OK, ACTION_UPLOAD_ABORT,
    ACTION_UPLOAD_CHUNK, ACTION_UPLOAD_COMMIT, ActiveClientFileStream, ERR_CODE_SOURCE_DELETED,
    ERR_CODE_SOURCE_MODIFIED, FILE_CHUNK_BYTES, NOTICE_KIND_COMPLETED, NOTICE_KIND_FAILED,
    NOTICE_KIND_PROGRESS, client_mkdir_remote, client_open_download_stream,
    client_open_upload_stream, client_walk_dir_json, recv_file_msg, send_file_msg,
};
use crate::file_transfer_fs::{
    HostFileNotice, commit_part_to_destination, compute_file_fingerprint, now_unix_ms,
    os_default_downloads_dir, sanitize_relative_transfer_path, staging_paths, walk_tree_recursive,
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

    for empty_rel in &dirs {
        client_mkdir_remote(conn, remote_base_dir, empty_rel).await?;
    }

    let batch_id = now_unix_ms();
    let batch_total = files.len() as u32;
    let mut batch_done_bytes = 0u64;
    let mut last_saved_path = String::new();

    for (idx, item) in files.iter().enumerate() {
        let rel = item["rel"].as_str().unwrap_or("file.bin").to_string();
        let src = PathBuf::from(item["path"].as_str().unwrap_or(""));

        let mut attempt = 0u8;
        let committed_path = loop {
            attempt += 1;
            let src_for_fp = src.clone();
            let (cur_size, init_mtime_ms, cur_fp) =
                tokio::task::spawn_blocking(move || compute_file_fingerprint(&src_for_fp))
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|code| {
                        if code == ERR_CODE_SOURCE_DELETED {
                            format!("本地源文件 '{}' 已被删除", src.display())
                        } else {
                            format!("读取本地源文件 '{}' 失败", src.display())
                        }
                    })?;

            let spec = json!({
                "base_dir": remote_base_dir,
                "rel_path": rel,
                "fp_hex": hex_encode(&cur_fp),
                "batch_title": if is_folder { title.as_str() } else { "" },
                "batch_id": if is_folder { batch_id } else { 0 },
                "batch_idx": (idx as u32) + 1,
                "batch_total": batch_total,
                "batch_done_bytes": batch_done_bytes,
                "batch_total_bytes": batch_total_bytes,
            })
            .to_string();

            let stream =
                client_open_upload_stream(conn, pacing.clone(), &spec, cur_size as i64).await?;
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

            let src_for_read = src.clone();
            let mut offset = accepted_offset.min(cur_size);
            let mut mutated_mid_stream = false;

            while offset < cur_size {
                let src_step = src_for_read.clone();
                let read_off = offset;
                let step_res =
                    tokio::task::spawn_blocking(move || -> Result<Vec<u8>, u64> {
                        let meta = fs::metadata(&src_step).map_err(|e| {
                            if e.kind() == std::io::ErrorKind::NotFound {
                                ERR_CODE_SOURCE_DELETED
                            } else {
                                ERR_CODE_SOURCE_MODIFIED
                            }
                        })?;
                        let live_mtime = meta
                            .modified()
                            .ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map_or(0, |d| d.as_millis() as u64);
                        if meta.len() != cur_size
                            || (init_mtime_ms > 0 && live_mtime != init_mtime_ms)
                        {
                            return Err(ERR_CODE_SOURCE_MODIFIED);
                        }
                        let mut f = File::open(&src_step).map_err(|_| ERR_CODE_SOURCE_DELETED)?;
                        if read_off > 0 {
                            f.seek(SeekFrom::Start(read_off))
                                .map_err(|_| ERR_CODE_SOURCE_MODIFIED)?;
                        }
                        let want = ((cur_size - read_off) as usize).min(FILE_CHUNK_BYTES);
                        let mut buf = vec![0u8; want];
                        let n = f.read(&mut buf).map_err(|_| ERR_CODE_SOURCE_DELETED)?;
                        buf.truncate(n);
                        Ok(buf)
                    })
                    .await
                    .map_err(|e| e.to_string())?;

                match step_res {
                    Ok(chunk) => {
                        if chunk.is_empty() {
                            mutated_mid_stream = true;
                            break;
                        }
                        pacing.notify_bulk_stream_activity(chunk.len());
                        let n = chunk.len() as u64;
                        send_file_msg(
                            &mut tx,
                            &FileTransferMessage {
                                transfer_id,
                                action: ACTION_UPLOAD_CHUNK,
                                total_bytes: cur_size,
                                chunk_offset: offset,
                                chunk_bytes: chunk,
                                ..Default::default()
                            },
                        )
                        .await?;
                        offset += n;
                    }
                    Err(ERR_CODE_SOURCE_DELETED) => {
                        let _ = send_file_msg(
                            &mut tx,
                            &FileTransferMessage {
                                transfer_id,
                                action: ACTION_UPLOAD_ABORT,
                                ..Default::default()
                            },
                        )
                        .await;
                        let _ = tx.finish();
                        return Err(format!(
                            "本地源文件 '{}' 在传输过程中被删除",
                            src.display()
                        ));
                    }
                    Err(_) => {
                        mutated_mid_stream = true;
                        break;
                    }
                }
            }

            if mutated_mid_stream {
                let _ = send_file_msg(
                    &mut tx,
                    &FileTransferMessage {
                        transfer_id,
                        action: ACTION_UPLOAD_ABORT,
                        ..Default::default()
                    },
                )
                .await;
                let _ = tx.finish();
                if attempt >= 2 {
                    return Err(format!(
                        "本地源文件 '{}' 在传输期间持续被修改，已中止传输",
                        src.display()
                    ));
                }
                continue;
            }

            send_file_msg(
                &mut tx,
                &FileTransferMessage {
                    transfer_id,
                    action: ACTION_UPLOAD_COMMIT,
                    total_bytes: cur_size,
                    ..Default::default()
                },
            )
            .await?;
            let _ = tx.finish();
            let resp = recv_file_msg(&mut rx).await?;
            if resp.action != ACTION_OK {
                return Err(format!("远端写入失败: {}", resp.file_name));
            }
            batch_done_bytes = batch_done_bytes.saturating_add(cur_size);
            break resp.file_name;
        };
        last_saved_path = committed_path;
    }

    Ok((batch_done_bytes, batch_total, last_saved_path))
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
    save_manifest(conn, save_dir, notices, walk, offer_id, fallback_title, [0xA5u8; 32]).await
}

/// Fetch a selected item via the authenticated file channel. The local target
/// is always rooted in the controller's receive directory.
pub async fn download_remote_item(
    conn: &Connection, peer: [u8;32], remote: &str, directory: bool, save_dir: &Path,
    notices: Arc<Mutex<VecDeque<HostFileNotice>>>,
) -> Result<PathBuf,String> {
    let name = remote.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("");
    let valid = sanitize_relative_transfer_path(name).ok_or("无效的远端文件名")?;
    if remote.starts_with("offer:") || valid.components().count() != 1 { return Err("无效的文件选择".into()); }
    let mut walk = if directory {
        let json = client_walk_dir_json(conn,remote).await?;
        serde_json::from_str::<serde_json::Value>(&json).map_err(|e| e.to_string())?
    } else {
        json!({"ok":true,"is_folder":false,"root_name":name,
               "dirs":[],"files":[{"rel":name,"path":remote}]})
    };
    if walk["ok"] != true || walk["root_name"] != name || !walk["files"].is_array() {
        return Err("远端目录已变更，请刷新后重试".into());
    }
    let base = if save_dir.as_os_str().is_empty() { os_default_downloads_dir().join("VVRemote") } else { save_dir.to_owned() };
    // Never merge an incoming folder with an existing directory or follow
    // pre-existing local links. Keep a stable target across interrupted reads.
    let root = (0..=10000).map(|n| {
        if n == 0 { return name.to_owned(); }
        let (stem, ext) = if directory { (name,"") } else {
            name.rfind('.').filter(|&i| i != 0).map_or((name,""),|i|name.split_at(i))
        };
        format!("{stem} ({n}){ext}")
    }).find(|leaf| fs::symlink_metadata(base.join(leaf)).is_err()).ok_or("目标目录没有可用的文件名")?;
    let remap = |value: &mut serde_json::Value| -> Result<(),String> {
        let raw = value.as_str().ok_or("缺少相对路径")?;
        let checked = sanitize_relative_transfer_path(raw).ok_or("无效的目录项")?;
        let tail = checked.strip_prefix(&valid).map_err(|_|"目录项超出所选目录")?;
        if !directory && !tail.as_os_str().is_empty() { return Err("无效的文件路径".into()); }
        let mapped = if tail.as_os_str().is_empty() { PathBuf::from(&root) } else { Path::new(&root).join(tail) };
        *value = json!(mapped.to_string_lossy());
        Ok(())
    };
    for dir in walk["dirs"].as_array_mut().ok_or("缺少目录清单")? { remap(dir)?; }
    for file in walk["files"].as_array_mut().ok_or("缺少文件清单")? { remap(&mut file["rel"])?; }
    walk["root_name"]=json!(root);
    save_manifest(conn, &base, notices, walk, 0, root, peer).await
}

async fn save_manifest(
    conn:&Connection, save_dir:&Path, notices:Arc<Mutex<VecDeque<HostFileNotice>>>,
    walk:serde_json::Value, offer_id:u64, fallback_title:String, peer_tag:[u8;32],
) -> Result<PathBuf,String> {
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

    let base_dir = if save_dir.as_os_str().is_empty() {
        os_default_downloads_dir().join("VVRemote")
    } else {
        save_dir.to_path_buf()
    };
    let base_for_mk = base_dir.clone();
    let dirs_for_mk = dirs.clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        fs::create_dir_all(&base_for_mk).map_err(|e| e.to_string())?;
        for d in dirs_for_mk {
            if let Some(rel_s) = d.as_str()
                && let Some(clean) = sanitize_relative_transfer_path(rel_s)
            {
                fs::create_dir_all(base_for_mk.join(clean)).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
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

    let mut done_bytes_agg = 0u64;
    let mut first_committed: Option<PathBuf> = None;
    let mut last_tick = Instant::now();

    for (f_idx, f_val) in files.iter().enumerate() {
        let rel_s = f_val["rel"].as_str().unwrap_or("file.bin");
        let remote_path = f_val["path"].as_str().unwrap_or("").to_string();
        let Some(clean_rel) = sanitize_relative_transfer_path(rel_s) else {
            continue;
        };
        let target_path = base_dir.join(&clean_rel);
        let (part_path, meta_path) = staging_paths(&base_dir, &peer_tag, &target_path);

        let mut attempt = 0u8;
        let final_file = loop {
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

            let req_js = json!({
                "path": remote_path,
                "offer_id": offer_id,
                "resume_offset": resume_off,
            })
            .to_string();

            let opened = match client_open_download_stream(conn, &req_js, exp_size, &exp_fp).await {
                Ok(s) => s,
                Err(e) => {
                    if e.starts_with("ERR:3:") {
                        let _ = fs::remove_file(&part_path);
                        let _ = fs::remove_file(&meta_path);
                    }
                    push_client_notice(
                        &notices,
                        HostFileNotice {
                            transfer_id: offer_id,
                            kind: NOTICE_KIND_FAILED,
                            is_folder,
                            title: format!("{title} (源文件已删除或不可读)"),
                            saved_path: base_str.clone(),
                            folder_path: base_str.clone(),
                            done_bytes: done_bytes_agg,
                            total_bytes,
                            done_files: f_idx as u32,
                            total_files,
                        },
                    );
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

            let p_open = part_path.clone();
            let m_open = meta_path.clone();
            let fp_hex = hex_encode(&fingerprint);
            let mut part_file = Some(
                tokio::task::spawn_blocking(move || -> Result<File, String> {
                    if let Some(parent) = p_open.parent() {
                        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                    }
                    let mut f = OpenOptions::new()
                        .create(true)
                        .write(true)
                        .truncate(effective_offset == 0 || restarted)
                        .open(&p_open)
                        .map_err(|e| e.to_string())?;
                    if effective_offset > 0 && !restarted {
                        f.set_len(effective_offset).map_err(|e| e.to_string())?;
                        f.seek(SeekFrom::Start(effective_offset))
                            .map_err(|e| e.to_string())?;
                    }
                    let _ = fs::write(&m_open, format!("{file_total}|{fp_hex}"));
                    Ok(f)
                })
                .await
                .map_err(|e| e.to_string())??,
            );

            let mut cur_written = effective_offset;
            let mut need_retry_modified = false;
            loop {
                let frame = recv_file_msg(&mut rx).await?;
                match frame.action {
                    ACTION_DOWNLOAD_CHUNK => {
                        if frame.chunk_bytes.is_empty() {
                            continue;
                        }
                        let chunk = frame.chunk_bytes;
                        let n = chunk.len() as u64;
                        let mut pf = part_file.take().ok_or("missing part file")?;
                        pf = tokio::task::spawn_blocking(move || -> Result<File, String> {
                            pf.write_all(&chunk).map_err(|e| e.to_string())?;
                            Ok(pf)
                        })
                        .await
                        .map_err(|e| e.to_string())??;
                        part_file = Some(pf);
                        cur_written += n;
                        if last_tick.elapsed() >= Duration::from_millis(90) {
                            last_tick = Instant::now();
                            push_client_notice(
                                &notices,
                                HostFileNotice {
                                    transfer_id: offer_id,
                                    kind: NOTICE_KIND_PROGRESS,
                                    is_folder,
                                    title: title.clone(),
                                    saved_path: base_str.clone(),
                                    folder_path: base_str.clone(),
                                    done_bytes: done_bytes_agg.saturating_add(cur_written),
                                    total_bytes,
                                    done_files: f_idx as u32,
                                    total_files,
                                },
                            );
                        }
                    }
                    ACTION_DOWNLOAD_EOF => break,
                    ACTION_ERROR => {
                        drop(part_file.take());
                        let _ = fs::remove_file(&part_path);
                        let _ = fs::remove_file(&meta_path);
                        if frame.chunk_offset == ERR_CODE_SOURCE_MODIFIED && attempt < 2 {
                            need_retry_modified = true;
                            break;
                        }
                        let reason = if frame.chunk_offset == ERR_CODE_SOURCE_DELETED {
                            "远端源文件已被删除"
                        } else {
                            "传输中断"
                        };
                        push_client_notice(
                            &notices,
                            HostFileNotice {
                                transfer_id: offer_id,
                                kind: NOTICE_KIND_FAILED,
                                is_folder,
                                title: format!("{title} ({reason})"),
                                saved_path: base_str.clone(),
                                folder_path: base_str.clone(),
                                done_bytes: done_bytes_agg,
                                total_bytes,
                                done_files: f_idx as u32,
                                total_files,
                            },
                        );
                        return Err(format!("ERR:{}:{}", frame.chunk_offset, frame.file_name));
                    }
                    _ => return Err("unexpected download frame".into()),
                }
            }

            if need_retry_modified {
                continue;
            }
            if cur_written != file_total {
                return Err("incomplete download before EOF".into());
            }

            let p_commit = part_path.clone();
            let m_commit = meta_path.clone();
            let t_commit = target_path.clone();
            let committed = tokio::task::spawn_blocking(move || -> Result<PathBuf, String> {
                if let Some(mut pf) = part_file.take() {
                    let _ = pf.flush();
                }
                let out = commit_part_to_destination(&p_commit, &t_commit)?;
                let _ = fs::remove_file(&m_commit);
                Ok(out)
            })
            .await
            .map_err(|e| e.to_string())??;

            done_bytes_agg = done_bytes_agg.saturating_add(file_total);
            break committed;
        };

        if first_committed.is_none() {
            first_committed = Some(final_file);
        }
    }

    let final_target = if is_folder {
        sanitize_relative_transfer_path(&title)
            .and_then(|p| p.components().next().map(|c| base_dir.join(c.as_os_str())))
            .filter(|p| p.exists())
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
            done_bytes: done_bytes_agg,
            total_bytes: total_bytes.max(done_bytes_agg),
            done_files: total_files,
            total_files,
        },
    );
    Ok(final_target)
}
