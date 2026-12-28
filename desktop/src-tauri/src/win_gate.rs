//! Transient WebView lifecycle gate (`WinGate`, `unified-desktop-ui-fusion-architecture.md` §2, §3.1, §4.2):
//! - WebView is created **only on demand** when the user opens the workbench (`lobby`);
//! - Initial & minimum logical window dimensions adapt dynamically to the monitor's physical resolution
//!   and OS DPI scale factor (`100%`..`250%`), preventing window overflow on 1080p @ `150%`/`175%` laptops
//!   while utilizing comfortable workspace geometry on 2K/4K displays;
//! - Closing the window to tray or receiving `STAGE_READY` from `vv-stage-worker` calls
//!   `lobby_window.close()`, causing WebView2 / WebKit renderer subprocesses to exit completely
//!   (`0 MB` resident browser RAM during idle tray standby or 4K 240Hz fullscreen streaming!).
//!   During an upload batch the workbench is hidden until the queue drains.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Computes `(init_w, init_h, min_w, min_h)` in **logical pixels** for a monitor with physical pixel
/// size `(phys_w, phys_h)` and OS DPI `scale_factor` (e.g. `1.0`, `1.25`, `1.5`, `1.75`, `2.0`).
pub fn compute_dpi_safe_window_geometry(
    phys_w: u32,
    phys_h: u32,
    scale_factor: f64,
) -> (f64, f64, f64, f64) {
    let safe_scale = if scale_factor.is_finite() && scale_factor > 0.5 {
        scale_factor
    } else {
        1.0
    };
    let logical_screen_w = (f64::from(phys_w.max(800)) / safe_scale).max(640.0);
    // Reserve ~56 logical px for Windows taskbar / macOS dock + menu bar work-area margin.
    let logical_work_h = ((f64::from(phys_h.max(600)) / safe_scale) - 56.0).max(460.0);

    let min_w = 760.0_f64.min((logical_screen_w * 0.88).floor());
    let min_h = 500.0_f64.min((logical_work_h * 0.86).floor());

    let init_w = (logical_screen_w * 0.86).floor().clamp(min_w, 1340.0);
    let init_h = (logical_work_h * 0.88).floor().clamp(min_h, 860.0);

    (init_w, init_h, min_w, min_h)
}

#[derive(Default)]
struct UploadQueue {
    page: u32,
    active: bool,
    hidden: bool,
}

#[derive(Default)]
pub struct WinGateTracker {
    explicit_quit_requested: AtomicBool,
    webview_currently_alive: AtomicBool,
    upload_queue: std::sync::Mutex<UploadQueue>,
    window_closing_until_ms: AtomicU64,
}

/// A normal second launch wakes the existing window immediately. A deliberate
/// restart must first let the previous event loop release its session lock.
pub fn acquire_for_launch<T>(relaunch: bool, show: bool, mut acquire: impl FnMut(bool) -> Option<T>) -> Option<T> {
    if relaunch {
        for _ in 0..160 {
            if let Some(guard) = acquire(false) { return Some(guard); }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    acquire(show)
}

#[test]
fn relaunch_waits_without_waking_the_old_window() {
    let mut calls = vec![];
    let result = acquire_for_launch(true, true, |show| {
        calls.push(show);
        (calls.len() == 2).then_some(23)
    });
    assert_eq!(result, Some(23));
    assert_eq!(calls, [false, false]);
    assert!(acquire_for_launch(false, true, Some).unwrap());
}

impl WinGateTracker {
    pub const fn new() -> Self {
        Self {
            explicit_quit_requested: AtomicBool::new(false),
            webview_currently_alive: AtomicBool::new(false),
            upload_queue: std::sync::Mutex::new(UploadQueue { page: 0, active: false, hidden: false }),
            window_closing_until_ms: AtomicU64::new(0),
        }
    }

    fn now_epoch_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    }

    pub fn note_window_closing_to_tray(&self) {
        self.window_closing_until_ms
            .store(Self::now_epoch_ms().saturating_add(650), Ordering::Release);
    }

    pub fn is_window_closing_to_tray(&self) -> bool {
        let deadline = self.window_closing_until_ms.load(Ordering::Acquire);
        deadline != 0 && Self::now_epoch_ms() <= deadline
    }

    pub fn request_explicit_quit(&self) {
        self.explicit_quit_requested.store(true, Ordering::Release);
    }

    pub fn is_explicit_quit_requested(&self) -> bool {
        self.explicit_quit_requested.load(Ordering::Acquire)
    }

    // The same native window can outlive many JavaScript contexts. A
    // document reload invalidates its queue even when pagehide never ran.
    fn begin_document(&self) -> bool {
        let mut queue = self.upload_queue.lock().unwrap();
        queue.page = queue.page.wrapping_add(1);
        queue.active = false;
        std::mem::take(&mut queue.hidden)
    }

    fn upload_page(&self) -> u32 {
        self.upload_queue.lock().unwrap().page
    }

    fn set_upload_queue_active(&self, page: u32, active: bool) -> Option<bool> {
        let mut queue = self.upload_queue.lock().unwrap();
        if page != queue.page { return None; }
        queue.active = active;
        Some(!active && std::mem::take(&mut queue.hidden))
    }

    fn defer_close_for_upload(&self) -> bool {
        let mut queue = self.upload_queue.lock().unwrap();
        if !queue.active || self.is_explicit_quit_requested() {
            return false;
        }
        queue.hidden = true;
        true
    }

    pub fn mark_webview_opened(&self) {
        self.upload_queue.lock().unwrap().hidden = false;
        self.webview_currently_alive.store(true, Ordering::Release);
    }

    pub fn mark_webview_destroyed_zero_ram(&self) {
        self.begin_document();
        self.webview_currently_alive.store(false, Ordering::Release);
    }

    pub fn is_webview_alive(&self) -> bool {
        self.webview_currently_alive.load(Ordering::Acquire)
    }

    /// Returns `true` when `RunEvent::ExitRequested` MUST call `api.prevent_exit()` to keep the
    /// `< 8 MB` tray daemon alive after `lobby_window.close()` destroys the last WebView.
    pub fn should_prevent_process_exit(&self) -> bool {
        !self.is_explicit_quit_requested()
    }
}

#[cfg(feature = "desktop-shell")]
pub mod tauri_shell {
    use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

    use super::compute_dpi_safe_window_geometry;
    use crate::AppDaemonState;

    pub const LOBBY_WINDOW_LABEL: &str = "lobby";

    /// Task Manager renders the grouped row from the EXE and the window row
    /// from WM_GETICON. Load both HICON sizes from the same multi-size resource
    /// so Windows builds the monochrome AND mask from the original icon.
    #[cfg(windows)]
    fn apply_window_icons(win: &tauri::WebviewWindow) {
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_SHARED, LoadImageW, SM_CXICON, SM_CXSMICON,
            SendMessageW, WM_SETICON,
        };
        let Ok(hwnd) = win.hwnd() else { return };
        // SAFETY: The HWND belongs to this live WebView. LR_SHARED retains
        // each icon in our executable module for the entire window lifetime.
        unsafe {
            let module = GetModuleHandleW(std::ptr::null());
            if module.is_null() { return }
            let dpi = GetDpiForWindow(hwnd.0);
            for (slot, metric) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
                let px = GetSystemMetricsForDpi(metric, dpi);
                // Keep 32512 for the launcher. The window uses the transparent mark.
                let icon = LoadImageW(module, 32513usize as *const u16, IMAGE_ICON, px, px, LR_SHARED);
                if !icon.is_null() {
                    SendMessageW(hwnd.0, WM_SETICON, slot as usize, icon as isize);
                }
            }
        }
    }

    pub fn open_or_focus_lobby_webview(app: &AppHandle) -> Result<(), String> {
        let state = app.state::<AppDaemonState>();
        if let Some(existing) = app.get_webview_window(LOBBY_WINDOW_LABEL) {
            let _ = existing.show();
            let _ = existing.unminimize();
            let _ = existing.set_focus();
            state.win_gate.mark_webview_opened();
            return Ok(());
        }

        let (phys_w, phys_h, scale) = app
            .primary_monitor()
            .ok()
            .flatten()
            .map(|m| {
                let sz = m.size();
                (sz.width, sz.height, m.scale_factor())
            })
            .unwrap_or((1920, 1080, 1.0));
        let (init_w, init_h, min_w, min_h) =
            compute_dpi_safe_window_geometry(phys_w, phys_h, scale);

        let win = WebviewWindowBuilder::new(
            app,
            LOBBY_WINDOW_LABEL,
            WebviewUrl::App("index.html".into()),
        )
        .icon(crate::interface_icon().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?
        .title(crate::ui_language::app_name())
        .on_page_load(|window, payload| {
            if matches!(payload.event(), tauri::webview::PageLoadEvent::Started)
                && window.state::<AppDaemonState>().win_gate.begin_document()
                && matches!(window.is_visible(), Ok(false))
            {
                let _ = window.close();
            }
        })
        .initialization_script(format!(
            "window.__VV_LANGUAGE__='{}';window.__VV_SYSTEM_LANGUAGE__='{}';",
            state.store.language().tag(), crate::ui_language::system_language().tag(),
        ))
        .inner_size(init_w, init_h)
        .min_inner_size(min_w, min_h)
        .center();
        let theme = state.store.theme();
        let win = win.theme(theme.native())
            .initialization_script(format!("window.__VV_APPEARANCE__='{}';", theme.tag()));
        let win = state.network.configure_webview(win)?.build()
            .map_err(|e| format!("Failed to build transient lobby WebView: {e}"))?;

        #[cfg(windows)]
        apply_window_icons(&win);
        state.win_gate.mark_webview_opened();
        let app_for_ev = app.clone();
        win.on_window_event(move |event| {
            #[cfg(windows)]
            if matches!(event, tauri::WindowEvent::ScaleFactorChanged { .. })
                && let Some(window) = app_for_ev.get_webview_window(LOBBY_WINDOW_LABEL)
            {
                apply_window_icons(&window);
            }
            if let tauri::WindowEvent::DragDrop(drag_ev) = event {
                match drag_ev {
                    tauri::DragDropEvent::Enter { .. } | tauri::DragDropEvent::Over { .. } => {
                        let _ = app_for_ev.emit("vibe://file-drag", true);
                    }
                    tauri::DragDropEvent::Leave => {
                        let _ = app_for_ev.emit("vibe://file-drag", false);
                    }
                    tauri::DragDropEvent::Drop { paths, .. } => {
                        let _ = app_for_ev.emit("vibe://file-drag", false);
                        let utf8_paths: Vec<String> = paths
                            .iter()
                            .map(|p| p.to_string_lossy().into_owned())
                            .filter(|s| !s.trim().is_empty())
                            .collect();
                        if !utf8_paths.is_empty() {
                            let _ = app_for_ev.emit("vibe://file-drop", utf8_paths);
                        }
                    }
                    _ => {}
                }
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let st = app_for_ev.state::<AppDaemonState>();
                if st.win_gate.defer_close_for_upload()
                    && let Some(window) = app_for_ev.get_webview_window(LOBBY_WINDOW_LABEL)
                {
                    api.prevent_close();
                    st.exit_requests.clear();
                    let _ = window.hide();
                    return;
                }
                st.win_gate.note_window_closing_to_tray();
            }
            if matches!(event, tauri::WindowEvent::Destroyed) {
                let st = app_for_ev.state::<AppDaemonState>();
                st.win_gate.note_window_closing_to_tray();
                st.exit_requests.clear();
                st.win_gate.mark_webview_destroyed_zero_ram();
            }
        });
        Ok(())
    }

    #[tauri::command]
    pub fn upload_queue_page(state: tauri::State<'_, AppDaemonState>) -> u32 {
        state.win_gate.upload_page()
    }

    #[tauri::command]
    pub fn set_upload_queue_active(page: u32, active: bool, app: AppHandle) -> Result<(), String> {
        let state = app.state::<AppDaemonState>();
        let close = state.win_gate.set_upload_queue_active(page, active)
            .ok_or_else(|| crate::ui_language::invalid_transfer_id().to_owned())?;
        if close
            && let Some(window) = app.get_webview_window(LOBBY_WINDOW_LABEL)
            && matches!(window.is_visible(), Ok(false))
        {
            let _ = window.close();
        }
        Ok(())
    }

    /// Destroys the WebView window (`close()`) so browser subprocess RAM drops to `0 MB`.
    pub fn destroy_lobby_webview_to_zero_ram(app: &AppHandle) {
        let state = app.state::<AppDaemonState>();
        state.win_gate.note_window_closing_to_tray();
        if let Some(existing) = app.get_webview_window(LOBBY_WINDOW_LABEL) {
            // CloseRequested may hide a busy window. Only Destroyed releases it.
            let _ = existing.close();
        } else {
            state.win_gate.mark_webview_destroyed_zero_ram();
        }
    }

    pub struct SessionInstanceGuard {
        #[cfg(windows)]
        _mutex_handle: isize,
        #[cfg(windows)]
        show_event_handle: isize,
        #[cfg(target_os = "macos")]
        _owner: crate::macos_instance::OwnerLock,
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        listener: std::os::unix::net::UnixListener,
    }

    #[cfg(windows)]
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateMutexW(attrs: *const core::ffi::c_void, initial_owner: i32, name: *const u16) -> isize;
        fn CreateEventW(attrs: *const core::ffi::c_void, manual_reset: i32, initial_state: i32, name: *const u16) -> isize;
        fn SetEvent(handle: isize) -> i32;
        fn WaitForSingleObject(handle: isize, timeout_ms: u32) -> u32;
        fn CloseHandle(handle: isize) -> i32;
        fn GetLastError() -> u32;
    }

    impl Drop for SessionInstanceGuard {
        fn drop(&mut self) {
            #[cfg(windows)]
            unsafe {
                if self.show_event_handle != 0 {
                    let _ = CloseHandle(self.show_event_handle);
                }
                if self._mutex_handle != 0 {
                    let _ = CloseHandle(self._mutex_handle);
                }
            }
        }
    }

    /// Ensures at most one `vv-remote` tray/workbench process runs per Windows user session
    /// (`Local\` namespace allows User A and User B to each run their own session tray cleanly).
    pub fn acquire_session_single_instance(wake_existing_ui: bool) -> Option<SessionInstanceGuard> {
        #[cfg(windows)]
        {
            const ERROR_ALREADY_EXISTS: u32 = 183;
            let mtx_name: Vec<u16> = "Local\\VVRemoteWorkbenchSingleInstance\0".encode_utf16().collect();
            let evt_name: Vec<u16> = "Local\\VVRemoteWorkbenchShowEvent\0".encode_utf16().collect();
            unsafe {
                let evt = CreateEventW(std::ptr::null(), 0, 0, evt_name.as_ptr());
                let mtx = CreateMutexW(std::ptr::null(), 0, mtx_name.as_ptr());
                if mtx != 0 && GetLastError() == ERROR_ALREADY_EXISTS {
                    if wake_existing_ui && evt != 0 {
                        let _ = SetEvent(evt);
                    }
                    if evt != 0 {
                        let _ = CloseHandle(evt);
                    }
                    let _ = CloseHandle(mtx);
                    return None;
                }
                Some(SessionInstanceGuard {
                    _mutex_handle: mtx,
                    show_event_handle: evt,
                })
            }
        }
        #[cfg(target_os = "linux")]
        {
            crate::linux_instance::acquire(wake_existing_ui).map(|listener| SessionInstanceGuard { listener })
        }
        #[cfg(target_os = "macos")]
        {
            crate::macos_instance::acquire(wake_existing_ui)
                .map(|(_owner, listener)| SessionInstanceGuard { _owner, listener })
        }
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = wake_existing_ui;
            Some(SessionInstanceGuard {})
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub type SessionWakeHandle = std::os::unix::net::UnixListener;
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub type SessionWakeHandle = isize;

    pub fn session_wake_handle(guard: &SessionInstanceGuard) -> Option<SessionWakeHandle> {
        #[cfg(windows)]
        {
            (guard.show_event_handle != 0).then_some(guard.show_event_handle)
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            guard.listener.try_clone().ok()
        }
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = guard;
            None
        }
    }

    pub fn spawn_session_wake_listener_handle(evt: SessionWakeHandle, app: AppHandle) {
        #[cfg(windows)]
        {
            if evt == 0 {
                return;
            }
            std::thread::spawn(move || {
                loop {
                    let rc = unsafe { WaitForSingleObject(evt, 500) };
                    if rc == 0 {
                        let handle = app.clone();
                        let _ = app.run_on_main_thread(move || {
                            let _ = open_or_focus_lobby_webview(&handle);
                        });
                    } else if rc != 258 {
                        break;
                    }
                }
            });
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        std::thread::spawn(move || {
            #[cfg(target_os = "linux")]
            use crate::linux_instance::is_local_user;
            #[cfg(target_os = "macos")]
            use crate::macos_instance::is_local_user;
            while let Ok((peer, _)) = evt.accept() {
                if !is_local_user(&peer) { continue; }
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || {
                    let _ = open_or_focus_lobby_webview(&handle);
                });
            }
        });
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = (evt, app);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{compute_dpi_safe_window_geometry, WinGateTracker};

    #[test]
    fn windows_icon_has_both_system_sizes_at_each_scale() {
        for bytes in [include_bytes!("../icons/icon.ico").as_slice(), include_bytes!("../icons/interface.ico").as_slice()] {
            check_icon_sizes(bytes);
        }
    }

    fn check_icon_sizes(bytes: &[u8]) {
        let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
        for dpi in (96..=384).step_by(24) {
            for target in [16 * dpi / 96, 32 * dpi / 96] {
                let found = (0..count).any(|index| {
                    let base = 6 + 16 * index;
                    bytes[base] as usize == target && bytes[base + 1] as usize == target
                        && bytes[base + 6] == 32
                });
                assert!(found, "Missing {target}px icon for {dpi} DPI");
            }
        }
    }

    #[test]
    fn dpi_geometry_prevents_taskbar_overflow_across_resolutions_and_scales() {
        // 1080p @ 150% laptop (1280 x 720 logical, ~664px usable height)
        let (w150, h150, min_w150, min_h150) = compute_dpi_safe_window_geometry(1920, 1080, 1.5);
        assert!(w150 <= 1280.0 && w150 >= min_w150);
        assert!(h150 <= 720.0 - 56.0 && h150 >= min_h150);

        // 1080p @ 175% compact laptop (~1097 x 617 logical)
        let (w175, h175, min_w175, min_h175) = compute_dpi_safe_window_geometry(1920, 1080, 1.75);
        assert!(w175 <= 1097.0 && min_w175 <= w175);
        assert!(h175 <= 617.0 - 56.0 && min_h175 <= h175);

        // 4K @ 200% desktop (1920 x 1080 logical -> comfortably hits 1340 x 860 cap)
        let (w4k, h4k, _, _) = compute_dpi_safe_window_geometry(3840, 2160, 2.0);
        assert_eq!(w4k, 1340.0);
        assert_eq!(h4k, 860.0);
    }

    #[test]
    fn uploading_holds_the_hidden_window_until_queue_drain_unless_reopened() {
        let gate = WinGateTracker::new();
        let page = gate.upload_page();
        gate.mark_webview_opened();
        assert!(!gate.defer_close_for_upload());
        assert!(!gate.set_upload_queue_active(page, true).unwrap());
        assert!(gate.defer_close_for_upload());
        assert!(gate.is_webview_alive());
        gate.mark_webview_opened();
        assert!(!gate.set_upload_queue_active(page, false).unwrap());
        gate.set_upload_queue_active(page, true).unwrap();
        assert!(gate.defer_close_for_upload());
        assert!(gate.set_upload_queue_active(page, false).unwrap());
        assert!(!gate.set_upload_queue_active(page, false).unwrap());
        assert!(!gate.defer_close_for_upload());
        gate.set_upload_queue_active(page, true).unwrap();
        gate.request_explicit_quit();
        assert!(!gate.defer_close_for_upload());
    }

    #[test]
    fn reloading_discards_the_old_hold_and_rejects_late_messages() {
        let gate = WinGateTracker::new();
        let old = gate.upload_page();
        assert_eq!(gate.set_upload_queue_active(old, true), Some(false));
        assert!(gate.defer_close_for_upload());
        assert!(gate.begin_document());
        assert!(!gate.defer_close_for_upload());
        let current = gate.upload_page();
        assert_ne!(old, current);
        assert_eq!(gate.set_upload_queue_active(old, true), None);
        assert!(!gate.defer_close_for_upload());
        assert_eq!(gate.set_upload_queue_active(current, true), Some(false));
        assert_eq!(gate.set_upload_queue_active(old, false), None);
        assert!(gate.defer_close_for_upload());
        assert_eq!(gate.set_upload_queue_active(current, false), Some(true));
    }

    #[test]
    fn win_gate_tracker_preserves_zero_ram_tray_lifecycle() {
        let tracker = WinGateTracker::new();
        assert!(!tracker.is_webview_alive());
        assert!(tracker.should_prevent_process_exit());

        tracker.mark_webview_opened();
        assert!(tracker.is_webview_alive());
        tracker.mark_webview_destroyed_zero_ram();
        assert!(!tracker.is_webview_alive());

        tracker.request_explicit_quit();
        assert!(!tracker.should_prevent_process_exit());
    }
}

#[cfg(all(test, feature = "desktop-shell"))]
#[test]
fn interface_mark_has_no_background_tile() {
    let icon = crate::interface_icon().unwrap();
    assert_eq!((icon.width(), icon.height()), (128, 128));
    let rgba = icon.rgba();
    for (x,y) in [(0,0),(64,12),(64,50),(14,64),(114,64),(64,122)] {
        assert_eq!(rgba[4*(y*128+x)+3], 0, "background should be transparent");
    }
    assert!(rgba.chunks_exact(4).filter(|p| p[3] == 255 && p[2] > 170).count() > 4500);
}
