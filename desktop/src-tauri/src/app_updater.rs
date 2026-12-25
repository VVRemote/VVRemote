//! Official GitHub Releases (`VVRemote/VVRemote`) update checker, strict `SHA256SUMS.txt`
//! cryptographic verifier, and OS installer launcher.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const CURRENT_APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const OFFICIAL_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/VVRemote/VVRemote/releases/latest";
pub const OFFICIAL_RELEASES_HTML_URL: &str =
    "https://github.com/VVRemote/VVRemote/releases/latest";
const OFFICIAL_RELEASE_PAGE_PREFIX: &str = "https://github.com/VVRemote/VVRemote/releases";
const OFFICIAL_DOWNLOAD_PREFIX: &str =
    "https://github.com/VVRemote/VVRemote/releases/download/";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppUpdateCheckReport {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub release_notes: String,
    pub published_at: String,
    pub release_url: String,
    pub asset_name: String,
    pub asset_url: String,
    pub asset_size_bytes: u64,
    pub sha256_url: String,
    pub expected_sha256: String,
    pub can_in_app_install: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppUpdateInstallResult {
    pub ok: bool,
    pub verified_sha256: String,
    pub installer_path: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedSemver {
    major: u32,
    minor: u32,
    patch: u32,
    prerelease: Option<String>,
}

fn parse_semver(raw: &str) -> Option<ParsedSemver> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if trimmed.is_empty() {
        return None;
    }
    let without_build = trimmed.split('+').next().unwrap_or(trimmed);
    let (core, pre) = match without_build.split_once('-') {
        Some((c, p)) => (c, (!p.is_empty()).then(|| p.to_string())),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(ParsedSemver {
        major,
        minor,
        patch,
        prerelease: pre,
    })
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    let Some(cur) = parse_semver(current) else {
        return false;
    };
    let Some(cand) = parse_semver(candidate) else {
        return false;
    };
    if cand.prerelease.is_some() {
        return false;
    }
    match (cand.major, cand.minor, cand.patch).cmp(&(cur.major, cur.minor, cur.patch)) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => cur.prerelease.is_some(),
    }
}

pub fn is_allowed_release_page_url(url: &str) -> bool {
    let u = url.trim();
    u == OFFICIAL_RELEASE_PAGE_PREFIX
        || u.starts_with("https://github.com/VVRemote/VVRemote/releases/")
}

pub fn is_allowed_asset_download_url(url: &str) -> bool {
    let u = url.trim();
    u.starts_with(OFFICIAL_DOWNLOAD_PREFIX)
        && !u.contains("..")
        && u.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(b, b'.' | b'_' | b'-' | b'~' | b':' | b'/' | b'%' | b'+' | b'=' | b'?' | b'&')
        })
}

pub fn is_safe_installer_asset_name(name: &str, os_family: &str) -> bool {
    let n = name.trim();
    if n.len() < 8 || n.len() > 128 || n.contains("..") {
        return false;
    }
    if !n
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return false;
    }
    let lower = n.to_ascii_lowercase();
    match os_family {
        "windows" => lower.ends_with(".exe") || lower.ends_with(".msi"),
        "linux" => lower.ends_with(".deb") || lower.ends_with(".rpm"),
        "macos" => lower.ends_with(".dmg"),
        _ => false,
    }
}

pub fn parse_sha256sums_for_asset(sums_text: &str, target_asset_name: &str) -> Option<String> {
    let target = target_asset_name.trim();
    if target.is_empty() {
        return None;
    }
    for raw_line in sums_text.lines() {
        let line = raw_line.trim();
        if line.len() < 64 || line.starts_with('#') {
            continue;
        }
        let mut iter = line.split_whitespace();
        let Some(hash_tok) = iter.next() else {
            continue;
        };
        if hash_tok.len() != 64 || !hash_tok.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let rest = line[hash_tok.len()..].trim_start();
        if rest.is_empty() {
            continue;
        }
        let file_part = rest.strip_prefix('*').unwrap_or(rest).trim();
        let base_name = file_part
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(file_part)
            .trim();
        if base_name.eq_ignore_ascii_case(target) {
            return Some(hash_tok.to_ascii_lowercase());
        }
    }
    None
}

fn extract_digest_hex(raw_digest: Option<&str>) -> String {
    let Some(raw) = raw_digest else {
        return String::new();
    };
    let clean = raw
        .trim()
        .strip_prefix("sha256:")
        .unwrap_or(raw.trim())
        .trim();
    if clean.len() == 64 && clean.bytes().all(|b| b.is_ascii_hexdigit()) {
        clean.to_ascii_lowercase()
    } else {
        String::new()
    }
}

pub fn select_platform_release_asset(
    assets: &[Value],
    os_family: &str,
    arch: &str,
    prefer_rpm: bool,
) -> Option<(String, String, u64, String)> {
    let mut best: Option<(i32, String, String, u64, String)> = None;

    for asset in assets {
        let name = asset.get("name").and_then(Value::as_str).unwrap_or("").trim();
        let url = asset
            .get("browser_download_url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if name.eq_ignore_ascii_case("SHA256SUMS.txt") {
            continue;
        }
        if !is_safe_installer_asset_name(name, os_family) || !is_allowed_asset_download_url(url) {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        let score = match os_family {
            "windows" => {
                let arch_ok = if arch == "aarch64" {
                    lower.contains("arm64") || lower.contains("aarch64")
                } else {
                    lower.contains("x64") || lower.contains("x86_64") || lower.contains("amd64")
                };
                if !arch_ok {
                    continue;
                }
                let os_bonus = if lower.contains("windows") { 5 } else { 0 };
                if lower.ends_with("-setup.exe") {
                    100 + os_bonus
                } else if lower.ends_with(".exe") {
                    80 + os_bonus
                } else {
                    60 + os_bonus
                }
            }
            "linux" => {
                let arch_ok = if arch == "aarch64" {
                    lower.contains("arm64") || lower.contains("aarch64")
                } else {
                    lower.contains("amd64") || lower.contains("x86_64") || lower.contains("x64")
                };
                if !arch_ok {
                    continue;
                }
                let os_bonus = if lower.contains("linux") { 5 } else { 0 };
                if prefer_rpm && lower.ends_with(".rpm") {
                    100 + os_bonus
                } else if !prefer_rpm && lower.ends_with(".deb") {
                    100 + os_bonus
                } else {
                    70 + os_bonus
                }
            }
            "macos" => {
                if lower.contains("universal") {
                    80
                } else if (arch == "aarch64" && (lower.contains("arm64") || lower.contains("aarch64")))
                    || (arch == "x86_64" && (lower.contains("x64") || lower.contains("x86_64")))
                {
                    100
                } else {
                    continue;
                }
            }
            _ => continue,
        };
        let size = asset.get("size").and_then(Value::as_u64).unwrap_or(0);
        let digest = extract_digest_hex(asset.get("digest").and_then(Value::as_str));
        if best.as_ref().is_none_or(|b| score > b.0) {
            best = Some((score, name.to_string(), url.to_string(), size, digest));
        }
    }

    let (_, asset_name, asset_url, size, digest) = best?;
    Some((asset_name, asset_url, size, digest))
}

fn find_best_sha256sums_url(assets: &[Value], os_family: &str, selected_asset_name: &str) -> String {
    let lower_asset = selected_asset_name.trim().to_ascii_lowercase();
    let os_sums = format!("sha256sums-{os_family}.txt");
    let mut best: Option<(u8, String)> = None;
    for asset in assets {
        let name = asset.get("name").and_then(Value::as_str).unwrap_or("").trim();
        let url = asset
            .get("browser_download_url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if !is_allowed_asset_download_url(url) {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        let prio = if !lower_asset.is_empty()
            && (lower == format!("{lower_asset}.sha256")
                || lower == format!("{lower_asset}.sha256.txt"))
        {
            0
        } else if lower == os_sums {
            1
        } else if lower == "sha256sums.txt" || lower == "checksums.txt" {
            2
        } else {
            continue;
        };
        if best.as_ref().is_none_or(|(p, _)| prio < *p) {
            best = Some((prio, url.to_string()));
        }
    }
    best.map(|(_, u)| u).unwrap_or_default()
}

pub fn parse_github_release_json(
    current_version: &str,
    release: &Value,
    os_family: &str,
    arch: &str,
    prefer_rpm: bool,
) -> AppUpdateCheckReport {
    let draft = release.get("draft").and_then(Value::as_bool).unwrap_or(false);
    let prerelease = release
        .get("prerelease")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let raw_tag = release
        .get("tag_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let latest_clean = raw_tag.trim_start_matches(['v', 'V']);
    let has_update = !draft && !prerelease && is_newer_version(current_version, latest_clean);

    let html_url = release
        .get("html_url")
        .and_then(Value::as_str)
        .filter(|u| is_allowed_release_page_url(u))
        .unwrap_or(OFFICIAL_RELEASES_HTML_URL)
        .to_string();
    let body = release
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let published_at = release
        .get("published_at")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();

    let assets = release
        .get("assets")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let (asset_name, asset_url, asset_size_bytes, expected_sha256) =
        select_platform_release_asset(assets, os_family, arch, prefer_rpm).unwrap_or_default();
    let sha256_url = find_best_sha256sums_url(assets, os_family, &asset_name);
    let can_in_app_install = has_update
        && !asset_name.is_empty()
        && !asset_url.is_empty()
        && (!sha256_url.is_empty() || !expected_sha256.is_empty());

    AppUpdateCheckReport {
        current_version: current_version.trim_start_matches(['v', 'V']).to_string(),
        latest_version: if latest_clean.is_empty() {
            current_version.trim_start_matches(['v', 'V']).to_string()
        } else {
            latest_clean.to_string()
        },
        has_update,
        release_notes: body,
        published_at,
        release_url: html_url,
        asset_name,
        asset_url,
        asset_size_bytes,
        sha256_url,
        expected_sha256,
        can_in_app_install,
    }
}

fn compute_file_sha256_hex(path: &Path) -> Result<String, String> {
    let mut file = std::fs::File::open(path).map_err(|_| crate::ui_language::update_download_failed().to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|_| crate::ui_language::update_download_failed().to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

fn current_os_family() -> &'static str {
    std::env::consts::OS
}

fn linux_prefers_rpm() -> bool {
    #[cfg(target_os = "linux")]
    {
        !Path::new("/usr/bin/dpkg").exists() && Path::new("/usr/bin/rpm").exists()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

const MAX_UPDATE_BYTES: u64 = 512 * 1024 * 1024;

fn trusted_download_host(url: &url::Url) -> bool {
    url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
        && url.port().is_none()
        && matches!(url.host_str(), Some("github.com" | "api.github.com"
            | "objects.githubusercontent.com" | "release-assets.githubusercontent.com"))
}

fn update_client() -> Result<reqwest::blocking::Client, String> {
    use reqwest::redirect::Policy;
    reqwest::blocking::Client::builder()
        .https_only(true)
        .user_agent(concat!("VVRemote-Desktop-Updater/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(std::time::Duration::from_secs(10))
        .redirect(Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 || !trusted_download_host(attempt.url()) {
                attempt.error("unexpected update redirect")
            } else {
                attempt.follow()
            }
        }))
        .build()
        .map_err(|_| crate::ui_language::update_offline().to_string())
}

fn fetch_metadata(client: &reqwest::blocking::Client, url: &str) -> Result<String, String> {
    if url != OFFICIAL_LATEST_RELEASE_API && !is_allowed_asset_download_url(url) {
        return Err(crate::ui_language::update_bad_url().into());
    }
    const MAX_TEXT: u64 = 2 * 1024 * 1024;
    let err = || crate::ui_language::update_offline().to_string();
    let mut text = String::new();
    let response = client.get(url).timeout(std::time::Duration::from_secs(15))
        .send().and_then(|r| r.error_for_status()).map_err(|_| err())?;
    response.take(MAX_TEXT + 1).read_to_string(&mut text).map_err(|_| err())?;
    if text.is_empty() || text.len() as u64 > MAX_TEXT { return Err(err()); }
    Ok(text)
}

fn latest_report(client: &reqwest::blocking::Client) -> Result<AppUpdateCheckReport, String> {
    let body = fetch_metadata(client, OFFICIAL_LATEST_RELEASE_API)?;
    let parsed = serde_json::from_str(&body)
        .map_err(|_| crate::ui_language::update_offline().to_string())?;
    Ok(parse_github_release_json(CURRENT_APP_VERSION, &parsed, current_os_family(),
        std::env::consts::ARCH, linux_prefers_rpm()))
}

fn validate_selection(report: &AppUpdateCheckReport, version: &str, name: &str) -> Result<(), String> {
    if !report.has_update || !report.can_in_app_install || version != report.latest_version
        || name != report.asset_name || !is_safe_installer_asset_name(name, current_os_family())
        || report.asset_size_bytes > MAX_UPDATE_BYTES
    {
        return Err(crate::ui_language::update_bad_name().into());
    }
    let prefix = format!("{OFFICIAL_DOWNLOAD_PREFIX}v{version}/");
    if report.asset_url != format!("{prefix}{name}")
        || (!report.sha256_url.is_empty() && !report.sha256_url.starts_with(&prefix))
    {
        return Err(crate::ui_language::update_bad_url().into());
    }
    Ok(())
}

fn verified_checksum(report: &AppUpdateCheckReport, sums: Option<&str>) -> Result<String, String> {
    let api = extract_digest_hex(Some(&report.expected_sha256));
    let Some(text) = sums else {
        return if api.is_empty() { Err(crate::ui_language::update_missing_sha256().into()) }
            else { Ok(api) };
    };
    let hash = parse_sha256sums_for_asset(text, &report.asset_name).or_else(|| {
        let url = report.sha256_url.to_ascii_lowercase();
        let sidecar = format!("/{}.sha256", report.asset_name.to_ascii_lowercase());
        if url.ends_with(&sidecar) || url.ends_with(&format!("{sidecar}.txt")) {
            let raw = extract_digest_hex(Some(text));
            if !raw.is_empty() { return Some(raw); }
        }
        None
    }).ok_or_else(|| crate::ui_language::update_missing_sha256().to_string())?;
    if !api.is_empty() && api != hash {
        return Err(crate::ui_language::update_sha256_mismatch().into());
    }
    Ok(hash)
}

fn prepare_desktop_update_dir(cache: &Path) -> Result<PathBuf, String> {
    let dir = cache.join("updates");
    let err = || crate::ui_language::update_download_failed().to_string();
    std::fs::create_dir_all(&dir).map_err(|_| err())?;
    let meta = std::fs::symlink_metadata(&dir).map_err(|_| err())?;
    if !meta.is_dir() || meta.file_type().is_symlink() { return Err(err()); }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).map_err(|_| err())?;
    }
    Ok(dir)
}

fn stage_installer(
    cache: &Path, report: &AppUpdateCheckReport, expected: &str,
    download: impl FnOnce() -> Result<Box<dyn Read>, String>,
) -> Result<PathBuf, String> {
    let dir = prepare_desktop_update_dir(cache)?;
    let err = || crate::ui_language::update_download_failed().to_string();
    // One private cache slot per package format. Never enumerate the system temp directory.
    let extension = Path::new(&report.asset_name).extension().ok_or_else(err)?;
    let path = dir.join("VVRemote-update").with_extension(extension);
    let part = dir.join("pending.part");
    if let Ok(meta) = path.symlink_metadata() {
        if !meta.is_file() { return Err(err()); }
        if compute_file_sha256_hex(&path)? == expected { return Ok(path); }
        std::fs::remove_file(&path).map_err(|_| err())?;
    }
    let _ = std::fs::remove_file(&part);
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&part)
        .map_err(|_| err())?;
    let result = (|| {
        let size = report.asset_size_bytes;
        let max = if size == 0 { MAX_UPDATE_BYTES } else { size.min(MAX_UPDATE_BYTES) };
        let count = std::io::copy(&mut download()?.take(max + 1), &mut file).map_err(|_| err())?;
        if count == 0 || count > max || (size != 0 && count != size) { return Err(err()); }
        file.sync_all().map_err(|_| err())?;
        drop(file);
        if compute_file_sha256_hex(&part)? != expected {
            return Err(crate::ui_language::update_sha256_mismatch().to_string());
        }
        std::fs::rename(&part, &path).map_err(|_| err())?;
        Ok(path)
    })();
    if result.is_err() { let _ = std::fs::remove_file(&part); }
    result
}

fn fetch_installer(cache: &Path, version: &str, name: &str) -> Result<(PathBuf, String), String> {
    // WebView input identifies the selection only. Resolve all URLs and checksums again in Rust.
    let client = update_client()?;
    let report = latest_report(&client)?;
    validate_selection(&report, version, name)?;
    let sums = if report.sha256_url.is_empty() { None }
        else { Some(fetch_metadata(&client, &report.sha256_url)?) };
    let expected = verified_checksum(&report, sums.as_deref())?;
    let path = stage_installer(cache, &report, &expected, || {
        let response = client.get(&report.asset_url).timeout(std::time::Duration::from_secs(300))
            .send().and_then(|r| r.error_for_status())
            .map_err(|_| crate::ui_language::update_download_failed().to_string())?;
        Ok(Box::new(response))
    })?;
    Ok((path, expected))
}

fn launch_verified_installer(installer_path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let path: Vec<u16> = installer_path.as_os_str().encode_wide().chain(Some(0)).collect();
        // Run the installer through the normal Windows consent flow.
        let status = unsafe {
            ShellExecuteW(std::ptr::null_mut(), std::ptr::null(), path.as_ptr(),
                std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL)
        } as isize;
        if status <= 32 { return Err(crate::ui_language::update_launch_failed(status)); }
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open").arg(installer_path).spawn()
            .map_err(|e| crate::ui_language::update_launch_failed(&e))?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        // Ask Finder to open the verified disk image. Installation still
        // requires the user to replace the app through the standard Mac UI.
        let status = std::process::Command::new("/usr/bin/open").arg(installer_path)
            .status().map_err(|e| crate::ui_language::update_launch_failed(&e))?;
        if !status.success() { return Err(crate::ui_language::update_launch_failed(status)); }
        Ok(())
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        let _ = installer_path;
        Err(crate::ui_language::update_launch_failed("unsupported OS"))
    }
}

fn open_https_url_in_browser(url: &str) -> Result<(), String> {
    if !is_allowed_release_page_url(url) {
        return Err(crate::ui_language::update_bad_url().into());
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("explorer.exe")
            .arg(url)
            .creation_flags(0x0800_0000)
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(url)
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/bin/open")
            .arg(url)
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[cfg(feature = "desktop-shell")]
pub mod commands {
    use super::*;
    use crate::AppDaemonState;
    use tauri::State;

    #[tauri::command]
    pub async fn check_app_update(
        manual: Option<bool>,
        state: State<'_, AppDaemonState>,
    ) -> Result<AppUpdateCheckReport, String> {
        let is_manual = manual.unwrap_or(false);
        if state.stage_sup.status().active_worker_pid.is_some() {
            if is_manual {
                return Err(crate::ui_language::update_busy().into());
            }
            return Ok(AppUpdateCheckReport {
                current_version: CURRENT_APP_VERSION.to_string(),
                latest_version: CURRENT_APP_VERSION.to_string(),
                has_update: false,
                release_notes: String::new(),
                published_at: String::new(),
                release_url: OFFICIAL_RELEASES_HTML_URL.to_string(),
                asset_name: String::new(),
                asset_url: String::new(),
                asset_size_bytes: 0,
                sha256_url: String::new(),
                expected_sha256: String::new(),
                can_in_app_install: false,
            });
        }
        tokio::task::spawn_blocking(|| latest_report(&update_client()?))
            .await
            .map_err(|e| e.to_string())?
    }

    static INSTALL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[tauri::command]
    pub async fn download_and_install_app_update(
        app: tauri::AppHandle,
        asset_name: String,
        version: String,
        state: State<'_, AppDaemonState>,
    ) -> Result<AppUpdateInstallResult, String> {
        use tauri::Manager;
        let _guard = INSTALL.try_lock()
            .map_err(|_| crate::ui_language::update_download_failed().to_string())?;
        if state.stage_sup.status().active_worker_pid.is_some() {
            return Err(crate::ui_language::update_busy().into());
        }
        let root = app.path().app_cache_dir()
            .map_err(|_| crate::ui_language::update_download_failed().to_string())?;
        let name = asset_name.clone();
        let (path, digest) = tokio::task::spawn_blocking(move || fetch_installer(&root, &version, &name))
            .await.map_err(|e| e.to_string())??;
        if state.stage_sup.status().active_worker_pid.is_some() {
            return Err(crate::ui_language::update_busy().into());
        }
        tokio::task::spawn_blocking(move || {
            launch_verified_installer(&path)?;
            Ok(AppUpdateInstallResult {
                ok: true,
                verified_sha256: digest,
                installer_path: path.to_string_lossy().into_owned(),
                message: crate::ui_language::update_launched(&asset_name),
            })
        })
        .await.map_err(|e| e.to_string())?
    }

    #[tauri::command]
    pub fn open_release_download_page(url: Option<String>) -> Result<bool, String> {
        let target = url
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(OFFICIAL_RELEASES_HTML_URL);
        open_https_url_in_browser(target)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn updater_builds_an_https_client_without_manual_provider_installation() {
        let client = update_client().expect("HTTPS client");
        let error = client.get("http://127.0.0.1/").send().unwrap_err();
        assert!(error.is_builder());
    }

    #[test]
    fn semver_comparison_rejects_prereleases_and_upgrades_ci_builds() {
        assert!(is_newer_version("1.0.0", "1.0.1"));
        assert!(is_newer_version("v1.0.0", "v1.1.0"));
        assert!(is_newer_version("1.0.0-ci.42-abc123", "1.0.0"));
        assert!(!is_newer_version("1.0.0", "1.0.0"));
        assert!(!is_newer_version("1.0.1", "1.0.0"));
        assert!(!is_newer_version("1.0.0", "1.0.1-rc.1"));
    }

    #[test]
    fn sha256sums_parser_matches_exact_basename_and_rejects_tampered_lines() {
        let sums = "\
# Official SHA-256 sums
e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  VVRemote-v1.1.0-windows-x64-setup.exe
0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef *signed/VVRemote-v1.1.0-linux-amd64.deb
";
        assert_eq!(
            parse_sha256sums_for_asset(sums, "VVRemote-v1.1.0-windows-x64-setup.exe").as_deref(),
            Some("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
        );
        assert_eq!(
            parse_sha256sums_for_asset(sums, "VVRemote-v1.1.0-linux-amd64.deb").as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
        assert!(parse_sha256sums_for_asset(sums, "VVRemote-v1.1.0-linux-x86_64.rpm").is_none());
    }

    #[test]
    fn url_and_asset_allowlist_blocks_untrusted_domains_and_traversal() {
        assert!(is_allowed_asset_download_url(
            "https://github.com/VVRemote/VVRemote/releases/download/v1.1.0/VVRemote-v1.1.0-windows-x64-setup.exe"
        ));
        assert!(!is_allowed_asset_download_url(
            "http://github.com/VVRemote/VVRemote/releases/download/v1.1.0/a.exe"
        ));
        assert!(!is_allowed_asset_download_url(
            "https://evil.example.com/VVRemote/VVRemote/releases/download/v1.1.0/a.exe"
        ));
        assert!(!is_allowed_asset_download_url(
            "https://github.com/VVRemote/VVRemote/releases/download/v1.1.0/a'$(calc).exe"
        ));
        assert!(!is_allowed_asset_download_url(
            "https://github.com/VVRemote/VVRemote/releases/download/v1.1.0/a`id`.exe"
        ));
        assert!(!is_safe_installer_asset_name("../setup.exe", "windows"));
        assert!(is_safe_installer_asset_name(
            "VVRemote-v1.1.0-windows-x64-setup.exe",
            "windows"
        ));
        assert!(is_safe_installer_asset_name(
            "VVRemote-v1.1.0-linux-amd64.deb",
            "linux"
        ));
    }

    #[test]
    fn release_json_selects_platform_installer_and_sha256sums() {
        let rel = json!({
            "tag_name": "v1.2.0",
            "draft": false,
            "prerelease": false,
            "html_url": "https://github.com/VVRemote/VVRemote/releases/tag/v1.2.0",
            "body": "Fix P2P stutter",
            "published_at": "2026-12-23T00:00:00Z",
            "assets": [
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://github.com/VVRemote/VVRemote/releases/download/v1.2.0/SHA256SUMS.txt",
                    "size": 256
                },
                {
                    "name": "VVRemote-v1.2.0-windows-x64-setup.exe",
                    "browser_download_url": "https://github.com/VVRemote/VVRemote/releases/download/v1.2.0/VVRemote-v1.2.0-windows-x64-setup.exe",
                    "size": 24000000,
                    "digest": "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
                },
                {
                    "name": "VVRemote-v1.2.0-linux-amd64.deb",
                    "browser_download_url": "https://github.com/VVRemote/VVRemote/releases/download/v1.2.0/VVRemote-v1.2.0-linux-amd64.deb",
                    "size": 18000000
                }
            ]
        });
        let win = parse_github_release_json("1.0.0", &rel, "windows", "x86_64", false);
        assert!(win.has_update);
        assert!(win.can_in_app_install);
        assert_eq!(win.latest_version, "1.2.0");
        assert_eq!(win.asset_name, "VVRemote-v1.2.0-windows-x64-setup.exe");
        assert!(!win.sha256_url.is_empty());

        let deb = parse_github_release_json("1.0.0", &rel, "linux", "x86_64", false);
        assert!(deb.has_update);
        assert_eq!(deb.asset_name, "VVRemote-v1.2.0-linux-amd64.deb");

        let tauri_bundle_rel = json!({
            "tag_name": "v1.2.1",
            "draft": false,
            "prerelease": false,
            "assets": [
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://github.com/VVRemote/VVRemote/releases/download/v1.2.1/SHA256SUMS.txt"
                },
                {
                    "name": "VV-Remote_1.2.1_x64-setup.exe",
                    "browser_download_url": "https://github.com/VVRemote/VVRemote/releases/download/v1.2.1/VV-Remote_1.2.1_x64-setup.exe"
                },
                {
                    "name": "vv-remote-1.2.1-1.x86_64.rpm",
                    "browser_download_url": "https://github.com/VVRemote/VVRemote/releases/download/v1.2.1/vv-remote-1.2.1-1.x86_64.rpm"
                }
            ]
        });
        let win_tauri = parse_github_release_json("1.0.0", &tauri_bundle_rel, "windows", "x86_64", false);
        assert_eq!(win_tauri.asset_name, "VV-Remote_1.2.1_x64-setup.exe");
        let rpm_tauri = parse_github_release_json("1.0.0", &tauri_bundle_rel, "linux", "x86_64", true);
        assert_eq!(rpm_tauri.asset_name, "vv-remote-1.2.1-1.x86_64.rpm");

        let split_sums_rel = json!({
            "tag_name": "v1.2.2",
            "draft": false,
            "prerelease": false,
            "assets": [
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://github.com/VVRemote/VVRemote/releases/download/v1.2.2/SHA256SUMS.txt"
                },
                {
                    "name": "SHA256SUMS-windows.txt",
                    "browser_download_url": "https://github.com/VVRemote/VVRemote/releases/download/v1.2.2/SHA256SUMS-windows.txt"
                },
                {
                    "name": "VVRemote-v1.2.2-windows-x64-setup.exe",
                    "browser_download_url": "https://github.com/VVRemote/VVRemote/releases/download/v1.2.2/VVRemote-v1.2.2-windows-x64-setup.exe"
                }
            ]
        });
        let win_split = parse_github_release_json("1.0.0", &split_sums_rel, "windows", "x86_64", false);
        assert!(win_split.sha256_url.ends_with("/SHA256SUMS-windows.txt"));
    }

    #[test]
    fn macos_disc_images_match_the_machine_and_prefer_native_over_universal() {
        let assets = ["VVRemote-x64.dmg", "VVRemote-arm64.pkg", "VVRemote-universal.dmg", "VVRemote-aarch64.dmg"]
            .map(|name| json!({"name": name, "browser_download_url": format!("{OFFICIAL_DOWNLOAD_PREFIX}v1.0.1/{name}")}));
        let select = |count, arch| select_platform_release_asset(&assets[..count], "macos", arch, false)
            .map(|entry| entry.0);
        assert_eq!(select(2, "aarch64"), None);
        assert_eq!(select(3, "aarch64").as_deref(), Some("VVRemote-universal.dmg"));
        assert_eq!(select(4, "aarch64").as_deref(), Some("VVRemote-aarch64.dmg"));
        assert_eq!(select(4, "x86_64").as_deref(), Some("VVRemote-x64.dmg"));
    }

    #[test]
    fn only_the_current_release_can_supply_the_download_and_digest() {
        let platform = current_os_family();
        let name = match platform {
            "windows" => "VVRemote-v1.0.1-windows-x64-setup.exe",
            "macos" => "VVRemote-v1.0.1-macos-universal.dmg",
            _ => "VVRemote-v1.0.1-linux-amd64.deb",
        };
        let hash = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let path = format!("{OFFICIAL_DOWNLOAD_PREFIX}v1.0.1/");
        let mut r = parse_github_release_json("1.0.0", &json!({
            "tag_name":"v1.0.1", "assets":[
                {"name":name, "browser_download_url":format!("{path}{name}"),
                    "size":3,"digest":format!("sha256:{hash}")},
                {"name":"SHA256SUMS.txt", "browser_download_url":format!("{path}SHA256SUMS.txt")}
            ]
        }), platform, "x86_64", false);
        assert!(validate_selection(&r,"1.0.1",name).is_ok());
        assert!(validate_selection(&r,"1.0.2",name).is_err());
        assert!(validate_selection(&r,"1.0.1","other.exe").is_err());
        assert_eq!(verified_checksum(&r,Some(&format!("{hash}  {name}"))).unwrap(),hash);
        assert!(verified_checksum(&r,Some(&format!("{hash}  other.exe"))).is_err());
        assert!(verified_checksum(&r,Some(&format!("{}  {name}", "0".repeat(64)))).is_err());
        r.asset_url = format!("{OFFICIAL_DOWNLOAD_PREFIX}v1.0.0/{name}");
        assert!(validate_selection(&r,"1.0.1",name).is_err());
        assert!(!trusted_download_host(&url::Url::parse("https://github.com.invalid/file").unwrap()));
        assert!(trusted_download_host(&url::Url::parse("https://release-assets.githubusercontent.com/file").unwrap()));
        let cache = std::env::temp_dir().join(format!("vvremote-qa-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&cache).unwrap();
        let marker = cache.join("vvremote-update-keep");
        std::fs::create_dir(&marker).unwrap();
        let from_bytes = |data: &'static [u8]| Ok(Box::new(data) as Box<dyn std::io::Read>);
        assert!(stage_installer(&cache,&r,hash,||from_bytes(b"bad")).is_err());
        assert!(stage_installer(&cache,&r,hash,||from_bytes(b"abcd")).is_err());
        assert!(!cache.join("updates/pending.part").exists());
        let file = stage_installer(&cache,&r,hash,||from_bytes(b"abc")).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"abc");
        assert_eq!(stage_installer(&cache,&r,hash,||panic!("use verified cache")).unwrap(),file);
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(cache.join("updates")).unwrap();
        std::fs::remove_dir(marker).unwrap();
        std::fs::remove_dir(cache).unwrap();
    }
}
