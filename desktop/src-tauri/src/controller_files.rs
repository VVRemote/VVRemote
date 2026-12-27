//! Non-evicting, pinned file sessions for the workbench. Only saved peers
//! and the controller's configured receive directory are eligible.
use crate::AppDaemonState;
use serde_json::{Value, json};
use std::time::Duration;
use vibe_quic_core::{
    controller_route::ControllerRoute,
    crypto_pair::hex_decode_32,
    file_transfer::{StandaloneFileSession, client_list_dir_json, download_remote_item},
};

async fn connect(
    state: &AppDaemonState,
    device: &str,
) -> Result<(StandaloneFileSession, [u8; 32]), String> {
    let saved = state.store.saved_hosts();
    let card = saved
        .iter()
        .find(|h| h.device_id == device && h.paired && !h.is_self_host)
        .ok_or(crate::ui_language::choose_paired())?;
    let pk = hex_decode_32(&card.ed25519_pubkey_hex)
        .map_err(|_| crate::ui_language::invalid_identity())?;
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
pub async fn download_remote_file(
    device_id: String,
    path: String,
    directory: bool,
    state: tauri::State<'_, AppDaemonState>,
) -> Result<Value, String> {
    let (session, pk) = connect(&state, &device_id).await?;
    let dir = std::path::PathBuf::from(state.store.download_dir());
    let result = download_remote_item(
        &session.connection,
        pk,
        &path,
        directory,
        &dir,
        Default::default(),
    )
    .await;
    session.close();
    Ok(json!({"ok":true, "saved":result?}))
}
