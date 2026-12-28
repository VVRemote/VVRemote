//! Non-evicting, pinned file sessions for the workbench. Only saved peers
//! and the controller's configured receive directory are eligible.
use crate::AppDaemonState;
use crate::file_session_pool::{PooledFileSession, is_retryable_closed_session};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tokio::sync::watch;
use vibe_quic_core::{
    controller_route::ControllerRoute,
    crypto_pair::hex_decode_32,
    file_transfer::{
        TRANSFER_CANCELLED, client_list_dir_json, client_mkdir_remote, download_with_progress,
        sanitize_relative_transfer_path,
    },
};

async fn connect(
    state: &AppDaemonState,
    device: &str,
    force_refresh: bool,
) -> Result<(PooledFileSession, [u8; 32]), String> {
    let saved = state.store.saved_hosts();
    let card = saved
        .iter()
        .find(|h| h.device_id == device && h.paired && !h.is_self_host)
        .ok_or(crate::ui_language::choose_paired())?;
    let pk = hex_decode_32(&card.ed25519_pubkey_hex)
        .map_err(|_| crate::ui_language::invalid_identity())?;
    let revision = state.store.pairing_revision(&card.ed25519_pubkey_hex);
    let generation = state.stage_sup.peers.generation();
    let route = ControllerRoute::current()?;
    if !force_refresh
        && let Some(pooled) = state.file_sessions.get_live_for_peer(
            &card.ed25519_pubkey_hex,
            route,
            state.store.controller_identity(),
        )
    {
        return Ok((pooled, pk));
    }
    let identity = state.store.controller_identity();
    let endpoint = state
        .stage_sup
        .peers
        .fleet_for_store(&state.store)
        .await?
        .into_iter()
        .find(|h| {
            h.paired
                && !h.is_self_host
                && h.ed25519_pubkey_hex
                    .eq_ignore_ascii_case(&card.ed25519_pubkey_hex)
        })
        .map(|h| h.endpoint)
        .unwrap_or_else(|| card.endpoint.clone());
    let still_paired = || {
        state.store.is_paired_pubkey(&card.ed25519_pubkey_hex)
            && state.store.pairing_revision(&card.ed25519_pubkey_hex) == revision
            && state.stage_sup.peers.generation() == generation
    };
    if !still_paired() {
        return Err(crate::ui_language::choose_paired().into());
    }
    let pooled = state
        .file_sessions
        .acquire(
            &endpoint,
            &card.ed25519_pubkey_hex,
            pk,
            identity,
            Duration::from_secs(5),
            || crate::ui_language::file_timeout().to_string(),
            |e| e,
        )
        .await?;
    if !still_paired() {
        state
            .file_sessions
            .evict_if_same(&pooled.key, &pooled.session);
        return Err(crate::ui_language::choose_paired().into());
    }
    Ok((pooled, pk))
}

pub async fn list_remote_files_for_state(
    state: &AppDaemonState,
    device_id: &str,
    path: &str,
) -> Result<Value, String> {
    let (pooled, _) = connect(state, device_id, false).await?;
    let first = tokio::time::timeout(
        Duration::from_secs(10),
        client_list_dir_json(&pooled.session.connection, path),
    )
    .await;
    let raw = match first {
        Ok(Ok(body)) => body,
        Ok(Err(err)) if pooled.reused && is_retryable_closed_session(&pooled.session, &err) => {
            state
                .file_sessions
                .evict_if_same(&pooled.key, &pooled.session);
            drop(pooled);
            let (fresh, _) = connect(state, device_id, true).await?;
            tokio::time::timeout(
                Duration::from_secs(10),
                client_list_dir_json(&fresh.session.connection, path),
            )
            .await
            .map_err(|_| crate::ui_language::directory_timeout())??
        }
        Ok(Err(err)) => return Err(err),
        Err(_) => return Err(crate::ui_language::directory_timeout().to_string()),
    };
    serde_json::from_str(&raw).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_remote_files(
    device_id: String,
    path: String,
    state: tauri::State<'_, AppDaemonState>,
) -> Result<Value, String> {
    list_remote_files_for_state(&state, &device_id, &path).await
}

fn valid_remote_folder(parent: &str, name: &str) -> bool {
    // Interpret the *host's* drive syntax, independently of the controller OS.
    let absolute = parent.starts_with('/')
        || matches!(
            parent.as_bytes(),
            [b'A'..=b'Z' | b'a'..=b'z', b':', b'/' | b'\\', ..]
        );
    absolute
        && parent == parent.trim()
        && !parent.starts_with("//")
        && !parent.chars().any(char::is_control)
        && !parent
            .split(['/', '\\'])
            .any(|part| matches!(part, "." | ".."))
        && name == name.trim()
        && !name.starts_with(".vsp_part_")
        && !name.chars().any(char::is_control)
        && sanitize_relative_transfer_path(name).is_some_and(|p| p.components().count() == 1)
}

#[tauri::command]
pub async fn create_remote_folder(
    device_id: String,
    path: String,
    name: String,
    state: tauri::State<'_, AppDaemonState>,
) -> Result<(), String> {
    if !valid_remote_folder(&path, &name) {
        return Err(crate::ui_language::invalid_remote_folder().into());
    }
    let (pooled, _) = connect(&state, &device_id, false).await?;
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        client_mkdir_remote(&pooled.session.connection, &path, &name),
    )
    .await;
    result
        .map_err(|_| crate::ui_language::create_folder_timeout())?
        .map_err(|_| crate::ui_language::create_folder_failed().into())
}

#[cfg(test)]
#[test]
fn remote_folders_only_accept_one_child_in_a_real_host_location() {
    for base in ["/", "/Volumes/Work drive", "D:\\", "F:\\Docs"] {
        assert!(valid_remote_folder(base, "项目 1"));
        for name in [
            "",
            " ",
            ".",
            "..",
            "foo/child",
            "a\\b",
            "C:",
            "x\n",
            ".vsp_part_tag",
        ] {
            assert!(!valid_remote_folder(base, name));
        }
    }
    for base in [
        "",
        ".",
        "offer:12",
        "C:",
        "relative",
        "/tmp/..",
        "D:\\a\\..",
        "//share",
    ] {
        assert!(!valid_remote_folder(base, "new"));
    }
}

type TransferKey = (String, String);
static TRANSFERS: LazyLock<Mutex<HashMap<TransferKey, Option<watch::Sender<bool>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

struct TransferGuard(TransferKey);

impl TransferGuard {
    fn register(device: &str, id: String) -> Result<(Self, watch::Receiver<bool>), String> {
        let key = (device.to_owned(), id);
        let (tx, rx) = watch::channel(false);
        let mut active = TRANSFERS.lock().unwrap();
        if key.1.is_empty() || key.1.len() > 128 || active.contains_key(&key) {
            return Err(crate::ui_language::invalid_transfer_id().into());
        }
        active.insert(key.clone(), Some(tx));
        Ok((Self(key), rx))
    }
}

impl Drop for TransferGuard {
    fn drop(&mut self) {
        TRANSFERS.lock().unwrap().remove(&self.0);
    }
}

#[tauri::command]
pub fn cancel_remote_file_transfer(device_id: String, transfer_id: String) -> bool {
    TRANSFERS
        .lock()
        .unwrap()
        .get_mut(&(device_id, transfer_id))
        .and_then(Option::take)
        .is_some_and(|signal| signal.send(true).is_ok())
}

// A transfer ID belongs to one direction at a time. Keep its registration
// through the final commit/abort acknowledgement, even after cancel is accepted.
pub async fn upload_for_state(
    state: &AppDaemonState,
    device_id: &str,
    transfer_id: &str,
    pinned_ed25519_hex: &str,
    source_path: &str,
    file_name: &str,
    progress: &(dyn Fn(u64, u64) + Sync),
) -> Result<Value, String> {
    use crate::ui_error::{UiErrorPayload, map_transfer_error};
    let (_guard, mut cancel) = TransferGuard::register(device_id, transfer_id.to_owned())?;
    let attempt = async {
        if source_path.trim().is_empty() {
            return Err(UiErrorPayload::new("transfer.selectLocalFile"));
        }
        // A queued item may outlive a route change or a replacement at the
        // same address. Resolve the current route only for its original key.
        let revision = state.store.pairing_revision(pinned_ed25519_hex);
        let generation = state.stage_sup.peers.generation();
        let fleet = tokio::select! {
            biased;
            _ = cancel.changed() => return Ok(json!({"ok": false, "cancelled": true})),
            result = state.stage_sup.peers.fleet_for_store(&state.store) => result.map_err(map_transfer_error)?,
        };
        let card = fleet
            .into_iter()
            .find(|card| {
                card.paired
                    && !card.is_self_host
                    && card.device_id == device_id
                    && card
                        .ed25519_pubkey_hex
                        .eq_ignore_ascii_case(pinned_ed25519_hex)
            })
            .ok_or_else(|| UiErrorPayload::new("transfer.pairFirst"))?;
        if !state.store.is_paired_pubkey(pinned_ed25519_hex)
            || state.store.pairing_revision(pinned_ed25519_hex) != revision
        {
            return Err(UiErrorPayload::new("transfer.pairFirst"));
        }
        if generation != state.stage_sup.peers.generation() {
            return Err(UiErrorPayload::new("transfer.failed"));
        }
        crate::controller_net::upload_file_to_remote_host(
            &card.endpoint,
            &card.ed25519_pubkey_hex,
            source_path,
            state.store.controller_identity(),
            &state.file_sessions,
            cancel,
            progress,
        )
        .await
    };
    let mut reply = attempt.await.unwrap_or_else(|err| {
        json!({
            "ok": false, "message": err.localized_message(), "error": err,
        })
    });
    reply["transfer_id"] = json!(transfer_id);
    if reply["file_name"].is_null() {
        reply["file_name"] = json!(file_name);
    }
    Ok(reply)
}

// Keep cancellation responsive at every callback, but emit at most ten
// intermediate events per second after the first data and before completion.
#[derive(Default)]
struct UploadEvents(Option<(u64, std::time::Instant)>);

impl UploadEvents {
    fn should_emit(&mut self, sent: u64, total: u64) -> bool {
        if let Some((previous, at)) = self.0 {
            if sent <= previous
                || (previous > 0 && sent < total && at.elapsed() < Duration::from_millis(100))
            {
                return false;
            }
        }
        self.0 = Some((sent, std::time::Instant::now()));
        true
    }
}

#[tauri::command]
pub async fn queue_remote_file_transfer(
    device_id: String,
    transfer_id: String,
    pinned_ed25519_hex: String,
    source_path: String,
    file_name: String,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppDaemonState>,
) -> Result<Value, String> {
    use tauri::Emitter;
    let events = Mutex::new(UploadEvents::default());
    upload_for_state(
        &state,
        &device_id,
        &transfer_id,
        &pinned_ed25519_hex,
        &source_path,
        &file_name,
        &|sent, total| {
            if events.lock().unwrap().should_emit(sent, total) {
                // WebView eval can wait for the main thread. Never do
                // that on the QUIC progress callback.
                let payload = json!({
                    "device_id": device_id, "transfer_id": transfer_id,
                    "bytes_sent": sent, "total_bytes": total,
                });
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || {
                    let _ = handle.emit_to(
                        crate::win_gate::tauri_shell::LOBBY_WINDOW_LABEL,
                        "vvremote://file-progress",
                        payload,
                    );
                });
            }
        },
    )
    .await
}

#[tauri::command]
pub async fn download_remote_file(
    device_id: String,
    path: String,
    directory: bool,
    transfer_id: String,
    state: tauri::State<'_, AppDaemonState>,
) -> Result<Value, String> {
    let (_guard, mut cancel) = TransferGuard::register(&device_id, transfer_id)?;
    let cancelled = || Ok(json!({"ok": false, "cancelled": true}));
    let dir = std::path::PathBuf::from(state.store.download_dir());
    let mut retry = false;
    loop {
        let (pooled, pk) = tokio::select! {
            biased;
            _ = cancel.changed() => return cancelled(),
            res = connect(&state, &device_id, retry) => res?,
        };
        let result = download_with_progress(
            &pooled.session.connection,
            pk,
            &path,
            directory,
            &dir,
            Default::default(),
            &|_, _| i32::from(*cancel.borrow()),
        )
        .await;
        match result {
            Ok(saved) => return Ok(json!({"ok": true, "saved": saved})),
            Err(error) if error == TRANSFER_CANCELLED || *cancel.borrow() => return cancelled(),
            // Replaying a folder after a partial commit would create a second tree.
            Err(error)
                if !retry
                    && !directory
                    && pooled.reused
                    && is_retryable_closed_session(&pooled.session, &error) =>
            {
                state
                    .file_sessions
                    .evict_if_same(&pooled.key, &pooled.session);
                retry = true;
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
#[test]
fn upload_reports_include_the_first_bytes_and_last_offset_even_on_fast_links() {
    let mut events = UploadEvents::default();
    assert!(events.should_emit(0, 500));
    assert!(!events.should_emit(0, 500));
    assert!(events.should_emit(128, 500));
    assert!(!events.should_emit(50, 500));
    assert!(events.should_emit(500, 500));
    assert!(!events.should_emit(500, 500));
}

#[cfg(test)]
#[test]
fn transfer_cancel_is_scoped_and_duplicate_ids_do_not_replace_the_owner() {
    let id = "cancel-test".to_owned();
    let (guard, signal) = TransferGuard::register("a", id.clone()).unwrap();
    assert!(TransferGuard::register("a", id.clone()).is_err());
    assert!(!cancel_remote_file_transfer("b".into(), id.clone()));
    assert!(cancel_remote_file_transfer("a".into(), id.clone()));
    assert!(*signal.borrow());
    assert!(TransferGuard::register("a", id.clone()).is_err());
    assert!(!cancel_remote_file_transfer("a".into(), id.clone()));
    drop(guard);
    let (guard, _signal) = TransferGuard::register("a", id.clone()).unwrap();
    drop(guard);
    assert!(!cancel_remote_file_transfer("a".into(), id));
}
