//! Cross-platform Boot Service & Session Autostart Manager (`autostart.rs`, `< 220` lines):
//! - Windows: Manages both `VVRemoteHostService` (`sc.exe`, Session-0 supervisor spawning
//!   `vv-host-daemon.exe` into the active console session) and per-user `HKCU\...\Run\VVRemote`
//!   (`--autostart` silent tray daemon) so autostart works with or without Administrator elevation.
//! - Linux: Manages `~/.config/autostart/vvremote.desktop` and `~/.config/systemd/user/vv-host-daemon.service`.

#[cfg(not(any(windows, target_os = "macos")))]
use std::fs;
#[cfg(not(any(windows, target_os = "macos")))]
use std::path::PathBuf;
#[cfg(not(target_os = "macos"))]
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

#[cfg(not(target_os = "macos"))]
use crate::host_daemon_supervisor::HostDaemonSupervisor;

pub const WIN_SERVICE_NAME: &str = "VVRemoteHostService";
pub const WIN_RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
pub const WIN_MACHINE_RUN_KEY: &str = r"HKLM\Software\Microsoft\Windows\CurrentVersion\Run";
pub const WIN_USER_PREF_KEY: &str = r"HKCU\Software\VVRemote";
pub const WIN_USER_OPTOUT_VALUE: &str = "AutostartOptOut";
pub const WIN_RUN_VALUE_NAME: &str = "VVRemote";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutostartStatus {
    pub enabled: bool,
    pub service_registered: bool,
    pub user_logon_registered: bool,
}

pub fn has_silent_autostart_cli_flag<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter()
        .any(|a| matches!(a.as_ref(), "--autostart" | "--silent" | "--minimized"))
}

#[cfg(windows)]
fn run_hidden_cmd(prog: &str, args: &[&str]) -> Option<String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = Command::new(prog)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        None
    }
}

pub fn is_user_autostart_opted_out() -> bool {
    #[cfg(windows)]
    {
        run_hidden_cmd(
            "reg",
            &["query", WIN_USER_PREF_KEY, "/v", WIN_USER_OPTOUT_VALUE],
        )
        .is_some_and(|s| s.contains("0x1"))
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Serialize service changes with reads, without waiting for reg/sc/systemctl
/// on the UI thread or a Tokio worker.
#[cfg(feature = "desktop-shell")]
pub(crate) async fn autostart_status(enabled: Option<bool>) -> Result<AutostartStatus, String> {
    static GATE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let permit = GATE.acquire().await.map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || {
        let _guard = permit;
        enabled.map_or_else(query_autostart_status, apply_autostart_enabled)
    })
    .await
    .map_err(|e| e.to_string())
}

pub fn query_autostart_status() -> AutostartStatus {
    #[cfg(windows)]
    {
        let opted_out = is_user_autostart_opted_out();
        let user_logon_registered = !opted_out
            && [WIN_RUN_KEY, WIN_MACHINE_RUN_KEY].iter().any(|key| {
                run_hidden_cmd("reg", &["query", key, "/v", WIN_RUN_VALUE_NAME]).is_some()
            });

        let service_registered = run_hidden_cmd("sc.exe", &["qc", WIN_SERVICE_NAME])
            .is_some_and(|stdout| stdout.contains("AUTO_START"));

        AutostartStatus {
            enabled: !opted_out && (service_registered || user_logon_registered),
            service_registered,
            user_logon_registered,
        }
    }
    #[cfg(target_os = "macos")]
    {
        crate::macos::login_status()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let desktop_file = linux_xdg_autostart_path();
        let systemd_unit = linux_systemd_user_unit_path();
        let user_logon_registered = desktop_file.is_some_and(|p| p.is_file());
        let service_registered = systemd_unit.is_some_and(|p| p.is_file());
        AutostartStatus {
            enabled: service_registered || user_logon_registered,
            service_registered,
            user_logon_registered,
        }
    }
}

pub fn apply_autostart_enabled(enabled: bool) -> AutostartStatus {
    #[cfg(windows)]
    {
        if enabled {
            let _ = run_hidden_cmd(
                "reg",
                &[
                    "delete",
                    WIN_USER_PREF_KEY,
                    "/v",
                    WIN_USER_OPTOUT_VALUE,
                    "/f",
                ],
            );
            let hklm_run = run_hidden_cmd(
                "reg",
                &["query", WIN_MACHINE_RUN_KEY, "/v", WIN_RUN_VALUE_NAME],
            )
            .is_some();
            if !hklm_run && let Ok(exe) = std::env::current_exe() {
                let cmd_val = format!("\"{}\" --autostart", exe.to_string_lossy());
                let _ = run_hidden_cmd(
                    "reg",
                    &[
                        "add",
                        WIN_RUN_KEY,
                        "/v",
                        WIN_RUN_VALUE_NAME,
                        "/t",
                        "REG_SZ",
                        "/d",
                        &cmd_val,
                        "/f",
                    ],
                );
            }
            if let Some(daemon_bin) = HostDaemonSupervisor::resolve_daemon_binary() {
                let bin_str = daemon_bin.to_string_lossy();
                if !bin_str.to_ascii_lowercase().contains(r"\appdata\") {
                    let svc_bin = format!("\"{bin_str}\" --service");
                    let _ = run_hidden_cmd(
                        "sc.exe",
                        &[
                            "create",
                            WIN_SERVICE_NAME,
                            "binPath=",
                            &svc_bin,
                            "start=",
                            "auto",
                            "DisplayName=",
                            crate::ui_language::host_service(),
                        ],
                    );
                    let _ = run_hidden_cmd(
                        "sc.exe",
                        &[
                            "config",
                            WIN_SERVICE_NAME,
                            "binPath=",
                            &svc_bin,
                            "start=",
                            "auto",
                            "DisplayName=",
                            crate::ui_language::host_service(),
                        ],
                    );
                    let _ = run_hidden_cmd(&bin_str, &["--grant-service-start-dacl"]);
                    let _ = run_hidden_cmd("sc.exe", &["start", WIN_SERVICE_NAME]);
                }
            }
        } else {
            let _ = run_hidden_cmd(
                "reg",
                &["delete", WIN_RUN_KEY, "/v", WIN_RUN_VALUE_NAME, "/f"],
            );
            let _ = run_hidden_cmd(
                "reg",
                &[
                    "delete",
                    WIN_MACHINE_RUN_KEY,
                    "/v",
                    WIN_RUN_VALUE_NAME,
                    "/f",
                ],
            );
            if let Some(daemon_bin) = HostDaemonSupervisor::resolve_daemon_binary() {
                let _ = run_hidden_cmd(
                    &daemon_bin.to_string_lossy(),
                    &["--grant-service-start-dacl"],
                );
            }
            let _ = run_hidden_cmd("sc.exe", &["config", WIN_SERVICE_NAME, "start=", "demand"]);
            let _ = run_hidden_cmd(
                "reg",
                &[
                    "add",
                    WIN_USER_PREF_KEY,
                    "/v",
                    WIN_USER_OPTOUT_VALUE,
                    "/t",
                    "REG_DWORD",
                    "/d",
                    "1",
                    "/f",
                ],
            );
        }
        query_autostart_status()
    }
    #[cfg(target_os = "macos")]
    {
        crate::macos::set_login(enabled)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        if enabled {
            if let (Ok(exe), Some(desktop_path)) =
                (std::env::current_exe(), linux_xdg_autostart_path())
            {
                if let Some(parent) = desktop_path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let content = format!(
                    "[Desktop Entry]\nType=Application\nName=VV Remote\nName[zh_CN]=VV远程\nName[zh_TW]=VV遠程\nExec=\"{}\" --autostart\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
                    exe.to_string_lossy()
                );
                let _ = fs::write(&desktop_path, content);
            }
            if let (Some(daemon_bin), Some(unit_path)) = (
                HostDaemonSupervisor::resolve_daemon_binary(),
                linux_systemd_user_unit_path(),
            ) {
                if let Some(parent) = unit_path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let unit = format!(
                    "[Unit]\nDescription=VV Remote Host Service\nAfter=graphical-session.target network-online.target\n\n[Service]\nExecStart=\"{}\"\nRestart=on-failure\nRestartSec=3\n\n[Install]\nWantedBy=default.target\n",
                    daemon_bin.to_string_lossy()
                );
                let _ = fs::write(&unit_path, unit);
                let _ = Command::new("systemctl")
                    .args(["--user", "daemon-reload"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
                let _ = Command::new("systemctl")
                    .args(["--user", "enable", "vv-host-daemon.service"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        } else {
            if let Some(desktop_path) = linux_xdg_autostart_path() {
                let _ = fs::remove_file(desktop_path);
            }
            let _ = Command::new("systemctl")
                .args(["--user", "disable", "vv-host-daemon.service"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if let Some(unit_path) = linux_systemd_user_unit_path() {
                let _ = fs::remove_file(unit_path);
            }
        }
        query_autostart_status()
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn linux_config_base() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg.trim().is_empty()
    {
        return Some(PathBuf::from(xdg));
    }
    std::env::var("HOME")
        .ok()
        .filter(|h| !h.trim().is_empty())
        .map(|h| PathBuf::from(h).join(".config"))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn linux_xdg_autostart_path() -> Option<PathBuf> {
    Some(linux_config_base()?.join("autostart/vvremote.desktop"))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn linux_systemd_user_unit_path() -> Option<PathBuf> {
    Some(linux_config_base()?.join("systemd/user/vv-host-daemon.service"))
}
