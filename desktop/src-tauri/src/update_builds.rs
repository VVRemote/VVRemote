//! GitHub asset labels carry the build number for the selected platform.
//! The tag is for display and URL validation only. Never sort by tag or date.
use super::{AppUpdateCheckReport, CURRENT_APP_VERSION, parse_github_release_json};
use serde_json::Value;

pub(super) fn current() -> u32 {
    option_env!("VV_BUILD_NUMBER")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}

pub(super) fn number(asset: &Value) -> Option<u32> {
    let name = asset.get("name")?.as_str()?;
    let value = asset
        .get("label")?
        .as_str()?
        .strip_prefix(name)?
        .strip_prefix(" (build ")?
        .strip_suffix(')')?;
    if value.starts_with('0') || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse::<u32>().ok().filter(|n| *n <= 2_100_000_000)
}

pub(super) fn select(
    releases: &[Value],
    installed: u32,
    previews: bool,
    os: &str,
    arch: &str,
    rpm: bool,
) -> AppUpdateCheckReport {
    let parse =
        |r| parse_github_release_json(CURRENT_APP_VERSION, installed, previews, r, os, arch, rpm);
    releases
        .iter()
        .filter(|r| {
            r.get("draft") == Some(&Value::Bool(false))
                && r.get("prerelease").is_some_and(Value::is_boolean)
        })
        .map(parse)
        .filter(|r| r.can_in_app_install)
        .max_by_key(|r| (r.latest_build, !r.preview))
        .unwrap_or_else(|| parse(&Value::Null))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture(tag: &str, build: u32, preview: bool) -> Value {
        let file = "VVRemote-windows-x64-setup.exe";
        json!({"tag_name": tag, "prerelease": preview, "draft": false,
            "assets": [{"name":file,"label":format!("{file} (build {build})"),
                "browser_download_url":format!("{}{tag}/{file}",super::super::OFFICIAL_DOWNLOAD_PREFIX),
                "digest":format!("sha256:{}", "a".repeat(64))}]})
    }

    #[test]
    fn uses_only_the_installed_platform_build_and_the_selected_channel() {
        let stable = fixture("v1.0.3", 10026, false);
        let beta = fixture("v1.0.4-preview.1", 10029, true);
        let mut draft = fixture("v2.0.0", 11000, false);
        draft["draft"] = json!(true);
        let releases = [draft, beta, stable, fixture("v9.1.0", 9999, false)];
        let pick = |n, p| select(&releases, n, p, "windows", "x86_64", false);
        assert_eq!(pick(10023, false).latest_build, 10026);
        assert_eq!(pick(10023, true).latest_build, 10029);
        assert!(pick(10023, true).preview);
        assert!(!pick(10026, false).has_update);
        assert!(!pick(10029, true).has_update);
        assert!(!pick(10029, false).has_update);
        assert!(!select(&releases, 10023, true, "macos", "aarch64", false).has_update);
        assert!(
            !select(
                &[fixture("v1.0.3-rc.1", 10030, false)],
                10023,
                false,
                "windows",
                "x86_64",
                false
            )
            .has_update
        );
    }

    #[test]
    fn rejects_missing_or_malformed_build_and_forged_channel_metadata() {
        for bad in [
            "",
            "other.apk (build 50000)",
            "VVRemote-windows-x64-setup.exe (build -1)",
            "VVRemote-windows-x64-setup.exe (build 99999999999)",
        ] {
            let mut r = fixture("v2.0.1", 10030, false);
            r["assets"][0]["label"] = json!(bad);
            assert!(!select(&[r], 10023, true, "windows", "x86_64", false).has_update);
        }
        let mut r = fixture("v2.0.1", 10030, false);
        r["prerelease"] = Value::Null;
        assert!(!select(&[r], 10023, true, "windows", "x86_64", false).has_update);
    }
}
