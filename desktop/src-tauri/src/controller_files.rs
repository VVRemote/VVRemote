//! Non-evicting, pinned file sessions for the workbench. Only saved peers
//! and the controller's configured receive directory are eligible.
use crate::AppDaemonState;
use crate::file_session_pool::{PooledFileSession, is_retryable_closed_session};
use serde_json::{Value, json};
use std::time::Duration;
use vibe_quic_core::{
    controller_route::ControllerRoute,
    crypto_pair::hex_decode_32,
    file_transfer::{client_list_dir_json, download_remote_item},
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
    let route = ControllerRoute::current()?;
    if !force_refresh
        && let Some(pooled) = state
            .file_sessions
            .get_live_for_peer(&card.ed25519_pubkey_hex, route)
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
                && (h.device_id == device
                    || h.ed25519_pubkey_hex
                        .eq_ignore_ascii_case(&card.ed25519_pubkey_hex))
        })
        .map(|h| h.endpoint)
        .unwrap_or_else(|| card.endpoint.clone());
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

pub async fn download_remote_file_for_state(
    state: &AppDaemonState,
    device_id: &str,
    path: &str,
    directory: bool,
) -> Result<Value, String> {
    let (pooled, pk) = connect(state, device_id, false).await?;
    let dir = std::path::PathBuf::from(state.store.download_dir());
    let first = download_remote_item(
        &pooled.session.connection,
        pk,
        path,
        directory,
        &dir,
        Default::default(),
    )
    .await;
    let saved = match first {
        Ok(saved) => saved,
        Err(err) if pooled.reused && is_retryable_closed_session(&pooled.session, &err) => {
            state
                .file_sessions
                .evict_if_same(&pooled.key, &pooled.session);
            drop(pooled);
            let (fresh, pk) = connect(state, device_id, true).await?;
            download_remote_item(
                &fresh.session.connection,
                pk,
                path,
                directory,
                &dir,
                Default::default(),
            )
            .await?
        }
        Err(err) => return Err(err),
    };
    Ok(json!({"ok":true, "saved":saved}))
}

#[tauri::command]
pub async fn list_remote_files(
    device_id: String,
    path: String,
    state: tauri::State<'_, AppDaemonState>,
) -> Result<Value, String> {
    list_remote_files_for_state(&state, &device_id, &path).await
}

#[tauri::command]
pub async fn download_remote_file(
    device_id: String,
    path: String,
    directory: bool,
    state: tauri::State<'_, AppDaemonState>,
) -> Result<Value, String> {
    download_remote_file_for_state(&state, &device_id, &path, directory).await
}
