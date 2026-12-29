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
    start_gate: tokio::sync::Mutex<Option<Instant>>,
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
            start_gate: tokio::sync::Mutex::new(None),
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

    #[cfg(windows)]
    fn request_windows_service() -> Option<bool> {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let query = Command::new("sc.exe")
            .args(["query", crate::autostart::WIN_SERVICE_NAME])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok();
        let Some(out) = query else { return Some(false); };
        if !out.status.success() {
            // Only ERROR_SERVICE_DOES_NOT_EXIST permits a standalone host.
            // A pending/restarting service still owns the machine store.
            return (out.status.code() != Some(1060)).then_some(false);
        }
        let text = String::from_utf8_lossy(&out.stdout);
        if !text.contains("RUNNING") && !text.contains("START_PENDING") {
            let _ = Command::new("sc.exe")
                .args(["start", crate::autostart::WIN_SERVICE_NAME])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .status();
        }
        Some(true)
    }

    #[cfg(windows)]
    async fn try_start_via_windows_service(ipc: &HostIpcClient) -> Option<bool> {
        let requested = tokio::task::spawn_blocking(Self::request_windows_service).await.unwrap_or(Some(false))?;
        if !requested {
            return Some(false);
        }
        for _ in 0..24 {
            tokio::time::sleep(Duration::from_millis(45)).await;
            if let Ok(resp) = ipc.call_raw_ipc("host.ping", json!({})).await
                && Self::is_up_to_date_ping(&resp)
            {
                return Some(true);
            }
        }
        Some(false)
    }

    async fn start_internal(&self, ipc: &HostIpcClient, bypass_cooldown: bool) -> bool {
        let requested = Instant::now();
        let mut last_ready = self.start_gate.lock().await;
        // A successful startup that finished while this caller was waiting
        // already checked the daemon. Later requests still perform a live ping.
        if !bypass_cooldown && last_ready.is_some_and(|finished| finished > requested) {
            return true;
        }
        let ready = self.start_serialized(ipc, bypass_cooldown).await;
        *last_ready = ready.then(Instant::now);
        ready
    }

    async fn start_serialized(&self, ipc: &HostIpcClient, bypass_cooldown: bool) -> bool {
        if let Ok(ping_resp) = ipc.call_raw_ipc("host.ping", json!({})).await {
            if Self::is_up_to_date_ping(&ping_resp) {
                return true;
            }
            let _ = ipc.call_raw_ipc("host.shutdown", json!({})).await;
            tokio::time::sleep(Duration::from_millis(240)).await;
            self.shutdown_all_daemons().await;
        }

        #[cfg(windows)]
        if !self.is_owned_child_alive()
            && let Some(ready) = Self::try_start_via_windows_service(ipc).await
        {
            if ready && let Ok(mut ts) = self.last_failed_spawn.lock() {
                *ts = None;
            }
            return ready;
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
            let launch = tokio::task::spawn_blocking(|| {
                let bin_path = Self::resolve_daemon_binary()?;
                let mut cmd = Command::new(bin_path);
                cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                    cmd.creation_flags(CREATE_NO_WINDOW);
                }
                Some(cmd.spawn())
            }).await;
            match launch {
                Ok(None) => return false,
                Ok(Some(Ok(child))) => {
                    if let Ok(mut guard) = self.owned_child.lock() {
                        *guard = Some(child);
                    }
                }
                _ => {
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

    fn take_owned_child(&self) -> Option<Child> {
        self.owned_child.lock().ok()?.take()
    }

    fn stop_child(mut child: Child) {
        let _ = child.kill();
        let _ = child.wait();
    }

    // Synchronous finalizer for process teardown after the runtime exits.
    pub fn shutdown_owned_daemon(&self) {
        if let Some(child) = self.take_owned_child() {
            Self::stop_child(child);
        }
    }

    pub async fn shutdown_all_daemons(&self) {
        if let Some(child) = self.take_owned_child() {
            let _ = tokio::task::spawn_blocking(move || Self::stop_child(child)).await;
        }
    }

    #[cfg(all(target_os = "macos", feature = "desktop-shell"))]
    pub async fn stop_macos_host(&self, ipc: &HostIpcClient) {
        // An explicit confirmed quit ends the user's host daemon even when a
        // prior launch or workbench restart adopted it via IPC (`owned_child == None`).
        let _ = tokio::time::timeout(Duration::from_secs(1),
            ipc.call_raw_ipc("host.shutdown", json!({}))).await;
        for _ in 0..40 {
            if !self.is_owned_child_alive()
                && ipc.call_raw_ipc("host.ping", json!({})).await.is_err()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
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
