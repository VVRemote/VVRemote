//! Lightweight Tauri -> WebView push notifications so background tray actions,
//! silent update pre-checks, chunked download progress, and native stage exits
//! synchronize an open workbench WebView immediately without polling loops.

#[cfg(feature = "desktop-shell")]
pub const WORKBENCH_SYNC_EVENT: &str = "vvremote://sync";
#[cfg(feature = "desktop-shell")]
pub const UPDATER_REPORT_EVENT: &str = "vvremote://updater-report";
#[cfg(feature = "desktop-shell")]
pub const UPDATER_DOWNLOAD_EVENT: &str = "vvremote://updater-download";
#[cfg(feature = "desktop-shell")]
pub const TERMINAL_DATA_EVENT: &str = "vvremote://terminal-data";
#[cfg(feature = "desktop-shell")]
pub const TERMINAL_EXIT_EVENT: &str = "vvremote://terminal-exit";

#[derive(Clone, Debug, serde::Serialize)]
pub struct TerminalDataPayload {
    pub session_id: String,
    pub device_id: String,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct TerminalExitPayload {
    pub session_id: String,
    pub device_id: String,
    pub exit_code: Option<i32>,
    pub error: Option<String>,
}

#[cfg(feature = "desktop-shell")]
pub fn emit_sync(app: &tauri::AppHandle, scope: &str) {
    use tauri::Emitter;
    let _ = app.emit(WORKBENCH_SYNC_EVENT, scope);
}

#[cfg(feature = "desktop-shell")]
pub fn emit_updater_report(
    app: &tauri::AppHandle,
    report: &crate::app_updater::AppUpdateCheckReport,
) {
    use tauri::Emitter;
    let _ = app.emit(UPDATER_REPORT_EVENT, report);
}

#[cfg(feature = "desktop-shell")]
pub fn emit_download_status(
    app: &tauri::AppHandle,
    status: &crate::update_download::AppUpdateDownloadStatus,
) {
    use tauri::Emitter;
    let _ = app.emit(UPDATER_DOWNLOAD_EVENT, status);
}

#[cfg(feature = "desktop-shell")]
pub fn emit_terminal_data(app: &tauri::AppHandle, payload: &TerminalDataPayload) {
    use tauri::Emitter;
    let _ = app.emit(TERMINAL_DATA_EVENT, payload);
}

#[cfg(feature = "desktop-shell")]
pub fn emit_terminal_exit(app: &tauri::AppHandle, payload: &TerminalExitPayload) {
    use tauri::Emitter;
    let _ = app.emit(TERMINAL_EXIT_EVENT, payload);
}
