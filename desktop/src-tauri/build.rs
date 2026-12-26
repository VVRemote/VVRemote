use std::env;
use std::fs;
use std::path::PathBuf;

#[allow(dead_code)]
#[path = "src/ssot_constants.rs"]
mod ssot_constants;

fn main() {
    println!("cargo:rerun-if-changed=src/ssot_constants.rs");
    println!("cargo:rerun-if-changed=../../core/easytier-v2.7.2/easytier-contrib/vv_mesh_seed.inc");
    println!("cargo:rerun-if-changed=tauri.conf.json");
    println!("cargo:rerun-if-changed=tauri.windows.conf.json");
    println!("cargo:rerun-if-changed=tauri.macos.conf.json");
    println!("cargo:rerun-if-changed=icons/icon.ico");
    println!("cargo:rerun-if-changed=icons/icon.png");
    println!("cargo:rerun-if-changed=icons/interface.png");
    println!("cargo:rerun-if-changed=vv-remote.desktop");
    println!("cargo:rerun-if-changed=nsis-hooks.nsh");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let ui_root = manifest_dir.join("../ui-workspace");

    // 1. Export compile-time TypeScript SSOT module (`§5.5 vspConstants.ts`)
    let generated_dir = ui_root.join("src/generated");
    let _ = fs::create_dir_all(&generated_dir);
    let ts_path = generated_dir.join("vspConstants.ts");
    let rendered = ssot_constants::render_typescript_ssot_module();
    let write_needed = match fs::read_to_string(&ts_path) {
        Ok(existing) => existing != rendered,
        Err(_) => true,
    };
    if write_needed {
        fs::write(&ts_path, rendered).expect("Failed to write generated vspConstants.ts");
    }

    // 2. Ensure `../ui-workspace/dist/index.html` placeholder exists if `cargo test` runs prior to `vite build`
    let dist_dir = ui_root.join("dist");
    let dist_index = dist_dir.join("index.html");
    if !dist_index.exists() {
        let _ = fs::create_dir_all(&dist_dir);
        let _ = fs::write(
            &dist_index,
            "<!doctype html><html><head><meta charset=\"utf-8\"><title>VV远程</title></head><body><div id=\"root\"></div></body></html>",
        );
    }

    // 3. Stage `binaries/vv-stage-worker-<target>` and `binaries/vv-host-daemon-<target>`
    //    sidecars (plus Windows runtime DLLs in `win-deps/`) so `tauri_build::build()` and
    //    `tauri build` bundle both native workers alongside `vv-remote`.
    println!("cargo:rerun-if-env-changed=VIBE_REQUIRE_REAL_STAGE_WORKER");
    let require_real = env::var("VIBE_REQUIRE_REAL_STAGE_WORKER").as_deref() == Ok("1");
    let target = env::var("TARGET").unwrap_or_default();
    println!("cargo:rustc-check-cfg=cfg(vv_mac_real_sidecars)");
    if target.ends_with("-apple-darwin") {
        if require_real {
            println!("cargo:rustc-cfg=vv_mac_real_sidecars");
        }
        println!("cargo:rerun-if-changed=Info.plist");
        println!("cargo:rerun-if-changed=macos");
        cc::Build::new()
            .file("macos/workbench.m")
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .flag("-mmacosx-version-min=15.0")
            .compile("vv_macos_workbench");
        println!("cargo:rustc-link-lib=objc");
        for framework in ["AppKit", "CoreGraphics", "Foundation", "ServiceManagement"] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
    if !target.is_empty() {
        let ext = if target.contains("windows") { ".exe" } else { "" };
        let binaries_dir = manifest_dir.join("binaries");
        for bin_base in ["vv-stage-worker", "vv-host-daemon"] {
            let sidecar_dst = binaries_dir.join(format!("{bin_base}-{target}{ext}"));
            println!("cargo:rerun-if-changed={}", sidecar_dst.display());
            let has_real_sidecar = fs::metadata(&sidecar_dst)
                .map(|m| m.len() > 1024)
                .unwrap_or(false);

            if !has_real_sidecar {
                let local_candidates = [
                    manifest_dir.join(format!("../stage-worker/build/{bin_base}{ext}")),
                    manifest_dir.join(format!("../stage-worker/build/Release/{bin_base}{ext}")),
                ];
                if let Some(found) = local_candidates
                    .iter()
                    .find(|p| fs::metadata(p).map(|m| m.len() > 1024).unwrap_or(false))
                {
                    let _ = fs::create_dir_all(&binaries_dir);
                    fs::copy(found, &sidecar_dst)
                        .unwrap_or_else(|e| panic!("Failed to stage {bin_base} sidecar: {e}"));
                } else if require_real {
                    panic!(
                        "VIBE_REQUIRE_REAL_STAGE_WORKER=1 set, but missing real sidecar binary at {}",
                        sidecar_dst.display()
                    );
                } else {
                    let _ = fs::create_dir_all(&binaries_dir);
                    let _ = fs::write(&sidecar_dst, b"STAGE_STUB");
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let _ = fs::set_permissions(&sidecar_dst, fs::Permissions::from_mode(0o755));
                    }
                }
            }
        }

        if target.contains("windows") {
            let win_deps = manifest_dir.join("win-deps");
            let _ = fs::create_dir_all(&win_deps);
            let stub_dll = win_deps.join("_stub.dll");
            if require_real {
                let _ = fs::remove_file(&stub_dll);
                let sdl2 = win_deps.join("SDL2.dll");
                let has_sdl2 = fs::metadata(&sdl2).map(|m| m.len() > 1024).unwrap_or(false);
                if !has_sdl2 {
                    panic!(
                        "VIBE_REQUIRE_REAL_STAGE_WORKER=1 set on Windows, but missing real SDL2.dll at {}",
                        sdl2.display()
                    );
                }
            } else {
                let any_dll = fs::read_dir(&win_deps)
                    .ok()
                    .into_iter()
                    .flatten()
                    .flatten()
                    .any(|e| {
                        e.path()
                            .extension()
                            .and_then(|s| s.to_str())
                            .is_some_and(|s| s.eq_ignore_ascii_case("dll"))
                    });
                if !any_dll {
                    let _ = fs::write(&stub_dll, b"DLL_STUB");
                }
            }
        }
    }

    if env::var("CARGO_FEATURE_DESKTOP_SHELL").is_ok() {
        println!("cargo:rerun-if-changed=icons/interface.ico");
        let icon = std::path::PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("icons/interface.ico");
        let windows = tauri_build::WindowsAttributes::new().append_rc_content(
            format!("32513 ICON \"{}\"", icon.to_string_lossy().replace('\\', "/")),
        );
        tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(windows))
            .expect("build desktop resources");
    }
}
