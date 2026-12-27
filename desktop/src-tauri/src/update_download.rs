//! Background desktop updates with per-download progress, cancellation and tray state.

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppUpdateDownloadStatus {
    pub revision: u64,
    pub active: bool,
    pub phase: String,
    pub version: String,
    pub build: u32,
    pub asset_name: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub percent: u8,
    pub message: String,
    pub is_error: bool,
}

impl Default for AppUpdateDownloadStatus {
    fn default() -> Self {
        Self {
            revision: 0,
            active: false,
            phase: "idle".into(),
            version: String::new(),
            build: 0,
            asset_name: String::new(),
            downloaded_bytes: 0,
            total_bytes: 0,
            percent: 0,
            message: String::new(),
            is_error: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamCopyError {
    Cancelled,
    IoOrSizeExceeded,
}

pub fn copy_stream_with_progress_and_cancel(
    reader: &mut dyn Read,
    writer: &mut dyn Write,
    expected_size: u64,
    max_bytes: u64,
    cancel: Option<&AtomicBool>,
    mut on_progress: impl FnMut(u64, u64, u8),
) -> Result<u64, StreamCopyError> {
    let ceiling = if expected_size == 0 {
        max_bytes
    } else {
        expected_size.min(max_bytes)
    };
    let mut buf = [0u8; 32 * 1024];
    let mut written: u64 = 0;
    let mut last_pct: i16 = -1;
    loop {
        if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            return Err(StreamCopyError::Cancelled);
        }
        let n = reader
            .read(&mut buf)
            .map_err(|_| StreamCopyError::IoOrSizeExceeded)?;
        if n == 0 {
            break;
        }
        written = written.saturating_add(n as u64);
        if written > ceiling {
            return Err(StreamCopyError::IoOrSizeExceeded);
        }
        writer
            .write_all(&buf[..n])
            .map_err(|_| StreamCopyError::IoOrSizeExceeded)?;
        if let Some(pct) = written.saturating_mul(100).checked_div(expected_size) {
            let pct = pct.min(99) as u8;
            if i16::from(pct) != last_pct {
                last_pct = i16::from(pct);
                on_progress(written, expected_size, pct);
            }
        } else {
            on_progress(written, 0, 0);
        }
    }
    if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Err(StreamCopyError::Cancelled);
    }
    if written == 0 || (expected_size != 0 && written != expected_size) {
        return Err(StreamCopyError::IoOrSizeExceeded);
    }
    Ok(written)
}

#[derive(Default)]
struct DownloadState {
    status: AppUpdateDownloadStatus,
    owner: Option<Arc<AtomicBool>>,
}

#[derive(Default)]
pub struct UpdaterDownloadTracker {
    state: Mutex<DownloadState>,
}

impl UpdaterDownloadTracker {
    pub fn snapshot(&self) -> AppUpdateDownloadStatus {
        self.state
            .lock()
            .map(|g| g.status.clone())
            .unwrap_or_default()
    }

    #[allow(clippy::result_large_err)]
    pub fn begin_or_existing(
        &self,
        version: &str,
        build: u32,
        asset_name: &str,
    ) -> Result<Arc<AtomicBool>, AppUpdateDownloadStatus> {
        let mut guard = self.state.lock().expect("updater status mutex");
        if guard.status.active {
            return Err(guard.status.clone());
        }
        let flag = Arc::new(AtomicBool::new(false));
        guard.owner = Some(flag.clone());
        guard.status = AppUpdateDownloadStatus {
            revision: guard.status.revision + 1,
            active: true,
            phase: "downloading".into(),
            version: version.to_string(),
            build,
            asset_name: asset_name.to_string(),
            downloaded_bytes: 0,
            total_bytes: 0,
            percent: 0,
            message: String::new(),
            is_error: false,
        };
        Ok(flag)
    }

    // A retry can have the exact same asset and build as the cancelled request.
    // The worker keeps its own Arc alive, so its identity cannot be reused.
    fn change(
        &self,
        owner: &Arc<AtomicBool>,
        f: impl FnOnce(&mut AppUpdateDownloadStatus),
    ) -> bool {
        let mut state = self.state.lock().expect("updater status mutex");
        if !state
            .owner
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, owner))
        {
            return false;
        }
        state.status.revision += 1;
        f(&mut state.status);
        if !state.status.active {
            state.owner = None;
        }
        true
    }

    fn update_progress(
        &self,
        owner: &Arc<AtomicBool>,
        downloaded: u64,
        total: u64,
        percent: u8,
    ) -> bool {
        self.change(owner, |s| {
            s.downloaded_bytes = downloaded;
            s.total_bytes = total;
            s.percent = percent;
        })
    }

    fn set_verifying(&self, owner: &Arc<AtomicBool>) -> bool {
        self.change(owner, |s| {
            s.phase = "verifying".into();
            s.percent = 99;
        })
    }

    fn claim_launch(&self, owner: &Arc<AtomicBool>) -> bool {
        self.change(owner, |s| s.phase = "launching".into())
    }

    pub fn cancel(&self) -> AppUpdateDownloadStatus {
        let mut state = self.state.lock().expect("updater status mutex");
        if state.status.phase != "launching"
            && let Some(flag) = state.owner.take()
        {
            flag.store(true, Ordering::Release);
            state.status.revision += 1;
            state.status.active = false;
            state.status.phase = "cancelled".into();
            state.status.percent = 0;
            state.status.message = crate::ui_language::update_cancelled().into();
            state.status.is_error = false;
        }
        state.status.clone()
    }

    fn finish(&self, owner: &Arc<AtomicBool>, phase: &str, message: String) -> bool {
        self.change(owner, |s| {
            s.active = false;
            s.phase = phase.into();
            s.percent = if phase == "launched" { 100 } else { 0 };
            s.message = message;
            s.is_error = phase == "failed";
        })
    }
}

#[cfg(feature = "desktop-shell")]
enum BgUpdateOutcomeErr {
    Cancelled,
    Message(String),
}

#[cfg(feature = "desktop-shell")]
#[allow(clippy::too_many_arguments)]
fn download_and_launch_background(
    app: &tauri::AppHandle,
    cache: &std::path::Path,
    version: &str,
    name: &str,
    build: u32,
    previews: bool,
    route: crate::network_settings::WebRoute,
    cancel: &Arc<AtomicBool>,
) -> Result<String, BgUpdateOutcomeErr> {
    use tauri::Manager;
    let map_msg = BgUpdateOutcomeErr::Message;
    let client = crate::app_updater::update_client_with_route(route).map_err(map_msg)?;
    let report = crate::app_updater::latest_report(&client, previews).map_err(map_msg)?;
    if report.latest_build != build {
        return Err(map_msg(crate::ui_language::update_bad_name().into()));
    }
    crate::app_updater::validate_selection(&report, version, name).map_err(map_msg)?;
    if cancel.load(Ordering::Acquire) {
        return Err(BgUpdateOutcomeErr::Cancelled);
    }
    let sums = if report.sha256_url.is_empty() {
        None
    } else {
        Some(crate::app_updater::fetch_metadata(&client, &report.sha256_url).map_err(map_msg)?)
    };
    let expected =
        crate::app_updater::verified_checksum(&report, sums.as_deref()).map_err(map_msg)?;
    let st = app.state::<crate::AppDaemonState>();
    let path = crate::app_updater::stage_installer_with_progress(
        cache,
        &report,
        &expected,
        Some(cancel),
        || {
            let response = client
                .get(&report.asset_url)
                .timeout(std::time::Duration::from_secs(300))
                .send()
                .and_then(|r| r.error_for_status())
                .map_err(|_| crate::ui_language::update_download_failed().to_string())?;
            Ok(Box::new(response))
        },
        |dl, tot, pct| {
            if st.update_download.update_progress(cancel, dl, tot, pct) {
                crate::ui_events::emit_download_status(app, &st.update_download.snapshot());
            }
        },
        || {
            if st.update_download.set_verifying(cancel) {
                crate::ui_events::emit_download_status(app, &st.update_download.snapshot());
            }
        },
    )
    .map_err(|opt| opt.map_or(BgUpdateOutcomeErr::Cancelled, BgUpdateOutcomeErr::Message))?;
    if cancel.load(Ordering::Acquire) {
        return Err(BgUpdateOutcomeErr::Cancelled);
    }
    if st.stage_sup.status().active_worker_pid.is_some() {
        return Err(map_msg(crate::ui_language::update_busy().into()));
    }
    if !st.update_download.claim_launch(cancel) {
        return Err(BgUpdateOutcomeErr::Cancelled);
    }
    crate::ui_events::emit_download_status(app, &st.update_download.snapshot());
    crate::app_updater::launch_verified_installer(&path).map_err(map_msg)?;
    Ok(crate::ui_language::update_launched(name))
}

#[cfg(feature = "desktop-shell")]
pub mod commands {
    use super::*;
    use crate::AppDaemonState;
    use tauri::State;

    #[tauri::command]
    pub fn get_app_update_download_status(
        state: State<'_, AppDaemonState>,
    ) -> AppUpdateDownloadStatus {
        state.update_download.snapshot()
    }

    #[tauri::command]
    pub fn cancel_app_update_download(
        app: tauri::AppHandle,
        state: State<'_, AppDaemonState>,
    ) -> AppUpdateDownloadStatus {
        let snap = state.update_download.cancel();
        crate::ui_events::emit_download_status(&app, &snap);
        snap
    }

    #[tauri::command]
    pub async fn start_app_update_download(
        app: tauri::AppHandle,
        asset_name: String,
        version: String,
        build: u32,
        previews: bool,
        state: State<'_, AppDaemonState>,
    ) -> Result<AppUpdateDownloadStatus, String> {
        use tauri::Manager;
        if state.stage_sup.status().active_worker_pid.is_some() {
            return Err(crate::ui_language::update_busy().into());
        }
        let cancel_flag =
            match state
                .update_download
                .begin_or_existing(&version, build, &asset_name)
            {
                Ok(flag) => flag,
                Err(existing) => return Ok(existing),
            };
        let root = match app.path().app_cache_dir() {
            Ok(dir) => dir,
            Err(_) => {
                let msg = crate::ui_language::update_download_failed().to_string();
                state
                    .update_download
                    .finish(&cancel_flag, "failed", msg.clone());
                return Err(msg);
            }
        };
        let route = state.network.web_route();
        let initial = state.update_download.snapshot();
        let app_bg = app.clone();
        tauri::async_runtime::spawn(async move {
            let app_inner = app_bg.clone();
            let worker_flag = Arc::clone(&cancel_flag);
            let outcome = tokio::task::spawn_blocking(move || {
                download_and_launch_background(
                    &app_inner,
                    &root,
                    &version,
                    &asset_name,
                    build,
                    previews,
                    route,
                    &worker_flag,
                )
            })
            .await;
            let st = app_bg.state::<AppDaemonState>();
            let (phase, message) = match outcome {
                Ok(Ok(msg)) => ("launched", msg),
                Ok(Err(BgUpdateOutcomeErr::Cancelled)) => {
                    ("cancelled", crate::ui_language::update_cancelled().into())
                }
                Ok(Err(BgUpdateOutcomeErr::Message(err))) => ("failed", err),
                Err(join_err) => ("failed", join_err.to_string()),
            };
            if st.update_download.finish(&cancel_flag, phase, message) {
                crate::ui_events::emit_download_status(&app_bg, &st.update_download.snapshot());
            }
        });
        Ok(initial)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn immediate_retry_owns_its_progress_and_cancel_flag() {
        let t = UpdaterDownloadTracker::default();
        let first = t.begin_or_existing("1.0.3", 10027, "test.exe").unwrap();
        let stopped = t.cancel();
        assert_eq!(stopped.phase, "cancelled");
        assert!(first.load(Ordering::Acquire));
        let retry = t.begin_or_existing("1.0.3", 10027, "test.exe").unwrap();
        assert!(t.snapshot().revision > stopped.revision);
        assert!(t.update_progress(&retry, 20, 100, 20));
        assert!(!t.update_progress(&first, 99, 100, 99));
        assert!(!t.set_verifying(&first));
        assert!(!t.claim_launch(&first));
        assert!(!t.finish(&first, "cancelled", "stale".into()));
        assert_eq!(t.snapshot().phase, "downloading");
        assert_eq!(t.snapshot().percent, 20);
        assert_eq!(t.cancel().phase, "cancelled");
        assert!(retry.load(Ordering::Acquire));
    }

    #[test]
    fn installer_handoff_has_a_single_owner() {
        let t = UpdaterDownloadTracker::default();
        let owner = t.begin_or_existing("1.0.3", 10027, "test.exe").unwrap();
        assert!(t.set_verifying(&owner));
        assert!(t.claim_launch(&owner));
        assert_eq!(t.cancel().phase, "launching");
        assert!(!owner.load(Ordering::Acquire));
        assert!(t.begin_or_existing("1.0.3", 10027, "test.exe").is_err());
        assert!(t.finish(&owner, "launched", "ok".into()));
        assert_eq!(t.snapshot().percent, 100);
        assert!(!t.snapshot().active);
    }

    #[test]
    fn chunked_copy_reports_monotonic_progress_and_aborts_immediately_on_cancel() {
        let payload = vec![0x42u8; 90 * 1024];
        let mut out = Vec::new();
        let mut seen = Vec::new();
        let written = copy_stream_with_progress_and_cancel(
            &mut payload.as_slice(),
            &mut out,
            payload.len() as u64,
            1024 * 1024,
            None,
            |_, _, pct| seen.push(pct),
        )
        .unwrap();
        assert_eq!(written, payload.len() as u64);
        assert_eq!(out.len(), payload.len());
        assert!(!seen.is_empty() && seen.windows(2).all(|w| w[0] <= w[1]));

        let cancel = AtomicBool::new(true);
        let mut aborted_out = Vec::new();
        let err = copy_stream_with_progress_and_cancel(
            &mut payload.as_slice(),
            &mut aborted_out,
            payload.len() as u64,
            1024 * 1024,
            Some(&cancel),
            |_, _, _| {},
        )
        .unwrap_err();
        assert_eq!(err, StreamCopyError::Cancelled);
        assert!(aborted_out.is_empty());
    }
}
