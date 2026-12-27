//! Non-evicting, pinned file sessions for the workbench. Only saved peers
//! and the controller's configured receive directory are eligible.
use crate::AppDaemonState;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::watch;
use vibe_quic_core::{
    controller_route::ControllerRoute,
    crypto_pair::hex_decode_32,
    file_transfer::{
        StandaloneFileSession, client_list_dir_json, client_mkdir_remote, download_remote_item,
    },
};

static ACTIVE_TRANSFERS: LazyLock<Mutex<HashMap<String, watch::Sender<bool>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static NEXT_TRANSFER_SEQ: AtomicU64 = AtomicU64::new(1);

struct TransferGuard {
    id: String,
}

impl Drop for TransferGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = ACTIVE_TRANSFERS.lock() {
            map.remove(&self.id);
        }
    }
}

fn register_transfer(requested_id: Option<String>) -> (String, watch::Receiver<bool>, TransferGuard) {
    let id = requested_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("ft-{}", NEXT_TRANSFER_SEQ.fetch_add(1, Ordering::Relaxed)));
    let (tx, rx) = watch::channel(false);
    if let Ok(mut map) = ACTIVE_TRANSFERS.lock() {
        map.insert(id.clone(), tx);
    }
    (id.clone(), rx, TransferGuard { id })
}

fn cancel_registered_transfer(transfer_id: &str) -> bool {
    let key = transfer_id.trim();
    if key.is_empty() {
        return false;
    }
    if let Ok(map) = ACTIVE_TRANSFERS.lock()
        && let Some(tx) = map.get(key)
    {
        let _ = tx.send(true);
        return true;
    }
    false
}

fn is_valid_folder_name(name: &str) -> bool {
    !name.is_empty()
        && name == name.trim()
        && name != "."
        && name != ".."
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains(':')
        && !name.bytes().any(|b| b < 32)
}

async fn connect(state: &AppDaemonState, device: &str) -> Result<(StandaloneFileSession, [u8; 32]), String> {
    let saved = state.store.saved_hosts();
    let card = saved
        .iter()
        .find(|h| h.device_id == device && h.paired && !h.is_self_host)
        .ok_or(crate::ui_language::choose_paired())?;
    let pk = hex_decode_32(&card.ed25519_pubkey_hex).map_err(|_| crate::ui_language::invalid_identity())?;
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
                && (h.device_id == device || h.ed25519_pubkey_hex.eq_ignore_ascii_case(&card.ed25519_pubkey_hex))
        })
        .map(|h| h.endpoint)
        .unwrap_or_else(|| card.endpoint.clone());
    let address = crate::controller_net::resolve_endpoint(&endpoint).await?;
    let session = tokio::time::timeout(
        Duration::from_secs(5),
        StandaloneFileSession::connect(address, identity, pk, ControllerRoute::current()?),
    )
    .await
    .map_err(|_| crate::ui_language::file_timeout())??;
    Ok((session, pk))
}

#[tauri::command]
pub async fn list_remote_files(
    device_id: String,
    path: String,
    state: tauri::State<'_, AppDaemonState>,
) -> Result<Value, String> {
    let (session, _) = connect(&state, &device_id).await?;
    let response = tokio::time::timeout(
        Duration::from_secs(10),
        client_list_dir_json(&session.connection, &path),
    )
    .await;
    session.close();
    serde_json::from_str(&response.map_err(|_| crate::ui_language::directory_timeout())??)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn create_remote_folder(
    device_id: String,
    base_dir: String,
    rel_dir: String,
    state: tauri::State<'_, AppDaemonState>,
) -> Result<Value, String> {
    let folder = rel_dir.trim();
    if base_dir.trim().is_empty() || !is_valid_folder_name(folder) {
        return Err("invalid folder name".to_string());
    }
    let (session, _) = connect(&state, &device_id).await?;
    let response = tokio::time::timeout(
        Duration::from_secs(10),
        client_mkdir_remote(&session.connection, base_dir.trim(), folder),
    )
    .await;
    session.close();
    response.map_err(|_| crate::ui_language::file_timeout())??;
    Ok(json!({"ok": true}))
}

#[tauri::command]
pub async fn download_remote_file(
    device_id: String,
    path: String,
    directory: bool,
    transfer_id: Option<String>,
    state: tauri::State<'_, AppDaemonState>,
) -> Result<Value, String> {
    let (tid, mut cancel_rx, _guard) = register_transfer(transfer_id);
    if *cancel_rx.borrow() {
        return Err("transfer cancelled".to_string());
    }
    let (session, pk) = connect(&state, &device_id).await?;
    let dir = std::path::PathBuf::from(state.store.download_dir());
    let outcome = tokio::select! {
        biased;
        _ = cancel_rx.changed() => {
            session.close();
            Err("transfer cancelled".to_string())
        }
        res = download_remote_item(&session.connection, pk, &path, directory, &dir, Default::default()) => {
            session.close();
            res
        }
    };
    Ok(json!({"ok": true, "saved": outcome?, "transfer_id": tid}))
}

#[tauri::command]
pub async fn cancel_remote_file_transfer(transfer_id: String) -> Result<Value, String> {
    let cancelled = cancel_registered_transfer(&transfer_id);
    Ok(json!({"ok": cancelled, "transfer_id": transfer_id}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_name_validation_rejects_traversal_and_separators() {
        assert!(is_valid_folder_name("Reports 2026"));
        assert!(is_valid_folder_name("新建文件夹"));
        for bad in ["", " ", ".", "..", "a/b", "a\\b", "C:", "bad\0name"] {
            assert!(!is_valid_folder_name(bad), "should reject {bad:?}");
        }
    }

    #[test]
    fn transfer_cancel_registry_signals_and_cleans_up_on_drop() {
        let (id, rx, guard) = register_transfer(Some("unit-test-ft-1".to_string()));
        assert_eq!(id, "unit-test-ft-1");
        assert!(!*rx.borrow());
        assert!(cancel_registered_transfer("unit-test-ft-1"));
        assert!(*rx.borrow());
        drop(guard);
        assert!(!cancel_registered_transfer("unit-test-ft-1"));
    }
}
