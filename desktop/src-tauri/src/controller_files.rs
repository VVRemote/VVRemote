//! Non-evicting, pinned file sessions for the workbench. Only saved peers
//! and the controller's configured receive directory are eligible.
use crate::AppDaemonState;
use serde_json::{Value,json};
use std::time::Duration;
use vibe_quic_core::{
    controller_route::ControllerRoute,
    crypto_pair::hex_decode_32,
    file_transfer::{
        StandaloneFileSession, client_list_dir_json, client_mkdir_remote,
        download_remote_item, sanitize_relative_transfer_path,
    },
};

async fn connect(state:&AppDaemonState, device:&str) -> Result<(StandaloneFileSession,[u8;32]),String> {
    let saved = state.store.saved_hosts();
    let card = saved.iter()
        .find(|h| h.device_id == device && h.paired && !h.is_self_host)
        .ok_or(crate::ui_language::choose_paired())?;
    let pk = hex_decode_32(&card.ed25519_pubkey_hex).map_err(|_|crate::ui_language::invalid_identity())?;
    let identity = state.store.controller_identity();
    let endpoint = state.stage_sup.peers.fleet_for_store(&state.store).await?.into_iter()
        .find(|h| h.paired && !h.is_self_host
            && (h.device_id == device || h.ed25519_pubkey_hex.eq_ignore_ascii_case(&card.ed25519_pubkey_hex)))
        .map(|h| h.endpoint)
        .unwrap_or_else(|| card.endpoint.clone());
    let address = crate::controller_net::resolve_endpoint(&endpoint).await?;
    let session = tokio::time::timeout(Duration::from_secs(5),
        StandaloneFileSession::connect(address,identity,pk,ControllerRoute::current()?))
        .await.map_err(|_|crate::ui_language::file_timeout())??;
    Ok((session,pk))
}

#[tauri::command]
pub async fn list_remote_files(device_id:String,path:String,state:tauri::State<'_,AppDaemonState>) -> Result<Value,String> {
    let (session,_) = connect(&state,&device_id).await?;
    let response = tokio::time::timeout(Duration::from_secs(10),
        client_list_dir_json(&session.connection,&path)).await;
    session.close();
    serde_json::from_str(&response.map_err(|_|crate::ui_language::directory_timeout())??).map_err(|e|e.to_string())
}

fn valid_remote_folder(parent: &str, name: &str) -> bool {
    // Interpret the *host's* drive syntax, independently of the controller OS.
    let absolute = parent.starts_with('/') || matches!(parent.as_bytes(),
        [b'A'..=b'Z' | b'a'..=b'z', b':', b'/' | b'\\', ..]);
    absolute && parent == parent.trim() && !parent.starts_with("//")
        && !parent.chars().any(char::is_control)
        && !parent.split(['/', '\\']).any(|part| matches!(part, "." | ".."))
        && name == name.trim() && !name.starts_with(".vsp_part_")
        && !name.chars().any(char::is_control)
        && sanitize_relative_transfer_path(name).is_some_and(|p| p.components().count() == 1)
}

#[tauri::command]
pub async fn create_remote_folder(
    device_id: String, path: String, name: String, state: tauri::State<'_, AppDaemonState>,
) -> Result<(), String> {
    if !valid_remote_folder(&path, &name) {
        return Err(crate::ui_language::invalid_remote_folder().into());
    }
    let (session, _) = connect(&state, &device_id).await?;
    let result = tokio::time::timeout(Duration::from_secs(10),
        client_mkdir_remote(&session.connection, &path, &name)).await;
    session.close();
    result.map_err(|_| crate::ui_language::create_folder_timeout())?
        .map_err(|_| crate::ui_language::create_folder_failed().into())
}

#[cfg(test)]
#[test]
fn remote_folders_only_accept_one_child_in_a_real_host_location() {
    for base in ["/", "/Volumes/Work drive", "D:\\", "F:\\Docs"] {
        assert!(valid_remote_folder(base, "项目 1"));
        for name in ["", " ", ".", "..", "foo/child", "a\\b", "C:", "x\n", ".vsp_part_tag"] {
            assert!(!valid_remote_folder(base, name));
        }
    }
    for base in ["", ".", "offer:12", "C:", "relative", "/tmp/..", "D:\\a\\..", "//share"] {
        assert!(!valid_remote_folder(base, "new"));
    }
}

#[tauri::command]
pub async fn download_remote_file(device_id:String,path:String,directory:bool,
                                  state:tauri::State<'_,AppDaemonState>) -> Result<Value,String> {
    let (session,pk) = connect(&state,&device_id).await?;
    let dir=std::path::PathBuf::from(state.store.download_dir());
    let result=download_remote_item(&session.connection,pk,&path,directory,&dir,Default::default()).await;
    session.close();
    Ok(json!({"ok":true, "saved":result?}))
}
