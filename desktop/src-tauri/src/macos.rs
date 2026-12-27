//! Native integration for the shared Tauri workbench, scoped to the logged-in user.
use crate::autostart::AutostartStatus;
use std::ffi::{CStr, CString, c_char};
use std::path::{Path, PathBuf};

// Tauri stages both executables next to the main binary in Contents/MacOS.
// Never fall back to launching code from the caller's working directory.
pub(super) fn sidecar(exe: &Path, name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let path = exe.parent()?.join(name);
    let meta = path.symlink_metadata().ok()?;
    (meta.is_file() && meta.len() > 1024 && meta.permissions().mode() & 0o111 != 0).then_some(path)
}

unsafe extern "C" {
    fn vv_mac_prefers_chinese() -> bool;
    fn vv_mac_login_enabled() -> bool;
    fn vv_mac_set_login(enable: bool);
    fn vv_mac_pick_paths(folder: bool, title: *const c_char, initial: *const c_char)
    -> *mut c_char;
    #[cfg(feature = "desktop-shell")]
    fn vv_mac_permissions(request: u32) -> u32;
}

pub(super) fn prefers_chinese() -> bool {
    // SAFETY: takes no arguments and returns a value, not an Objective-C object.
    unsafe { vv_mac_prefers_chinese() }
}

pub(super) fn login_status() -> AutostartStatus {
    // SAFETY: only queries SMAppService status for the calling application.
    let enabled = unsafe { vv_mac_login_enabled() };
    AutostartStatus {
        enabled,
        service_registered: false,
        user_logon_registered: enabled,
    }
}

pub(super) fn set_login(enabled: bool) -> AutostartStatus {
    // SAFETY: the bridge accepts a single boolean and retains no caller state.
    unsafe { vv_mac_set_login(enabled) }
    login_status()
}

#[cfg(feature = "desktop-shell")]
pub(super) fn install_app_menu(app: &tauri::AppHandle) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItemBuilder, PredefinedMenuItem, Submenu};
    // A native terminate: action bypasses our confirmation and child cleanup.
    // Keep Tauri's other menus (including standard editing shortcuts).
    let menu = Menu::default(app)?;
    menu.remove_at(0)?;
    let quit = MenuItemBuilder::new(crate::ui_language::quit())
        .accelerator("CmdOrCtrl+Q")
        .handler::<tauri::Wry, _>(|item, _| {
            let _ = crate::quit::commands::ask(item.app_handle());
        })
        .build(app)?;
    let application = Submenu::with_items(
        app,
        crate::ui_language::app_name(),
        true,
        &[
            &PredefinedMenuItem::about(app, None, None)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::services(app, None)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::hide(app, None)?,
            &PredefinedMenuItem::hide_others(app, None)?,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;
    menu.insert(&application, 0)?;
    app.set_menu(menu)?;
    Ok(())
}

pub(super) fn pick_paths(folder: bool, initial: &str) -> Vec<String> {
    let title = if folder {
        crate::ui_language::download_dialog()
    } else {
        crate::ui_language::upload_dialog()
    };
    let (Ok(title), Ok(initial)) = (CString::new(title), CString::new(initial)) else {
        return Vec::new();
    };
    // SAFETY: both NUL-terminated inputs live through the synchronous call.
    let ptr = unsafe { vv_mac_pick_paths(folder, title.as_ptr(), initial.as_ptr()) };
    if ptr.is_null() {
        return Vec::new();
    }
    // SAFETY: the bridge returns a private strndup allocation. Deserialize owned
    // strings before freeing it, including when decoding fails.
    let paths = serde_json::from_slice(unsafe { CStr::from_ptr(ptr) }.to_bytes());
    unsafe { libc::free(ptr.cast()) };
    paths.unwrap_or_default()
}

#[cfg(feature = "desktop-shell")]
#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Permission {
    Screen,
    Input,
}

#[cfg(feature = "desktop-shell")]
#[tauri::command]
pub async fn macos_host_permissions(
    request: Option<Permission>,
) -> Result<serde_json::Value, String> {
    let requested = match request {
        None => 0,
        Some(Permission::Screen) => 1,
        Some(Permission::Input) => 2,
    };
    tokio::task::spawn_blocking(move || {
        // SAFETY: the native side receives only this validated request id.
        let flags = unsafe { vv_mac_permissions(requested) };
        serde_json::json!({ "screen": flags & 1 != 0, "input": flags & 2 != 0 })
    })
    .await
    .map_err(|error| error.to_string())
}

#[test]
fn resolves_real_bundled_sidecars_only() {
    use std::fs::{self, Permissions};
    use std::os::unix::fs::{PermissionsExt, symlink};
    let base = test_home("sidecar");
    let bin = base.join("VV Remote.app/Contents/MacOS");
    fs::create_dir_all(&bin).unwrap();
    let exe = bin.join("vv-remote");
    let name = "vv-stage-worker";
    let worker = bin.join(name);
    assert!(sidecar(&exe, name).is_none());
    fs::write(&worker, b"STAGE_STUB").unwrap();
    fs::set_permissions(&worker, Permissions::from_mode(0o755)).unwrap();
    assert!(sidecar(&exe, name).is_none());
    fs::write(&worker, [0; 2048]).unwrap();
    assert_eq!(sidecar(&exe, name), Some(worker.clone()));
    symlink(&worker, bin.join("vv-host-daemon")).unwrap();
    assert!(sidecar(&exe, "vv-host-daemon").is_none());
    fs::set_permissions(&worker, Permissions::from_mode(0o644)).unwrap();
    assert!(sidecar(&exe, name).is_none());
    fs::remove_dir_all(&base).unwrap();
}

#[cfg(test)]
fn test_home(label: &str) -> PathBuf {
    use std::os::unix::fs::DirBuilderExt;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let home = PathBuf::from(format!("/tmp/vv-{label}-{}-{nonce}", std::process::id()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&home)
        .unwrap();
    home
}

// The packaged-build job stages the actual C++ binaries before running cargo
// test. Exercise the same IPC and process paths without using any paired host.
#[cfg(all(test, vv_mac_real_sidecars, feature = "desktop-shell"))]
#[tokio::test]
async fn staged_mac_processes_accept_workbench_protocols() {
    use crate::host_ipc_client::HostIpcClient;
    use crate::stage_supervisor::{StageLaunchRequest, StageLifecyclePhase, StageSupervisor};
    use serde_json::json;
    use std::fs;
    use tokio::time::{Duration, sleep, timeout};
    // cargo test runs before bundling. A test harness's executable path is not
    // the app's path, and the Cargo cache may not contain Tauri's loose copies.
    // Use the same externalBin inputs and suffix removal as the app bundler.
    let home = test_home("host");
    let bin = home.join("VV Remote.app/Contents/MacOS");
    fs::create_dir_all(&bin).unwrap();
    let inputs = Path::new(env!("CARGO_MANIFEST_DIR")).join("binaries");
    let target = env!("TAURI_ENV_TARGET_TRIPLE");
    for name in ["vv-host-daemon", "vv-stage-worker"] {
        let source = inputs.join(format!("{name}-{target}"));
        fs::copy(&source, bin.join(name))
            .unwrap_or_else(|e| panic!("Could not stage {}: {e}", source.display()));
    }
    let exe = bin.join("vv-remote");
    let worker = sidecar(&exe, "vv-stage-worker").expect("stage worker must ship beside the app");
    let supervisor = StageSupervisor::new(Some(worker));
    let mut ready = 0;
    let launch = supervisor.launch_stage_session(
        StageLaunchRequest {
            target_endpoint: "127.0.0.1:47999".into(),
            client_ed25519_pubkey_hex: "a".repeat(64),
            pinned_server_ed25519_hex: "b".repeat(64),
            app_id: 1,
            width: 1280,
            height: 720,
            fps_x100: 6000,
            target_max_bitrate_kbps: 8000,
            display_index: 0,
            enable_hdr10: false,
            enable_duplex_mic: false,
            target_supports_vsp1: true,
            client_pkcs8_hex: String::new(),
            easytier_pipe_json: String::new(),
        },
        "",
        true,
        || ready += 1,
    );
    let status = timeout(Duration::from_secs(10), launch).await.unwrap();
    assert_eq!(status.phase, StageLifecyclePhase::ExitedCleanly);
    assert_eq!(ready, 1);

    let daemon = sidecar(&exe, "vv-host-daemon").expect("daemon must ship beside the app");
    let store = home.join("Library/Application Support/VVRemote");
    fs::create_dir_all(&store).unwrap();
    fs::write(store.join("host_daemon_state.json"), json!({
        "host_enabled":false, "config":{"sunshine_name":"Mac IPC test", "enable_discovery":false,
            "easytier_enabled":false, "upnp":false}
    }).to_string()).unwrap();
    let socket = home.join("ipc/ctrl.sock");
    let ipc = HostIpcClient::new(socket.to_str().unwrap());
    let mut child = tokio::process::Command::new(daemon)
        .env("HOME", &home)
        .arg("--ipc-endpoint")
        .arg(&socket)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    timeout(Duration::from_secs(15), async {
        loop {
            assert!(
                child.try_wait().unwrap().is_none(),
                "Mac daemon exited at startup"
            );
            if ipc.call_raw_ipc("host.ping", json!({})).await.is_ok() {
                break;
            }
            sleep(Duration::from_millis(25)).await;
        }
        let status = ipc
            .call_raw_ipc("host.get_status", json!({}))
            .await
            .unwrap();
        assert_eq!(status["host_name"], "Mac IPC test");
        assert_eq!(status["os_family"], "macos");
        assert_eq!(status["quic_running"], false);
        let result = ipc.call_raw_ipc("host.shutdown", json!({})).await.unwrap();
        assert_eq!(result["shutting_down"], true);
        assert!(child.wait().await.unwrap().success());
    })
    .await
    .expect("Mac daemon startup/IPC/shutdown timed out");
    fs::remove_dir_all(home).unwrap();
}
