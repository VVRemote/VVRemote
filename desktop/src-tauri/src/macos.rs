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
    fn vv_mac_pick_paths(folder: bool, title: *const c_char, initial: *const c_char) -> *mut c_char;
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
    AutostartStatus { enabled, service_registered: false, user_logon_registered: enabled }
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
    let application = Submenu::with_items(app, crate::ui_language::app_name(), true, &[
        &PredefinedMenuItem::about(app, None, None)?,
        &PredefinedMenuItem::separator(app)?,
        &PredefinedMenuItem::services(app, None)?,
        &PredefinedMenuItem::separator(app)?,
        &PredefinedMenuItem::hide(app, None)?,
        &PredefinedMenuItem::hide_others(app, None)?,
        &PredefinedMenuItem::separator(app)?,
        &quit,
    ])?;
    menu.insert(&application, 0)?;
    app.set_menu(menu)?;
    Ok(())
}

pub(super) fn pick_paths(folder: bool, initial: &str) -> Vec<String> {
    let title = if folder { crate::ui_language::download_dialog() } else { crate::ui_language::upload_dialog() };
    let (Ok(title), Ok(initial)) = (CString::new(title), CString::new(initial)) else {
        return Vec::new();
    };
    // SAFETY: both NUL-terminated inputs live through the synchronous call.
    let ptr = unsafe { vv_mac_pick_paths(folder, title.as_ptr(), initial.as_ptr()) };
    if ptr.is_null() { return Vec::new(); }
    // SAFETY: the bridge returns a private strndup allocation. Deserialize owned
    // strings before freeing it, including when decoding fails.
    let paths = serde_json::from_slice(unsafe { CStr::from_ptr(ptr) }.to_bytes());
    unsafe { libc::free(ptr.cast()) };
    paths.unwrap_or_default()
}

#[cfg(feature = "desktop-shell")]
#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Permission { Screen, Input }

#[cfg(feature = "desktop-shell")]
#[tauri::command]
pub async fn macos_host_permissions(request: Option<Permission>) -> Result<serde_json::Value, String> {
    let requested = match request {
        None => 0,
        Some(Permission::Screen) => 1,
        Some(Permission::Input) => 2,
    };
    tokio::task::spawn_blocking(move || {
        // SAFETY: the native side receives only this validated request id.
        let flags = unsafe { vv_mac_permissions(requested) };
        serde_json::json!({ "screen": flags & 1 != 0, "input": flags & 2 != 0 })
    }).await.map_err(|error| error.to_string())
}
