//! Background silent update pre-checker, HTTP `ETag` (`If-None-Match` -> `304 Not Modified`)
//! response cache, and native updater preference store (`< 240` lines).

use std::collections::HashMap;
use std::io::Read;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::app_updater::{
    AppUpdateCheckReport, OFFICIAL_LATEST_RELEASE_API, OFFICIAL_RELEASE_LIST_API,
    is_allowed_asset_download_url,
};

pub const AUTO_RECHECK_DEBOUNCE: Duration = Duration::from_secs(120);
const MAX_METADATA_BYTES: u64 = 2 * 1024 * 1024;
const MAX_ETAG_CACHE_ENTRIES: usize = 8;

#[cfg(feature = "desktop-shell")]
const BG_INITIAL_DELAY: Duration = Duration::from_secs(4);
#[cfg(feature = "desktop-shell")]
const BG_POLL_INTERVAL: Duration = Duration::from_secs(15 * 60);

const fn default_auto_check() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdaterPreferences {
    #[serde(default = "default_auto_check")]
    pub auto_check: bool,
    #[serde(default)]
    pub previews: bool,
    #[serde(default)]
    pub ignored_build: u32,
}

impl Default for UpdaterPreferences {
    fn default() -> Self {
        Self {
            auto_check: true,
            previews: false,
            ignored_build: 0,
        }
    }
}

#[derive(Debug, Clone)]
struct CachedHttpText {
    etag: String,
    body: String,
}

static ETAG_CACHE: LazyLock<Mutex<HashMap<String, CachedHttpText>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn is_etag_eligible_api(url: &str) -> bool {
    url == OFFICIAL_RELEASE_LIST_API || url == OFFICIAL_LATEST_RELEASE_API
}

fn resolve_etag_outcome(
    cache: &mut HashMap<String, CachedHttpText>,
    url: &str,
    status_code: u16,
    response_etag: Option<&str>,
    response_body: Option<String>,
) -> Option<String> {
    if status_code == 304 {
        return cache.get(url).map(|hit| hit.body.clone());
    }
    if !(200..300).contains(&status_code) {
        return None;
    }
    let body = response_body.filter(|b| !b.is_empty() && (b.len() as u64) <= MAX_METADATA_BYTES)?;
    if is_etag_eligible_api(url)
        && let Some(clean_etag) = response_etag.map(str::trim).filter(|s| !s.is_empty())
    {
        if cache.len() >= MAX_ETAG_CACHE_ENTRIES && !cache.contains_key(url) {
            cache.clear();
        }
        cache.insert(
            url.to_string(),
            CachedHttpText {
                etag: clean_etag.to_string(),
                body: body.clone(),
            },
        );
    }
    Some(body)
}

pub(crate) fn fetch_metadata_cached(
    client: &reqwest::blocking::Client,
    url: &str,
) -> Result<String, String> {
    if !is_etag_eligible_api(url) && !is_allowed_asset_download_url(url) {
        return Err(crate::ui_language::update_bad_url().into());
    }
    let err = || crate::ui_language::update_offline().to_string();
    let cached_etag = if is_etag_eligible_api(url) {
        ETAG_CACHE
            .lock()
            .ok()
            .and_then(|g| g.get(url).map(|c| c.etag.clone()))
    } else {
        None
    };

    let mut req = client.get(url).timeout(Duration::from_secs(15));
    if let Some(ref etag) = cached_etag {
        req = req.header(reqwest::header::IF_NONE_MATCH, etag);
    }

    let response = req.send().map_err(|_| err())?;
    let status = response.status();
    if status == reqwest::StatusCode::NOT_MODIFIED {
        let mut guard = ETAG_CACHE.lock().map_err(|_| err())?;
        if let Some(hit) = resolve_etag_outcome(&mut guard, url, 304, None, None) {
            return Ok(hit);
        }
        return Err(err());
    }

    let response = response.error_for_status().map_err(|_| err())?;
    let header_etag = response
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let mut text = String::new();
    response
        .take(MAX_METADATA_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|_| err())?;
    if text.is_empty() || (text.len() as u64) > MAX_METADATA_BYTES {
        return Err(err());
    }
    if is_etag_eligible_api(url)
        && let Ok(mut guard) = ETAG_CACHE.lock()
    {
        let _ = resolve_etag_outcome(
            &mut guard,
            url,
            status.as_u16(),
            header_etag.as_deref(),
            Some(text.clone()),
        );
    }
    Ok(text)
}

#[derive(Default)]
pub struct UpdaterRuntimeCache {
    snapshot: Mutex<Option<(Instant, bool, AppUpdateCheckReport)>>,
    #[cfg(feature = "desktop-shell")]
    check_lock: tokio::sync::Mutex<()>,
}

impl UpdaterRuntimeCache {
    pub fn fresh_cached(&self, previews: bool, max_age: Duration) -> Option<AppUpdateCheckReport> {
        let guard = self.snapshot.lock().ok()?;
        let (fetched_at, cached_previews, ref report) = *guard.as_ref()?;
        (cached_previews == previews && fetched_at.elapsed() < max_age).then(|| report.clone())
    }

    pub fn latest_unignored_update(
        &self,
        prefs: UpdaterPreferences,
    ) -> Option<AppUpdateCheckReport> {
        let guard = self.snapshot.lock().ok()?;
        let (_, cached_previews, ref report) = *guard.as_ref()?;
        (cached_previews == prefs.previews
            && report.has_update
            && report.latest_build != 0
            && report.latest_build != prefs.ignored_build)
            .then(|| report.clone())
    }

    pub fn store(&self, previews: bool, report: AppUpdateCheckReport) {
        if let Ok(mut guard) = self.snapshot.lock() {
            *guard = Some((Instant::now(), previews, report));
        }
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.snapshot.lock() {
            *guard = None;
        }
    }
}

#[cfg(feature = "desktop-shell")]
pub async fn refresh_once(
    app: &tauri::AppHandle,
    manual: bool,
    explicit_previews: Option<bool>,
) -> Result<AppUpdateCheckReport, String> {
    use tauri::Manager;
    let state = app.state::<crate::AppDaemonState>();
    let _guard = state.update_cache.check_lock.lock().await;
    let saved_prefs = state.store.updater_preferences();
    let previews = explicit_previews.unwrap_or(saved_prefs.previews);
    if !manual
        && let Some(hit) = state
            .update_cache
            .fresh_cached(previews, AUTO_RECHECK_DEBOUNCE)
    {
        return Ok(hit);
    }
    let route = state.network.web_route();
    let report = tokio::task::spawn_blocking(move || {
        crate::app_updater::check_release_with_route(route, previews)
    })
    .await
    .map_err(|e| e.to_string())??;
    state.update_cache.store(previews, report.clone());
    let _ = crate::tray::tauri_tray::refresh_labels(app);
    crate::ui_events::emit_updater_report(app, &report);
    Ok(report)
}

#[cfg(feature = "desktop-shell")]
pub fn spawn_background_precheck(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        use tauri::Manager;
        tokio::time::sleep(BG_INITIAL_DELAY).await;
        loop {
            {
                let st = app.state::<crate::AppDaemonState>();
                if st.win_gate.is_explicit_quit_requested() {
                    break;
                }
                let should_check = st.store.updater_preferences().auto_check
                    && st.stage_sup.status().active_worker_pid.is_none();
                if should_check {
                    let _ = refresh_once(&app, false, None).await;
                }
            }
            tokio::time::sleep(BG_POLL_INTERVAL).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn etag_cache_reuses_304_body_and_updates_on_fresh_200_release() {
        let mut cache = HashMap::new();
        let url = OFFICIAL_RELEASE_LIST_API;
        let first = resolve_etag_outcome(
            &mut cache,
            url,
            200,
            Some("W/\"rel-v1\""),
            Some("[{\"tag_name\":\"v1.0.3\"}]".into()),
        );
        assert_eq!(first.as_deref(), Some("[{\"tag_name\":\"v1.0.3\"}]"));
        assert_eq!(cache.get(url).unwrap().etag, "W/\"rel-v1\"");

        let not_modified = resolve_etag_outcome(&mut cache, url, 304, None, None);
        assert_eq!(not_modified, first);

        let updated = resolve_etag_outcome(
            &mut cache,
            url,
            200,
            Some("\"rel-v2\""),
            Some("[{\"tag_name\":\"v1.0.4\"}]".into()),
        );
        assert_eq!(updated.as_deref(), Some("[{\"tag_name\":\"v1.0.4\"}]"));
        assert_eq!(cache.get(url).unwrap().etag, "\"rel-v2\"");
    }

    #[test]
    fn runtime_cache_filters_ignored_builds_and_channel_mismatches() {
        let cache = UpdaterRuntimeCache::default();
        let report = AppUpdateCheckReport {
            current_version: "1.0.3".into(),
            current_build: 10020,
            latest_build: 10025,
            preview: false,
            latest_version: "1.0.4".into(),
            has_update: true,
            release_notes: "Urgent hotfix".into(),
            published_at: String::new(),
            release_url: String::new(),
            asset_name: String::new(),
            asset_url: String::new(),
            asset_size_bytes: 0,
            sha256_url: String::new(),
            expected_sha256: String::new(),
            can_in_app_install: true,
        };
        cache.store(false, report);
        assert!(cache.fresh_cached(false, AUTO_RECHECK_DEBOUNCE).is_some());
        assert!(cache.fresh_cached(true, AUTO_RECHECK_DEBOUNCE).is_none());
        assert!(
            cache
                .latest_unignored_update(UpdaterPreferences::default())
                .is_some()
        );
        assert!(
            cache
                .latest_unignored_update(UpdaterPreferences {
                    ignored_build: 10025,
                    ..UpdaterPreferences::default()
                })
                .is_none()
        );
        cache.clear();
        assert!(cache.fresh_cached(false, AUTO_RECHECK_DEBOUNCE).is_none());
    }
}
