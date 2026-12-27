//! C-ABI FFI surface for VSP/1 v1.2 Bidirectional Resumable File & Folder Transfer,
//! Host-to-Controller Push Offers, and Windows/Linux Host Interactive Toast Notifications.

use std::ffi::{c_char, c_int};
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use dashmap::DashMap;
use once_cell::sync::Lazy;
use quinn::Connection;
use serde_json::json;

use crate::channels::{EXT_FRAME_FILE, FileTransferMessage, recv_extension_message_raw, send_extension_message};
use crate::congestion::SharedGccPacingHandle;
use crate::controller_route::ControllerRoute;
use crate::crypto_pair::{hex_decode_32, hex_encode};
use crate::file_transfer::{
    ACTION_DOWNLOAD_CHUNK, ACTION_DOWNLOAD_EOF, ACTION_ERROR, ACTION_OK,
    ACTION_UPLOAD_CHUNK, ACTION_UPLOAD_COMMIT, ActiveClientFileStream, ERR_CODE_SOURCE_DELETED,
    ERR_CODE_SOURCE_MODIFIED, StandaloneFileSession, client_list_dir_json, client_mkdir_remote,
    client_open_download_stream, client_open_upload_stream, client_walk_dir_json,
    close_uncommitted_upload, pull_host_offer_to_local_dir, upload_local_path_resumable,
};
use crate::phys_dns::resolve_host_bypassing_fake_ip;
use crate::{
    IDENTITIES, NEXT_HANDLE_ID, cstr_to_string, ffi_block_on, ffi_catch, get_client, get_server,
    string_to_c_ptr, vibe_runtime,
};
use prost::Message;

static FILE_SESSIONS: Lazy<DashMap<u64, Arc<StandaloneFileSession>>> = Lazy::new(DashMap::new);
static ACTIVE_FILE_STREAMS: Lazy<
    DashMap<u64, (bool, tokio::sync::Mutex<ActiveClientFileStream>)>,
> = Lazy::new(DashMap::new);
static NEXT_FILE_STREAM_ID: AtomicU64 = AtomicU64::new(1);

pub const FFI_ERR_GENERIC: i64 = -1;
pub const FFI_ERR_PERMISSION: i64 = -2;
pub const FFI_ERR_SOURCE_DELETED: i64 = -3;
pub const FFI_ERR_SOURCE_MODIFIED: i64 = -4;
pub const FFI_ERR_DISK_IO: i64 = -5;

fn map_err_string_to_ffi_code(err: &str) -> i64 {
    if let Some(rest) = err.strip_prefix("ERR:")
        && let Some((code_s, _)) = rest.split_once(':')
        && let Ok(code) = code_s.parse::<u64>()
    {
        return match code {
            2 => FFI_ERR_PERMISSION,
            v if v == ERR_CODE_SOURCE_DELETED => FFI_ERR_SOURCE_DELETED,
            v if v == ERR_CODE_SOURCE_MODIFIED => FFI_ERR_SOURCE_MODIFIED,
            5 => FFI_ERR_DISK_IO,
            _ => FFI_ERR_GENERIC,
        };
    }
    FFI_ERR_GENERIC
}

fn resolve_connection_and_pacing(
    handle: u64,
    is_stream_client: c_int,
) -> Option<(Connection, Arc<SharedGccPacingHandle>)> {
    if is_stream_client != 0 {
        let c = get_client(handle)?;
        Some((c.connection.clone(), c.pacing_handle.clone()))
    } else {
        let s = FILE_SESSIONS.get(&handle)?;
        Some((s.connection.clone(), s.pacing.clone()))
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_set_file_transfer_dir(
    server_handle: u64,
    utf8_dir: *const c_char,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        let dir = cstr_to_string(utf8_dir)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(std::path::PathBuf::from);
        srv.set_file_transfer_dir(dir);
        0
    })
}

/// Pops the next `HostFileNotice` as a UTF-8 JSON string (caller frees via `vibe_free_string`),
/// or returns `NULL` when no new notice is pending.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_pop_file_notice_json(server_handle: u64) -> *mut c_char {
    ffi_catch!(ptr::null_mut(), || {
        let Some(srv) = get_server(server_handle) else {
            return ptr::null_mut();
        };
        let Some(notice) = srv.pop_file_notice() else {
            return ptr::null_mut();
        };
        serde_json::to_string(&notice)
            .ok()
            .map_or(ptr::null_mut(), |s| string_to_c_ptr(&s))
    })
}

/// Emits a `HostFileNotice` into `server_handle` (e.g. from legacy desktop uni-stream chunks).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_emit_file_notice_json(
    server_handle: u64,
    utf8_notice_json: *const c_char,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        let Some(raw) = cstr_to_string(utf8_notice_json) else {
            return -1;
        };
        let Ok(notice) = serde_json::from_str::<crate::file_transfer::HostFileNotice>(&raw) else {
            return -1;
        };
        srv.state.file_hub.push_notice(notice);
        0
    })
}

/// Pushes a JSON array of host file/folder paths `["D:\\a.zip", "D:\\Folder"]` from the controlled
/// Host PC to the currently connected controller (`> 0` offer_id on success, `< 0` on error).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_push_files_to_controller(
    server_handle: u64,
    utf8_paths_json: *const c_char,
) -> i64 {
    ffi_catch!(-1, || {
        let Some(srv) = get_server(server_handle) else {
            return -1;
        };
        let Some(raw) = cstr_to_string(utf8_paths_json) else {
            return -1;
        };
        let Ok(list) = serde_json::from_str::<Vec<String>>(&raw) else {
            return -1;
        };
        let paths: Vec<std::path::PathBuf> = list
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(std::path::PathBuf::from)
            .collect();
        match ffi_block_on(srv.push_files_to_active_controller(paths)) {
            Ok(offer_id) => offer_id as i64,
            Err(_) => -1,
        }
    })
}

/// Pops a pending `NOTICE_HOST_FILE_OFFER` JSON string received on `client_handle`, or `NULL`.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_pop_host_file_offer_json(client_handle: u64) -> *mut c_char {
    ffi_catch!(ptr::null_mut(), || {
        let Some(client) = get_client(client_handle) else {
            return ptr::null_mut();
        };
        let maybe = client.host_file_offers_q.lock().unwrap().pop_front();
        maybe.map_or(ptr::null_mut(), |s| string_to_c_ptr(&s))
    })
}

/// Non-blocking: drains any pending `NOTICE_HOST_FILE_OFFER` offers on `client_handle` and
/// spawns background resumable pull tasks into `utf8_save_dir` (or `<Downloads>/VVRemote` if empty).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_client_poll_host_offers_into_dir(
    client_handle: u64,
    utf8_save_dir: *const c_char,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(client) = get_client(client_handle) else {
            return -1;
        };
        let offers: Vec<String> = client.host_file_offers_q.lock().unwrap().drain(..).collect();
        if offers.is_empty() {
            return 0;
        }
        // Leave an empty path for the transfer's disk worker to resolve.
        let save_dir = cstr_to_string(utf8_save_dir)
            .map(|s| std::path::PathBuf::from(s.trim()))
            .unwrap_or_default();
        let count = offers.len() as c_int;
        for offer_js in offers {
            let conn = client.connection.clone();
            let dir_c = save_dir.clone();
            let notices_q = client.client_file_notices_q.clone();
            vibe_runtime().spawn(async move {
                let _ = pull_host_offer_to_local_dir(&conn, &offer_js, &dir_c, notices_q).await;
            });
        }
        count
    })
}

/// Non-blocking: spawns a background resumable file/folder upload from `utf8_local_path`
/// over the active `client_handle` stream (e.g. when dropping files onto `vv-stage-worker`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_client_enqueue_upload_path(
    client_handle: u64,
    utf8_local_path: *const c_char,
) -> c_int {
    ffi_catch!(-1, || {
        let Some(client) = get_client(client_handle) else {
            return -1;
        };
        let Some(raw) = cstr_to_string(utf8_local_path) else {
            return -1;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return -1;
        }
        let local_path = std::path::PathBuf::from(trimmed);
        let conn = client.connection.clone();
        let pacing = client.pacing_handle.clone();
        vibe_runtime().spawn(async move {
            let _ = upload_local_path_resumable(&conn, pacing, &local_path, "").await;
        });
        0
    })
}

/// Pops the next incoming `HostFileNotice` JSON on `client_handle` (for desktop controller toast),
/// or `NULL` when none is pending.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_pop_file_notice_json(client_handle: u64) -> *mut c_char {
    ffi_catch!(ptr::null_mut(), || {
        let Some(client) = get_client(client_handle) else {
            return ptr::null_mut();
        };
        let Some(notice) = client.client_file_notices_q.lock().unwrap().pop_front() else {
            return ptr::null_mut();
        };
        serde_json::to_string(&notice)
            .ok()
            .map_or(ptr::null_mut(), |s| string_to_c_ptr(&s))
    })
}

/// Connects a non-evicting standalone `ALPN_VIBE_FILE` session (`> 0` handle on success, `0` on failure).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_file_session_connect(
    server_addr_str: *const c_char,
    client_identity_handle: u64,
    pinned_server_ed25519_hex: *const c_char,
) -> u64 {
    ffi_catch!(0, || {
        let Some(target) = cstr_to_string(server_addr_str) else {
            return 0;
        };
        let Some(cid) = IDENTITIES.get(&client_identity_handle).map(|v| v.clone()) else {
            return 0;
        };
        let Some(ed_pub) = cstr_to_string(pinned_server_ed25519_hex)
            .and_then(|h| hex_decode_32(&h).ok())
        else {
            return 0;
        };
        let addrs = match resolve_host_bypassing_fake_ip(&target, None) {
            Ok(v) if !v.is_empty() => v,
            _ => match target.parse::<std::net::SocketAddr>() {
                Ok(a) => vec![a],
                Err(_) => return 0,
            },
        };
        let session = match ffi_block_on(async {
            let mut last_err = String::new();
            for addr in addrs {
                match StandaloneFileSession::connect(addr, &cid, ed_pub, ControllerRoute::System).await {
                    Ok(s) => return Ok(s),
                    Err(e) => last_err = e,
                }
            }
            Err(last_err)
        }) {
            Ok(s) => s,
            Err(_) => return 0,
        };
        let h = NEXT_HANDLE_ID.fetch_add(1, Ordering::Relaxed);
        FILE_SESSIONS.insert(h, Arc::new(session));
        h
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_file_session_close(file_session_handle: u64) {
    let _ = ffi_catch!((), || {
        if let Some((_, s)) = FILE_SESSIONS.remove(&file_session_handle) {
            s.close();
        }
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_client_download_item_json(
    handle: u64, path: *const c_char, folder: c_int, save: *const c_char
) -> *mut c_char {
    ffi_catch!(ptr::null_mut(), || {
        let Some(c) = get_client(handle) else { return ptr::null_mut(); };
        let Some(remote) = cstr_to_string(path) else { return ptr::null_mut(); };
        let dir = std::path::PathBuf::from(cstr_to_string(save).unwrap_or_default());
        let result = ffi_block_on(crate::file_transfer::download_remote_item(
            &c.connection, c.pinned_server_ed25519, &remote, folder != 0, &dir,
            c.client_file_notices_q.clone(),
        ));
        let reply = match result {
            Ok(path) => json!({"ok":true, "saved":path}),
            Err(e) => json!({"ok":false,"error":e}),
        };
        string_to_c_ptr(&reply.to_string())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_file_list_dir_json(
    handle: u64,
    is_stream_client: c_int,
    utf8_path: *const c_char,
) -> *mut c_char {
    ffi_catch!(ptr::null_mut(), || {
        let Some((conn, _)) = resolve_connection_and_pacing(handle, is_stream_client) else {
            return ptr::null_mut();
        };
        let path = cstr_to_string(utf8_path).unwrap_or_default();
        match ffi_block_on(client_list_dir_json(&conn, &path)) {
            Ok(js) => string_to_c_ptr(&js),
            Err(e) => string_to_c_ptr(&json!({"ok": false, "error": e}).to_string()),
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_file_walk_dir_json(
    handle: u64,
    is_stream_client: c_int,
    utf8_spec: *const c_char,
) -> *mut c_char {
    ffi_catch!(ptr::null_mut(), || {
        let Some((conn, _)) = resolve_connection_and_pacing(handle, is_stream_client) else {
            return ptr::null_mut();
        };
        let spec = cstr_to_string(utf8_spec).unwrap_or_default();
        match ffi_block_on(client_walk_dir_json(&conn, &spec)) {
            Ok(js) => string_to_c_ptr(&js),
            Err(e) => string_to_c_ptr(&json!({"ok": false, "error": e}).to_string()),
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_file_mkdir(
    handle: u64,
    is_stream_client: c_int,
    utf8_base_dir: *const c_char,
    utf8_rel_dir: *const c_char,
) -> c_int {
    ffi_catch!(-1, || {
        let Some((conn, _)) = resolve_connection_and_pacing(handle, is_stream_client) else {
            return -1;
        };
        let base = cstr_to_string(utf8_base_dir).unwrap_or_default();
        let rel = cstr_to_string(utf8_rel_dir).unwrap_or_default();
        match ffi_block_on(client_mkdir_remote(&conn, &base, &rel)) {
            Ok(()) => 0,
            Err(_) => -1,
        }
    })
}

/// Opens a resumable upload (`is_upload != 0`) or download (`is_upload == 0`) stream:
/// - Returns `stream_handle > 0` on success (and writes JSON metadata like `accepted_offset` /
///   `total_bytes` / `effective_offset` / `fp_hex` / `restarted` to `*out_meta_json` if non-null);
/// - Returns `< 0` (`FFI_ERR_SOURCE_DELETED = -3`, `FFI_ERR_SOURCE_MODIFIED = -4`, etc.) on error.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_file_transfer_open(
    handle: u64,
    is_stream_client: c_int,
    is_upload: c_int,
    utf8_spec_json: *const c_char,
    expected_bytes: i64,
    utf8_expected_fp_hex: *const c_char,
    out_meta_json: *mut *mut c_char,
) -> i64 {
    ffi_catch!(FFI_ERR_GENERIC, || {
        let Some((conn, pacing)) = resolve_connection_and_pacing(handle, is_stream_client) else {
            return FFI_ERR_GENERIC;
        };
        let Some(spec) = cstr_to_string(utf8_spec_json) else {
            return FFI_ERR_GENERIC;
        };
        let fp_bytes = cstr_to_string(utf8_expected_fp_hex)
            .and_then(|h| hex_decode_32(&h).ok())
            .map(|a| a.to_vec())
            .unwrap_or_default();

        let opened = if is_upload != 0 {
            ffi_block_on(client_open_upload_stream(&conn, pacing, &spec, expected_bytes))
        } else {
            let exp_u64 = if expected_bytes > 0 {
                expected_bytes as u64
            } else {
                0
            };
            ffi_block_on(client_open_download_stream(&conn, &spec, exp_u64, &fp_bytes))
        };

        match opened {
            Ok(stream) => {
                let meta_js = match &stream {
                    ActiveClientFileStream::Upload {
                        accepted_offset, ..
                    } => json!({
                        "accepted_offset": accepted_offset,
                    })
                    .to_string(),
                    ActiveClientFileStream::Download {
                        total_bytes,
                        effective_offset,
                        restarted,
                        mtime_ms,
                        fingerprint,
                        ..
                    } => json!({
                        "total_bytes": total_bytes,
                        "effective_offset": effective_offset,
                        "restarted": restarted,
                        "mtime_ms": mtime_ms,
                        "fp_hex": hex_encode(fingerprint),
                    })
                    .to_string(),
                };
                if !out_meta_json.is_null() {
                    unsafe {
                        *out_meta_json = string_to_c_ptr(&meta_js);
                    }
                }
                let is_up = matches!(stream, ActiveClientFileStream::Upload { .. });
                let sid = NEXT_FILE_STREAM_ID.fetch_add(1, Ordering::Relaxed) as i64;
                ACTIVE_FILE_STREAMS.insert(sid as u64, (is_up, tokio::sync::Mutex::new(stream)));
                sid
            }
            Err(e) => map_err_string_to_ffi_code(&e),
        }
    })
}

/// Performs one chunk I/O step on `stream_handle`:
/// - For Upload: sends `buf[0..len]`, returning `len` (`>= 0`) on success or `< 0` on error;
/// - For Download: fills `buf[0..len]`, returning `bytes_read > 0`, `0` on verified EOF,
///   or `< 0` (`FFI_ERR_SOURCE_DELETED = -3`, `FFI_ERR_SOURCE_MODIFIED = -4`, `FFI_ERR_GENERIC = -1`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_file_transfer_io(
    stream_handle: u64,
    buf: *mut u8,
    len: usize,
) -> i64 {
    ffi_catch!(FFI_ERR_GENERIC, || {
        let Some(entry) = ACTIVE_FILE_STREAMS.get(&stream_handle) else {
            return FFI_ERR_GENERIC;
        };
        let is_up = entry.0;
        if is_up {
            if len == 0 {
                return 0;
            }
            if buf.is_null() {
                return FFI_ERR_GENERIC;
            }
            let payload = unsafe { std::slice::from_raw_parts(buf, len) }.to_vec();
            return ffi_block_on(async move {
                let mut guard = entry.1.lock().await;
                let ActiveClientFileStream::Upload {
                    tx,
                    pacing,
                    transfer_id,
                    current_offset,
                    expected_total,
                    ..
                } = &mut *guard
                else {
                    return FFI_ERR_GENERIC;
                };
                pacing.notify_bulk_stream_activity(len);
                let msg = FileTransferMessage {
                    transfer_id: *transfer_id,
                    action: ACTION_UPLOAD_CHUNK,
                    total_bytes: if *expected_total >= 0 {
                        *expected_total as u64
                    } else {
                        0
                    },
                    chunk_offset: *current_offset,
                    chunk_bytes: payload,
                    ..Default::default()
                };
                if send_extension_message(tx, EXT_FRAME_FILE, &msg)
                    .await
                    .is_err()
                {
                    return FFI_ERR_GENERIC;
                }
                *current_offset += len as u64;
                len as i64
            });
        }

        if buf.is_null() || len == 0 {
            return FFI_ERR_GENERIC;
        }
        let outcome: Result<Vec<u8>, i64> = ffi_block_on(async {
            let mut guard = entry.1.lock().await;
            let ActiveClientFileStream::Download {
                rx,
                stash,
                stash_pos,
                eof_reached,
                ..
            } = &mut *guard
            else {
                return Err(FFI_ERR_GENERIC);
            };
            if *stash_pos < stash.len() {
                let avail = (stash.len() - *stash_pos).min(len);
                let out = stash[*stash_pos..*stash_pos + avail].to_vec();
                *stash_pos += avail;
                if *stash_pos >= stash.len() {
                    stash.clear();
                    *stash_pos = 0;
                }
                return Ok(out);
            }
            if *eof_reached {
                return Ok(Vec::new());
            }
            loop {
                let Ok((ty, raw)) = recv_extension_message_raw(rx).await else {
                    return Err(FFI_ERR_GENERIC);
                };
                if ty != EXT_FRAME_FILE {
                    return Err(FFI_ERR_GENERIC);
                }
                let Ok(frame) = FileTransferMessage::decode(raw) else {
                    return Err(FFI_ERR_GENERIC);
                };
                match frame.action {
                    ACTION_DOWNLOAD_CHUNK => {
                        if frame.chunk_bytes.is_empty() {
                            continue;
                        }
                        let copy_n = frame.chunk_bytes.len().min(len);
                        let out = frame.chunk_bytes[..copy_n].to_vec();
                        if copy_n < frame.chunk_bytes.len() {
                            *stash = frame.chunk_bytes;
                            *stash_pos = copy_n;
                        }
                        return Ok(out);
                    }
                    ACTION_DOWNLOAD_EOF => {
                        *eof_reached = true;
                        return Ok(Vec::new());
                    }
                    ACTION_ERROR => {
                        return Err(match frame.chunk_offset {
                            v if v == ERR_CODE_SOURCE_DELETED => FFI_ERR_SOURCE_DELETED,
                            v if v == ERR_CODE_SOURCE_MODIFIED => FFI_ERR_SOURCE_MODIFIED,
                            _ => FFI_ERR_GENERIC,
                        });
                    }
                    _ => return Err(FFI_ERR_GENERIC),
                }
            }
        });
        match outcome {
            Ok(bytes) => {
                if !bytes.is_empty() {
                    unsafe {
                        ptr::copy_nonoverlapping(bytes.as_ptr(), buf, bytes.len());
                    }
                }
                bytes.len() as i64
            }
            Err(code) => code,
        }
    })
}

/// Finalizes or aborts `stream_handle`:
/// - `commit == 1`: commits upload (returns saved host path string, or `NULL` on failure);
/// - `commit == 0`: aborts upload and deletes remote `.part` staging file (`delete_remote_part == 1`),
///   or simply closes stream (`delete_remote_part == 0`, preserving `.part` for future resume!).
#[unsafe(no_mangle)]
pub extern "C" fn vibe_file_transfer_end(
    stream_handle: u64,
    commit: c_int,
    delete_remote_part: c_int,
) -> *mut c_char {
    ffi_catch!(ptr::null_mut(), || {
        let Some((_, (_, mutex_stream))) = ACTIVE_FILE_STREAMS.remove(&stream_handle) else {
            return ptr::null_mut();
        };
        let result_str: Option<String> = ffi_block_on(async move {
            let mut stream = mutex_stream.into_inner();
            match &mut stream {
                ActiveClientFileStream::Upload {
                    tx,
                    rx,
                    transfer_id,
                    current_offset,
                    ..
                } => {
                    if commit != 0 {
                        let msg = FileTransferMessage {
                            transfer_id: *transfer_id,
                            action: ACTION_UPLOAD_COMMIT,
                            total_bytes: *current_offset,
                            ..Default::default()
                        };
                        if send_extension_message(tx, EXT_FRAME_FILE, &msg)
                            .await
                            .is_err()
                        {
                            return None;
                        }
                        let _ = tx.finish();
                        let Ok((ty, raw)) = recv_extension_message_raw(rx).await else {
                            return None;
                        };
                        if ty == EXT_FRAME_FILE
                            && let Ok(resp) = FileTransferMessage::decode(raw)
                            && resp.action == ACTION_OK
                        {
                            return Some(resp.file_name);
                        }
                        None
                    } else {
                        let _ = close_uncommitted_upload(
                            tx, rx, *transfer_id, delete_remote_part != 0,
                        ).await;
                        None
                    }
                }
                ActiveClientFileStream::Download { eof_reached, .. } => {
                    if commit != 0 && *eof_reached {
                        Some(String::from("ok"))
                    } else {
                        None
                    }
                }
            }
        });
        result_str.map_or(ptr::null_mut(), |s| string_to_c_ptr(&s))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::{CStr, CString};
    use std::fs;
    use crate::crypto_pair::{VibeIdentity, hex_encode};
    use crate::protocol::PERM_ALL_DEFAULT;
    use crate::server::VibeQuicServer;
    use crate::vibe_free_string;

    #[test]
    fn standalone_ffi_mkdir_targeted_upload_and_cancel_cleans_part() {
        let tmp = std::env::temp_dir().join(format!(
            "vsp_ffi_ft_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let host_root = tmp.join("host_root");
        fs::create_dir_all(&host_root).unwrap();

        let server_id = VibeIdentity::generate("host-ft-ffi").unwrap();
        let client_id = VibeIdentity::generate("ctrl-ft-ffi").unwrap();
        let server_pub_hex = hex_encode(&server_id.ed25519_pubkey);

        let (addr, _server) = ffi_block_on(async {
            let srv = VibeQuicServer::bind(
                "127.0.0.1:0".parse().unwrap(),
                server_id,
                crate::tests::build_test_bootstrap(),
            )
            .unwrap();
            srv.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);
            srv.set_file_transfer_dir(Some(host_root.clone()));
            let a = srv.local_addr();
            (a, srv)
        });

        let id_handle = NEXT_HANDLE_ID.fetch_add(1, Ordering::Relaxed);
        IDENTITIES.insert(id_handle, client_id);

        let c_addr = CString::new(addr.to_string()).unwrap();
        let c_key = CString::new(server_pub_hex).unwrap();
        let fs_handle = unsafe {
            vibe_file_session_connect(c_addr.as_ptr(), id_handle, c_key.as_ptr())
        };
        assert_ne!(fs_handle, 0);

        // 1. Standalone mkdir into host_root
        let c_base = CString::new(host_root.to_string_lossy().as_ref()).unwrap();
        let c_sub = CString::new("TargetSub").unwrap();
        assert_eq!(
            unsafe { vibe_file_mkdir(fs_handle, 0, c_base.as_ptr(), c_sub.as_ptr()) },
            0
        );
        let target_dir = host_root.join("TargetSub");
        assert!(target_dir.is_dir());

        // 2. Standalone chunked upload targeting currentPath (TargetSub)
        let payload = b"chunked upload into target currentPath";
        let upload_spec = json!({
            "base_dir": target_dir.to_string_lossy(),
            "rel_path": "hello.txt",
        })
        .to_string();
        let c_spec = CString::new(upload_spec).unwrap();
        let mut meta_ptr: *mut c_char = ptr::null_mut();
        let sh = unsafe {
            vibe_file_transfer_open(
                fs_handle,
                0,
                1,
                c_spec.as_ptr(),
                payload.len() as i64,
                ptr::null(),
                &mut meta_ptr,
            )
        };
        assert!(sh > 0);
        if !meta_ptr.is_null() {
            vibe_free_string(meta_ptr);
        }
        let mut buf = payload.to_vec();
        let written = unsafe { vibe_file_transfer_io(sh as u64, buf.as_mut_ptr(), buf.len()) };
        assert_eq!(written, payload.len() as i64);
        let saved_ptr = vibe_file_transfer_end(sh as u64, 1, 0);
        assert!(!saved_ptr.is_null());
        let saved_path = unsafe { CStr::from_ptr(saved_ptr).to_str().unwrap().to_string() };
        vibe_free_string(saved_ptr);
        assert_eq!(fs::read(&saved_path).unwrap(), payload);
        assert!(std::path::Path::new(&saved_path).starts_with(&target_dir));

        // 3. User-initiated upload cancel with delete_remote_part = 1 cleans up .part file
        let cancel_spec = json!({
            "base_dir": target_dir.to_string_lossy(),
            "rel_path": "aborted.bin",
        })
        .to_string();
        let c_cancel_spec = CString::new(cancel_spec).unwrap();
        let sh2 = unsafe {
            vibe_file_transfer_open(
                fs_handle,
                0,
                1,
                c_cancel_spec.as_ptr(),
                4096,
                ptr::null(),
                ptr::null_mut(),
            )
        };
        assert!(sh2 > 0);
        let mut partial = vec![0xABu8; 512];
        assert_eq!(
            unsafe { vibe_file_transfer_io(sh2 as u64, partial.as_mut_ptr(), partial.len()) },
            512
        );
        let end_ptr = vibe_file_transfer_end(sh2 as u64, 0, 1);
        assert!(end_ptr.is_null());
        assert!(!target_dir.join("aborted.bin").exists());
        let has_part = fs::read_dir(&target_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| e.file_name().to_string_lossy().contains(".part"));
        assert!(!has_part, "Expected delete_remote_part=1 to remove .part staging file");

        vibe_file_session_close(fs_handle);
        IDENTITIES.remove(&id_handle);
        let _ = fs::remove_dir_all(&tmp);
    }
}
