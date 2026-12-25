//! Local `vv-host-daemon` (`L4`) sidecar supervisor (`host_daemon_supervisor.rs`, `< 190` lines):
//! Serializes daemon startup across concurrent UI / tray / bootstrap callers, waits for hardware
//! encoder probing and Named Pipe / UDS readiness (`<= 3.5 s`), transparently replaces outdated
//! daemon processes lacking `pair_wait_v2`, and terminates owned daemons cleanly on explicit quit.

#[cfg(not(target_os = "macos"))]
use std::fs;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::host_ipc_client::HostIpcClient;

const AUTO_SPAWN_COOLDOWN: Duration = Duration::from_secs(4);

pub struct HostDaemonSupervisor {
    start_gate: tokio::sync::Mutex<()>,
    owned_child: Mutex<Option<Child>>,
    last_failed_spawn: Mutex<Option<Instant>>,
}

impl Default for HostDaemonSupervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl HostDaemonSupervisor {
    pub fn new() -> Self {
        Self {
            start_gate: tokio::sync::Mutex::new(()),
            owned_child: Mutex::new(None),
            last_failed_spawn: Mutex::new(None),
        }
    }

    pub fn resolve_daemon_binary() -> Option<PathBuf> {
        #[cfg(target_os = "macos")]
        {
            crate::macos::sidecar(&std::env::current_exe().ok()?, "vv-host-daemon")
        }
        #[cfg(not(target_os = "macos"))]
        Self::resolve_daemon_for_platform()
    }

    #[cfg(not(target_os = "macos"))]
    fn resolve_daemon_for_platform() -> Option<PathBuf> {
        let bin_name = if cfg!(windows) {
            "vv-host-daemon.exe"
        } else {
            "vv-host-daemon"
        };
        let is_real_bin = |p: &PathBuf| -> bool {
            fs::metadata(p).map(|m| m.is_file() && m.len() > 1024).unwrap_or(false)
        };

        if let Ok(cur_exe) = std::env::current_exe()
            && let Some(dir) = cur_exe.parent()
        {
            for rel in [bin_name, &format!("resources/{bin_name}")] {
                let candidate = dir.join(rel);
                if is_real_bin(&candidate) {
                    return Some(candidate);
                }
            }
        }
        let candidates = [
            PathBuf::from(format!("../stage-worker/build/{bin_name}")),
            PathBuf::from(format!("../stage-worker/build/Release/{bin_name}")),
            PathBuf::from(format!("desktop/stage-worker/build/{bin_name}")),
        ];
        candidates.into_iter().find(is_real_bin)
    }

    pub async fn ensure_running(&self, ipc: &HostIpcClient) -> bool {
        self.start_internal(ipc, false).await
    }

    pub async fn force_start(&self, ipc: &HostIpcClient) -> bool {
        self.start_internal(ipc, true).await
    }

    fn is_up_to_date_ping(resp: &Value) -> bool {
        resp.get("pair_wait_v2").and_then(Value::as_bool) == Some(true)
    }

    pub fn force_terminate_system_daemon_processes() {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let _ = Command::new("taskkill")
                .args(["/F", "/IM", "vv-host-daemon.exe", "/T"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .status();
        }
        #[cfg(unix)]
        {
            let _ = Command::new("pkill")
                .args(["-x", "vv-host-daemon"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }

    fn is_owned_child_alive(&self) -> bool {
        self.owned_child
            .lock()
            .ok()
            .and_then(|mut g| g.as_mut().and_then(|c| c.try_wait().ok()))
            .is_some_and(|status_opt| status_opt.is_none())
    }

    async fn start_internal(&self, ipc: &HostIpcClient, bypass_cooldown: bool) -> bool {
        let _serial = self.start_gate.lock().await;

        if let Ok(ping_resp) = ipc.call_raw_ipc("host.ping", json!({})).await {
            if Self::is_up_to_date_ping(&ping_resp) {
                return true;
            }
            let _ = ipc.call_raw_ipc("host.shutdown", json!({})).await;
            tokio::time::sleep(Duration::from_millis(240)).await;
            self.shutdown_owned_daemon();
        }

        if !self.is_owned_child_alive() {
            if !bypass_cooldown {
                let throttled = self
                    .last_failed_spawn
                    .lock()
                    .ok()
                    .and_then(|g| *g)
                    .is_some_and(|t| t.elapsed() < AUTO_SPAWN_COOLDOWN);
                if throttled {
                    return false;
                }
            }
            let Some(bin_path) = Self::resolve_daemon_binary() else {
                return false;
            };
            let mut cmd = Command::new(&bin_path);
            cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
            match cmd.spawn() {
                Ok(child) => {
                    if let Ok(mut guard) = self.owned_child.lock() {
                        *guard = Some(child);
                    }
                }
                Err(_) => {
                    if let Ok(mut ts) = self.last_failed_spawn.lock() {
                        *ts = Some(Instant::now());
                    }
                    return false;
                }
            }
        }

        for _ in 0..70 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            if let Ok(resp) = ipc.call_raw_ipc("host.ping", json!({})).await
                && Self::is_up_to_date_ping(&resp)
            {
                if let Ok(mut ts) = self.last_failed_spawn.lock() {
                    *ts = None;
                }
                return true;
            }
            if !self.is_owned_child_alive() {
                break;
            }
        }
        if let Ok(mut ts) = self.last_failed_spawn.lock() {
            *ts = Some(Instant::now());
        }
        false
    }

    pub fn shutdown_owned_daemon(&self) {
        if let Ok(mut guard) = self.owned_child.lock()
            && let Some(mut child) = guard.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    pub fn shutdown_all_daemons(&self) {
        self.shutdown_owned_daemon();
    }

    #[cfg(all(target_os = "macos", feature = "desktop-shell"))]
    pub async fn stop_macos_host(&self, ipc: &HostIpcClient) {
        // A workbench restart inherits an already running host via IPC, with
        // no Child handle. Only a confirmed quit should end that session.
        if self.is_owned_child_alive() || std::env::args().nth(1).as_deref() == Some("--relaunch-workbench") {
            let _ = tokio::time::timeout(Duration::from_secs(1),
                ipc.call_raw_ipc("host.shutdown", json!({}))).await;
            for _ in 0..40 {
                if !self.is_owned_child_alive() { break; }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        }
    }

    /// A tray relaunch must leave the paired host and its active media session alive.
    pub fn detach_for_relaunch(&self) {
        if let Ok(mut child) = self.owned_child.lock() {
            child.take();
        }
    }
}

impl Drop for HostDaemonSupervisor {
    fn drop(&mut self) {
        self.shutdown_owned_daemon();
    }
}
