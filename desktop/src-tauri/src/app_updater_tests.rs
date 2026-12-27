use super::*;
use serde_json::json;

#[test]
fn updater_builds_an_https_client_without_manual_provider_installation() {
    let client = update_client().expect("HTTPS client");
    let error = client.get("http://127.0.0.1/").send().unwrap_err();
    assert!(error.is_builder());
    assert!(update_client_with_route(crate::network_settings::WebRoute::Direct).is_ok());
    assert!(
        update_client_with_route(crate::network_settings::WebRoute::Http {
            server: "127.0.0.1:7890".parse().unwrap()
        })
        .is_ok()
    );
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
                "name": "VVRemote-v1.2.0-windows-x64-setup.exe", "label": "VVRemote-v1.2.0-windows-x64-setup.exe (build 10002)",
                "browser_download_url": "https://github.com/VVRemote/VVRemote/releases/download/v1.2.0/VVRemote-v1.2.0-windows-x64-setup.exe",
                "size": 24000000,
                "digest": "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
            },
            {
                "name": "VVRemote-v1.2.0-linux-amd64.deb", "label": "VVRemote-v1.2.0-linux-amd64.deb (build 10002)",
                "browser_download_url": "https://github.com/VVRemote/VVRemote/releases/download/v1.2.0/VVRemote-v1.2.0-linux-amd64.deb",
                "size": 18000000
            }
        ]
    });
    let win = parse_github_release_json("1.0.0", 10001, false, &rel, "windows", "x86_64", false);
    assert!(win.has_update);
    assert!(win.can_in_app_install);
    assert_eq!(win.latest_version, "1.2.0");
    assert_eq!(win.asset_name, "VVRemote-v1.2.0-windows-x64-setup.exe");
    assert!(!win.sha256_url.is_empty());

    let deb = parse_github_release_json("1.0.0", 10001, false, &rel, "linux", "x86_64", false);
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
    let win_tauri = parse_github_release_json(
        "1.0.0",
        10001,
        false,
        &tauri_bundle_rel,
        "windows",
        "x86_64",
        false,
    );
    assert_eq!(win_tauri.asset_name, "VV-Remote_1.2.1_x64-setup.exe");
    let rpm_tauri = parse_github_release_json(
        "1.0.0",
        10001,
        false,
        &tauri_bundle_rel,
        "linux",
        "x86_64",
        true,
    );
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
    let win_split = parse_github_release_json(
        "1.0.0",
        10001,
        false,
        &split_sums_rel,
        "windows",
        "x86_64",
        false,
    );
    assert!(win_split.sha256_url.ends_with("/SHA256SUMS-windows.txt"));
}

#[test]
fn macos_disc_images_match_the_machine_and_prefer_native_over_universal() {
    let assets = ["VVRemote-x64.dmg", "VVRemote-arm64.pkg", "VVRemote-universal.dmg", "VVRemote-aarch64.dmg"]
        .map(|name| json!({"name": name, "browser_download_url": format!("{OFFICIAL_DOWNLOAD_PREFIX}v1.0.1/{name}")}));
    let select = |count, arch| {
        select_platform_release_asset(&assets[..count], "macos", arch, false).map(|entry| entry.0)
    };
    assert_eq!(select(2, "aarch64"), None);
    assert_eq!(
        select(3, "aarch64").as_deref(),
        Some("VVRemote-universal.dmg")
    );
    assert_eq!(
        select(4, "aarch64").as_deref(),
        Some("VVRemote-aarch64.dmg")
    );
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
    let mut r = parse_github_release_json(
        "1.0.0",
        10001,
        false,
        &json!({
            "tag_name":"v1.0.1", "assets":[
                {"name":name, "label":format!("{name} (build 10002)"), "browser_download_url":format!("{path}{name}"),
                    "size":3,"digest":format!("sha256:{hash}")},
                {"name":"SHA256SUMS.txt", "browser_download_url":format!("{path}SHA256SUMS.txt")}
            ]
        }),
        platform,
        "x86_64",
        false,
    );
    assert!(validate_selection(&r, "1.0.1", name).is_ok());
    assert!(validate_selection(&r, "1.0.2", name).is_err());
    assert!(validate_selection(&r, "1.0.1", "other.exe").is_err());
    assert_eq!(
        verified_checksum(&r, Some(&format!("{hash}  {name}"))).unwrap(),
        hash
    );
    assert!(verified_checksum(&r, Some(&format!("{hash}  other.exe"))).is_err());
    assert!(verified_checksum(&r, Some(&format!("{}  {name}", "0".repeat(64)))).is_err());
    r.asset_url = format!("{OFFICIAL_DOWNLOAD_PREFIX}v1.0.0/{name}");
    assert!(validate_selection(&r, "1.0.1", name).is_err());
    assert!(!trusted_download_host(
        &url::Url::parse("https://github.com.invalid/file").unwrap()
    ));
    assert!(trusted_download_host(
        &url::Url::parse("https://release-assets.githubusercontent.com/file").unwrap()
    ));
    let cache = std::env::temp_dir().join(format!(
        "vvremote-qa-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&cache).unwrap();
    let marker = cache.join("vvremote-update-keep");
    std::fs::create_dir(&marker).unwrap();
    let from_bytes = |data: &'static [u8]| Ok(Box::new(data) as Box<dyn std::io::Read>);
    assert!(stage_installer(&cache, &r, hash, || from_bytes(b"bad")).is_err());
    assert!(stage_installer(&cache, &r, hash, || from_bytes(b"abcd")).is_err());
    assert_eq!(std::fs::read_dir(cache.join("updates")).unwrap().count(), 0);
    let cancelled = std::sync::atomic::AtomicBool::new(false);
    let interrupted = stage_installer_with_progress(
        &cache,
        &r,
        hash,
        Some(&cancelled),
        || from_bytes(b"abc"),
        |_, _, _| {},
        || {
            cancelled.store(true, std::sync::atomic::Ordering::Release);
            let retry = stage_installer(&cache, &r, hash, || from_bytes(b"abc")).unwrap();
            assert_eq!(std::fs::read(retry).unwrap(), b"abc");
            assert_eq!(std::fs::read_dir(cache.join("updates")).unwrap().count(), 2);
        },
    );
    assert_eq!(interrupted, Err(None));
    assert_eq!(std::fs::read_dir(cache.join("updates")).unwrap().count(), 1);
    let file = stage_installer(&cache, &r, hash, || from_bytes(b"abc")).unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), b"abc");
    assert_eq!(
        stage_installer(&cache, &r, hash, || panic!("use verified cache")).unwrap(),
        file
    );
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(cache.join("updates")).unwrap();
    std::fs::remove_dir(marker).unwrap();
    std::fs::remove_dir(cache).unwrap();
}
