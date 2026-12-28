#[tauri::command]
pub async fn pull_remote_clipboard(
    endpoint: String,
    pinned_ed25519_hex: Option<String>,
    state: State<'_, AppDaemonState>,
) -> Result<Value, String> {
    let pinned = resolve_pinned_pubkey(&state, &endpoint, pinned_ed25519_hex);
    match pull_clipboard_from_remote_host(&endpoint, &pinned, state.store.controller_identity())
        .await
    {
        Ok(text) => Ok(json!({ "ok": true, "text": text })),
        Err(err) => Ok(json!({
            "ok": false,
            "text": "",
            "message": err.localized_message(),
            "error": err,
        })),
    }
}

#[tauri::command]
pub async fn register_remote_custom_app(
    device_id: String,
    pinned_ed25519_hex: String,
    app_id: u32,
    title: String,
    cmd: String,
    state: State<'_, AppDaemonState>,
) -> Result<Value, String> {
    state
        .store
        .write(move |store| {
            store.register_remote_custom_app(
                &device_id,
                &pinned_ed25519_hex,
                app_id,
                title,
                cmd,
            )
        })
        .await??;
    Ok(json!({ "ok": true, "app_id": app_id }))
}

#[tauri::command]
pub async fn probe_mesh_nodes(
    device_id: Option<String>,
    state: State<'_, AppDaemonState>,
) -> Result<Value, String> {
    crate::controller_probe::probe_mesh(&state, device_id).await
}

#[tauri::command]
pub async fn pick_transfer_directory(
    current_dir: String,
    state: State<'_, AppDaemonState>,
) -> Result<Value, String> {
    let init = if current_dir.trim().is_empty() {
        state.store.download_dir()
    } else {
        current_dir
    };
    if let Some(chosen) = pick_native_directory_dialog(init).await {
        // Selection only. Manual edits and native picks use the same
        // checked save_controller_settings + host_save_config path.
        Ok(json!({
            "ok": true,
            "cancelled": false,
            "path": chosen,
        }))
    } else {
        Ok(json!({
            "ok": false,
            "cancelled": true,
            "path": state.store.download_dir(),
        }))
    }
}

#[tauri::command]
pub async fn pick_transfer_files() -> Result<Vec<PickedFileEntry>, String> {
    Ok(pick_native_files_dialog().await)
}

#[tauri::command]
pub async fn pick_transfer_folder() -> Result<Option<PickedFileEntry>, String> {
    Ok(pick_native_folder_for_transfer().await)
}

#[tauri::command]
pub async fn host_push_files_to_controller(
    paths: Vec<String>,
    state: State<'_, AppDaemonState>,
) -> Result<Value, String> {
    let cleaned: Vec<String> = paths
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if cleaned.is_empty() {
        return Ok(json!({ "ok": false, "message": crate::ui_language::no_selection() }));
    }
    let _ = state.host_daemon_sup.ensure_running(&state.host_ipc).await;
    match state
        .host_ipc
        .call_raw_ipc("host.push_files_to_client", json!({ "paths": cleaned }))
        .await
    {
        Ok(val) => Ok(val),
        Err(err) => Ok(json!({ "ok": false, "message": err })),
    }
}

#[tauri::command]
pub async fn set_autostart_enabled(enabled: bool) -> Result<AutostartStatus, String> {
    autostart_status(Some(enabled)).await
}

#[tauri::command]
pub async fn install_host_virtual_audio_driver(
    confirmed: bool,
    state: State<'_, AppDaemonState>,
) -> Result<HostAudioDriverInstallResult, String> {
    install_valve_virtual_audio_driver(confirmed, &state.host_ipc).await
}
