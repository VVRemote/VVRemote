//! Native stage worker supervisor (`StageSup`, `unified-desktop-ui-fusion-architecture.md` §4.2):
//! - Tracks multiple concurrent `vv-stage-worker` sessions keyed by session ID and host public key;
//! - Prevents duplicate connections to the same host while allowing concurrent workers for distinct hosts;
//! - Spawns `vv-stage-worker` via `tokio::process::Command` with a one-shot anonymous `stdin` pipe,
//!   writing secrets once and immediately wiping memory via `zeroize::Zeroize`;
//! - Respects `keep_workbench_open` (zero-RAM WebView teardown when disabled, reopening only when
//!   the last active worker exits);
//! - Preserves `--connect <endpoint>` direct-launch zero-WebView CLI shortcuts.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::oneshot;
use zeroize::Zeroize;

use crate::ssot_constants::{
    VIBE_ERR_EINVAL, VSP_CONNECT_ERR_SECURITY_PIN_REJECTED, VSP_CONNECT_ERR_SELF_LOOPBACK,
    VSP_ERR_CONNECTION_TIMED_OUT, VSP_ERR_HOST_DISCONNECTED, VSP_ERR_PRIVACY_UNAVAILABLE,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StageLaunchRequest {
    pub target_endpoint: String,
    pub client_ed25519_pubkey_hex: String,
    #[serde(default)]
    pub client_pkcs8_hex: String,
    pub pinned_server_ed25519_hex: String,
    pub app_id: u32,
    pub width: u32,
    pub height: u32,
    pub fps_x100: u32,
    pub target_max_bitrate_kbps: u32,
    pub display_index: u32,
    pub enable_hdr10: bool,
    pub enable_duplex_mic: bool,
    #[serde(default = "default_true")]
    pub target_supports_vsp1: bool,
    #[serde(default)]
    pub easytier_pipe_json: String,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageLifecyclePhase {
    Idle,
    Handshaking,
    StreamingZeroWebview,
    ExitedCleanly,
    SecurityPinRejected,
    SelfLoopbackBlocked,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageSessionEntry {
    pub session_id: String,
    pub host_pubkey_hex: String,
    pub target_endpoint: String,
    pub app_id: u32,
    pub pid: Option<u32>,
    pub phase: StageLifecyclePhase,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StageSupervisorStatus {
    pub phase: StageLifecyclePhase,
    pub active_worker_pid: Option<u32>,
    pub last_exit_code: i32,
    pub security_alert_banner: Option<String>,
    #[serde(default)]
    pub pairing_target: Option<crate::fleet_discovery::FleetDeviceCard>,
    pub webview_destroyed_for_zero_ram: bool,
    #[serde(default)]
    pub active_sessions: Vec<StageSessionEntry>,
    #[serde(default)]
    pub keep_workbench_open: bool,
}

impl Default for StageSupervisorStatus {
    fn default() -> Self {
        Self {
            phase: StageLifecyclePhase::Idle,
            active_worker_pid: None,
            last_exit_code: 0,
            security_alert_banner: None,
            pairing_target: None,
            webview_destroyed_for_zero_ram: false,
            active_sessions: Vec::new(),
            keep_workbench_open: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectConnectCliArgs {
    pub target_endpoint: String,
    pub pinned_server_ed25519_hex: String,
    pub app_id: u32,
}

/// Parses `--connect <host:port> [--pin <64-hex>] [--app <id>]` desktop shortcut flags (`§4.1`),
/// enabling zero-WebView direct stage launch.
pub fn parse_direct_connect_cli<I, S>(args: I) -> Option<DirectConnectCliArgs>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let vec: Vec<String> = args.into_iter().map(|s| s.as_ref().to_string()).collect();
    let mut endpoint: Option<String> = None;
    let mut pin = String::new();
    let mut app_id = 1u32;

    let mut i = 0;
    while i < vec.len() {
        match vec[i].as_str() {
            "--connect" if i + 1 < vec.len() => {
                endpoint = Some(vec[i + 1].clone());
                i += 2;
            }
            "--pin" if i + 1 < vec.len() => {
                pin = vec[i + 1].clone();
                i += 2;
            }
            "--app" if i + 1 < vec.len() => {
                app_id = vec[i + 1].parse().unwrap_or(1);
                i += 2;
            }
            _ => i += 1,
        }
    }
    endpoint.map(|target_endpoint| DirectConnectCliArgs {
        target_endpoint,
        pinned_server_ed25519_hex: pin,
        app_id,
    })
}

/// Formats a cross-platform desktop shortcut command line (`--connect`) for a paired remote host.
pub fn build_direct_connect_shortcut_command(
    exe_name: &str,
    target_endpoint: &str,
    pinned_server_ed25519_hex: &str,
    app_id: u32,
) -> String {
    format!(
        "\"{exe_name}\" --connect {target_endpoint} --pin {pinned_server_ed25519_hex} --app {app_id}"
    )
}

type ExitCallback = Box<dyn FnOnce(bool, i32) + Send + 'static>;

struct SessionControl {
    stop_tx: Option<oneshot::Sender<()>>,
    dry_run_on_exit: Option<ExitCallback>,
}

#[derive(Default)]
struct StageRuntime {
    status: StageSupervisorStatus,
    sessions: HashMap<String, StageSessionEntry>,
    host_to_session: HashMap<String, String>,
    controls: HashMap<String, SessionControl>,
    next_seq: u64,
}

impl StageRuntime {
    fn sync_aggregate(&mut self) {
        let mut list: Vec<StageSessionEntry> = self.sessions.values().cloned().collect();
        list.sort_by(|a, b| a.session_id.cmp(&b.session_id));
        if let Some(first) = list.first() {
            self.status.active_worker_pid = list.iter().find_map(|s| s.pid).or(first.pid);
            let any_streaming = list
                .iter()
                .any(|s| s.phase == StageLifecyclePhase::StreamingZeroWebview);
            self.status.phase = if any_streaming {
                StageLifecyclePhase::StreamingZeroWebview
            } else {
                StageLifecyclePhase::Handshaking
            };
        } else {
            self.status.active_worker_pid = None;
        }
        self.status.active_sessions = list;
    }

    fn resolve_session_id(&self, session_or_host: &str) -> Option<String> {
        if self.sessions.contains_key(session_or_host) {
            return Some(session_or_host.to_string());
        }
        let lower = session_or_host.trim().to_ascii_lowercase();
        self.host_to_session.get(&lower).cloned()
    }
}

pub struct StageSupervisor {
    pub peers: Arc<crate::peer_cache::PeerCache>,
    worker_bin_override: Option<PathBuf>,
    store: Option<Arc<crate::local_store::LocalDesktopStore>>,
    runtime: Mutex<StageRuntime>,
}

impl Default for StageSupervisor {
    fn default() -> Self {
        Self::new(None)
    }
}

#[cfg(windows)]
fn try_focus_pid_window(pid: u32) {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible, SetForegroundWindow, ShowWindow,
        SW_RESTORE,
    };
    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let target_pid = lparam as u32;
        let mut win_pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut win_pid);
            if win_pid == target_pid && IsWindowVisible(hwnd) != 0 {
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
                return 0;
            }
        }
        1
    }
    unsafe {
        let _ = EnumWindows(Some(enum_cb), pid as LPARAM);
    }
}

#[cfg(not(windows))]
fn try_focus_pid_window(_pid: u32) {}

impl StageSupervisor {
    pub fn new(worker_bin_override: Option<PathBuf>) -> Self {
        Self {
            worker_bin_override,
            store: None,
            peers: Default::default(),
            runtime: Mutex::new(StageRuntime::default()),
        }
    }

    pub fn with_store(store: Arc<crate::local_store::LocalDesktopStore>) -> Self {
        let keep_open = store.keep_workbench_open();
        let mut rt = StageRuntime::default();
        rt.status.keep_workbench_open = keep_open;
        Self {
            worker_bin_override: None,
            store: Some(store),
            peers: Default::default(),
            runtime: Mutex::new(rt),
        }
    }

    pub fn status(&self) -> StageSupervisorStatus {
        self.runtime.lock().expect("stage supervisor mutex").status.clone()
    }

    pub fn set_keep_workbench_open(&self, enabled: bool) -> StageSupervisorStatus {
        let mut rt = self.runtime.lock().expect("stage supervisor mutex");
        rt.status.keep_workbench_open = enabled;
        rt.status.clone()
    }

    pub fn active_session_count(&self) -> usize {
        self.runtime.lock().expect("stage supervisor mutex").sessions.len()
    }

    pub fn focus_session(&self, session_or_host: &str) -> Option<StageSessionEntry> {
        let entry = {
            let rt = self.runtime.lock().expect("stage supervisor mutex");
            let id = rt.resolve_session_id(session_or_host)?;
            rt.sessions.get(&id).cloned()?
        };
        if let Some(pid) = entry.pid {
            try_focus_pid_window(pid);
        }
        Some(entry)
    }

    pub fn disconnect_session(&self, session_or_host: &str) -> StageSupervisorStatus {
        let (stop_tx, dry_run_cb, remaining_empty, status) = {
            let mut rt = self.runtime.lock().expect("stage supervisor mutex");
            let Some(id) = rt.resolve_session_id(session_or_host) else {
                return rt.status.clone();
            };
            let ctrl = rt.controls.remove(&id);
            if let Some(entry) = rt.sessions.remove(&id) {
                if rt.host_to_session.get(&entry.host_pubkey_hex).is_some_and(|sid| sid == &id) {
                    rt.host_to_session.remove(&entry.host_pubkey_hex);
                }
            }
            rt.sync_aggregate();
            let empty = rt.sessions.is_empty();
            if empty {
                rt.status.phase = StageLifecyclePhase::ExitedCleanly;
                rt.status.last_exit_code = 0;
                rt.status.security_alert_banner = None;
            }
            let (tx, cb) = match ctrl {
                Some(mut c) => (c.stop_tx.take(), c.dry_run_on_exit.take()),
                None => (None, None),
            };
            (tx, cb, empty, rt.status.clone())
        };
        if let Some(tx) = stop_tx {
            let _ = tx.send(());
        } else if let Some(cb) = dry_run_cb {
            cb(remaining_empty, 0);
        }
        status
    }

    pub fn clear_security_banner(&self) {
        let mut rt = self.runtime.lock().expect("stage supervisor mutex");
        rt.status.security_alert_banner = None;
        rt.status.pairing_target = None;
        if rt.sessions.is_empty()
            && matches!(
                rt.status.phase,
                StageLifecyclePhase::SecurityPinRejected
                    | StageLifecyclePhase::SelfLoopbackBlocked
                    | StageLifecyclePhase::Failed
            )
        {
            rt.status.phase = StageLifecyclePhase::Idle;
        }
    }

    pub fn resolve_worker_binary(&self) -> Option<PathBuf> {
        Self::find_worker(self.worker_bin_override.as_ref())
    }

    fn find_worker(worker_override: Option<&PathBuf>) -> Option<PathBuf> {
        let is_real_bin = |p: &Path| -> bool {
            std::fs::metadata(p)
                .map(|m| m.is_file() && m.len() > 1024)
                .unwrap_or(false)
        };
        if let Some(p) = worker_override {
            return is_real_bin(p).then(|| p.clone());
        }
        #[cfg(target_os = "macos")]
        {
            crate::macos::sidecar(&std::env::current_exe().ok()?, "vv-stage-worker")
        }
        #[cfg(not(target_os = "macos"))]
        Self::resolve_player_for_platform(is_real_bin)
    }

    #[cfg(not(target_os = "macos"))]
    fn resolve_player_for_platform(is_real_bin: impl Fn(&Path) -> bool) -> Option<PathBuf> {
        let bin_name = if cfg!(windows) {
            "vv-stage-worker.exe"
        } else {
            "vv-stage-worker"
        };
        if let Ok(cur_exe) = std::env::current_exe()
            && let Some(dir) = cur_exe.parent()
        {
            let sibling = dir.join(bin_name);
            if is_real_bin(&sibling) {
                return Some(sibling);
            }
        }
        let candidates = [
            PathBuf::from(format!("../stage-worker/build/{bin_name}")),
            PathBuf::from(format!("../stage-worker/build/Release/{bin_name}")),
            PathBuf::from(format!("desktop/stage-worker/build/{bin_name}")),
        ];
        candidates.into_iter().find(|p| is_real_bin(p))
    }

    fn preflight_validate(
        &self,
        req: &mut StageLaunchRequest,
        local_host_ed25519_hex: &str,
    ) -> Result<(String, u64), StageSupervisorStatus> {
        self.runtime.lock().expect("stage mutex").status.pairing_target = None;
        // 1. Pre-spawn `-409` Anti-Self-Loopback check against both client identity and local Vibepollo host!
        let is_self_loopback = (!local_host_ed25519_hex.is_empty()
            && req
                .pinned_server_ed25519_hex
                .eq_ignore_ascii_case(local_host_ed25519_hex))
            || (!req.client_ed25519_pubkey_hex.is_empty()
                && req
                    .client_ed25519_pubkey_hex
                    .eq_ignore_ascii_case(&req.pinned_server_ed25519_hex));
        if is_self_loopback {
            req.client_pkcs8_hex.zeroize();
            req.easytier_pipe_json.zeroize();
            let mut rt = self.runtime.lock().expect("stage mutex");
            if rt.sessions.is_empty() {
                rt.status.phase = StageLifecyclePhase::SelfLoopbackBlocked;
                rt.status.webview_destroyed_for_zero_ram = false;
            }
            rt.status.last_exit_code = VSP_CONNECT_ERR_SELF_LOOPBACK;
            rt.status.security_alert_banner = Some(crate::ui_language::own_address().into());
            return Err(rt.status.clone());
        }

        // 2. Reject stale shortcuts / unpaired or non-VSP1 targets (`-403`).
        let key = req.pinned_server_ed25519_hex.to_ascii_lowercase();
        let approval = self.store.as_ref().map_or(0, |store| store.pairing_revision(&key));
        let blocked = self.store.as_ref().is_some_and(|store| store.requires_pairing(&key));
        if blocked || !req.target_supports_vsp1 || key.len() != 64 {
            req.client_pkcs8_hex.zeroize();
            req.easytier_pipe_json.zeroize();
            let mut rt = self.runtime.lock().expect("stage mutex");
            if rt.sessions.is_empty() {
                rt.status.phase = StageLifecyclePhase::SecurityPinRejected;
                rt.status.webview_destroyed_for_zero_ram = false;
            }
            if blocked {
                rt.status.pairing_target = self.store.as_ref().and_then(|store| {
                    store
                        .saved_hosts()
                        .into_iter()
                        .find(|card| card.ed25519_pubkey_hex.eq_ignore_ascii_case(&key))
                });
            }
            rt.status.last_exit_code = VSP_CONNECT_ERR_SECURITY_PIN_REJECTED;
            rt.status.security_alert_banner = Some(crate::ui_language::enter_pairing_code().into());
            return Err(rt.status.clone());
        }

        // 3. Duplicate host guard: focus/return existing session instead of spawning a duplicate.
        let existing_pid = {
            let rt = self.runtime.lock().expect("stage mutex");
            if let Some(existing_id) = rt.host_to_session.get(&key)
                && let Some(entry) = rt.sessions.get(existing_id)
            {
                Some((entry.pid, rt.status.clone()))
            } else {
                None
            }
        };
        if let Some((pid, status)) = existing_pid {
            req.client_pkcs8_hex.zeroize();
            req.easytier_pipe_json.zeroize();
            if let Some(p) = pid {
                try_focus_pid_window(p);
            }
            return Err(status);
        }

        Ok((key, approval))
    }

    fn prepare_worker_command(
        &self,
        worker_path: &Path,
        req: &mut StageLaunchRequest,
        dry_run_handshake: bool,
    ) -> Result<(Command, Vec<u8>, Option<vibe_quic_core::p2p_prewarm::PreparedRoute>), StageSupervisorStatus> {
        let mut cmd = Command::new(worker_path);
        let route = vibe_quic_core::controller_route::ControllerRoute::current()
            .and_then(|value| serde_json::to_string(&value).map_err(|e| e.to_string()));
        let Ok(snapshot) = route else {
            req.client_pkcs8_hex.zeroize();
            req.easytier_pipe_json.zeroize();
            let mut rt = self.runtime.lock().expect("stage mutex");
            if rt.sessions.is_empty() {
                rt.status.phase = StageLifecyclePhase::Failed;
            }
            rt.status.last_exit_code = VIBE_ERR_EINVAL;
            rt.status.security_alert_banner = Some(crate::ui_language::review_network().into());
            return Err(rt.status.clone());
        };
        cmd.env("VVREMOTE_UI_LANGUAGE", crate::ui_language::current().tag());
        cmd.env(vibe_quic_core::controller_route::STAGE_ROUTE_ENV, snapshot);
        let hint_env = vibe_quic_core::p2p_prewarm::STAGE_HINT_ENV;
        cmd.env_remove(hint_env);
        let prepared = self.peers.take(&req.pinned_server_ed25519_hex, &req.target_endpoint);
        if let Some(hint) = prepared.as_ref().and_then(|item| item.launch_hint()) {
            cmd.env(hint_env, hint);
        }
        if dry_run_handshake {
            cmd.arg("--dry-run-handshake").arg("--frames").arg("2");
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        #[derive(Serialize)]
        struct WorkerInput<'a> {
            #[serde(flatten)]
            request: &'a StageLaunchRequest,
            controller: Option<&'a crate::controller_settings::ControllerSettings>,
            theme: crate::controller_settings::ThemeChoice,
            download_dir: String,
            default_experiments: i32,
        }
        let profiles = self.store.as_ref().map(|s| s.profiles());
        let options = profiles.as_ref().and_then(|p| p.get(&req.pinned_server_ed25519_hex));
        if let Some(settings) = options {
            settings.apply(req);
        }
        let payload_bytes = serde_json::to_vec(&WorkerInput {
            request: req,
            controller: options,
            theme: profiles.as_ref().map(|p| p.theme).unwrap_or_default(),
            download_dir: self.store.as_ref().map(|s| s.download_dir()).unwrap_or_default(),
            default_experiments: profiles.as_ref().map_or(0, |p| p.defaults.experiment_requests),
        })
        .unwrap_or_default();
        req.client_pkcs8_hex.zeroize();
        req.easytier_pipe_json.zeroize();
        Ok((cmd, payload_bytes, prepared))
    }

    async fn monitor_worker_child<FReady>(
        &self,
        session_id: String,
        host_key: String,
        approval: u64,
        keep_workbench_open: bool,
        mut child: tokio::process::Child,
        mut stop_rx: Option<oneshot::Receiver<()>>,
        mut on_stage_ready: FReady,
    ) -> (StageSupervisorStatus, bool, i32)
    where
        FReady: FnMut(bool),
    {
        let mut structured_abort_code: Option<i32> = None;
        let mut saw_stage_ready = false;

        if let Some(child_stdout) = child.stdout.take() {
            let mut lines = BufReader::new(child_stdout).lines();
            loop {
                let next_line = match &mut stop_rx {
                    Some(rx) => {
                        tokio::select! {
                            _ = rx => {
                                let _ = child.kill().await;
                                structured_abort_code = Some(0);
                                break;
                            }
                            line = lines.next_line() => line,
                        }
                    }
                    None => lines.next_line().await,
                };
                let Ok(Some(line)) = next_line else { break };
                if let Ok(ev) = serde_json::from_str::<Value>(&line) {
                    let event = ev.get("event").and_then(Value::as_str);
                    if (event == Some("STAGE_READY") || (saw_stage_ready && event == Some("CAPABILITIES")))
                        && let Some(store) = &self.store
                        && let Some(bits) = ev["experimentCapabilities"].as_u64().and_then(|v| u8::try_from(v).ok())
                    {
                        let key = host_key.clone();
                        let _ = store.write(move |s| s.remember_capabilities(&key, bits)).await;
                    }
                    match event {
                        Some("APPEARANCE") if saw_stage_ready => {
                            if let Some(store) = &self.store
                                && let Ok(theme) = serde_json::from_value(ev["theme"].clone())
                            {
                                let _ = store.write(move |s| s.save_theme(theme)).await;
                            }
                        }
                        Some("STAGE_READY") => {
                            saw_stage_ready = true;
                            {
                                let mut rt = self.runtime.lock().expect("stage mutex");
                                if let Some(entry) = rt.sessions.get_mut(&session_id) {
                                    entry.phase = StageLifecyclePhase::StreamingZeroWebview;
                                }
                                rt.status.webview_destroyed_for_zero_ram = !keep_workbench_open;
                                rt.sync_aggregate();
                            }
                            on_stage_ready(keep_workbench_open);
                        }
                        Some("CONTROLLER_SETTINGS") if saw_stage_ready => {
                            if let Some(store) = &self.store {
                                let key = host_key.clone();
                                let saved = store.write(move |s| s.update_live(&key, &ev["changes"])).await;
                                if let Err(error) = saved.and_then(|r| r) {
                                    eprintln!("controller settings: {error}");
                                }
                            }
                        }
                        Some("NETWORK_DEBUG") if saw_stage_ready => {
                            if let Some(store) = &self.store {
                                let _ = store.write(move |s| s.append_network_sample(&ev)).await;
                            }
                        }
                        Some("STAGE_ABORT") => {
                            structured_abort_code =
                                ev.get("code").and_then(Value::as_i64).map(|c| c as i32);
                        }
                        _ => {}
                    }
                }
            }
        }

        let os_code = child
            .wait()
            .await
            .ok()
            .and_then(|s| s.code())
            .unwrap_or(VIBE_ERR_EINVAL);
        let final_code = structured_abort_code.unwrap_or(os_code);
        let pairing_target = if structured_abort_code == Some(VSP_CONNECT_ERR_SECURITY_PIN_REJECTED)
            && let Some(store) = &self.store
        {
            let key = host_key.clone();
            store.write(move |s| s.suspend_pairing(&key, approval)).await.unwrap_or_default()
        } else {
            None
        };
        if pairing_target.is_some() {
            self.peers.invalidate();
        }

        let mut rt = self.runtime.lock().expect("stage mutex");
        rt.sessions.remove(&session_id);
        rt.controls.remove(&session_id);
        if rt.host_to_session.get(&host_key).is_some_and(|id| id == &session_id) {
            rt.host_to_session.remove(&host_key);
        }
        let is_last_session = rt.sessions.is_empty();
        rt.status.last_exit_code = final_code;
        rt.status.pairing_target = pairing_target;
        rt.sync_aggregate();

        if is_last_session {
            rt.status.webview_destroyed_for_zero_ram = saw_stage_ready && !keep_workbench_open;
            match final_code {
                0 => {
                    rt.status.phase = StageLifecyclePhase::ExitedCleanly;
                    rt.status.security_alert_banner = None;
                }
                VSP_CONNECT_ERR_SECURITY_PIN_REJECTED => {
                    rt.status.phase = StageLifecyclePhase::SecurityPinRejected;
                    rt.status.security_alert_banner = Some(crate::ui_language::key_mismatch().into());
                }
                VSP_CONNECT_ERR_SELF_LOOPBACK => {
                    rt.status.phase = StageLifecyclePhase::SelfLoopbackBlocked;
                    rt.status.security_alert_banner = Some(crate::ui_language::self_connection().into());
                }
                VSP_ERR_PRIVACY_UNAVAILABLE => {
                    rt.status.phase = StageLifecyclePhase::Failed;
                    rt.status.security_alert_banner = Some(crate::ui_language::privacy_unsupported().into());
                }
                VSP_ERR_HOST_DISCONNECTED => {
                    rt.status.phase = StageLifecyclePhase::ExitedCleanly;
                    rt.status.security_alert_banner = Some(crate::ui_language::closed_by_host().into());
                }
                VSP_ERR_CONNECTION_TIMED_OUT => {
                    rt.status.phase = StageLifecyclePhase::Failed;
                    rt.status.security_alert_banner = Some(crate::ui_language::reconnect_timeout().into());
                }
                _ => {
                    rt.status.phase = StageLifecyclePhase::Failed;
                    rt.status.security_alert_banner = Some(crate::ui_language::player_exit(&final_code));
                }
            }
        }
        (rt.status.clone(), is_last_session, final_code)
    }

    /// Non-blocking multi-session launcher: validates preflight security locks (`-409`, `-403`),
    /// checks duplicate host sessions, spawns `vv-stage-worker` with one-shot `stdin` secret delivery,
    /// registers the session, and monitors its lifecycle asynchronously.
    pub async fn start_stage_session<FReady, FExit>(
        self: &Arc<Self>,
        mut req: StageLaunchRequest,
        local_host_ed25519_hex: &str,
        dry_run_handshake: bool,
        keep_workbench_open: bool,
        on_stage_ready: FReady,
        on_session_exit: FExit,
    ) -> StageSupervisorStatus
    where
        FReady: FnOnce(bool) + Send + 'static,
        FExit: FnOnce(bool, i32) + Send + 'static,
    {
        let (host_key, approval) = match self.preflight_validate(&mut req, local_host_ed25519_hex) {
            Ok(v) => v,
            Err(status) => return status,
        };

        let (session_id, seq) = {
            let mut rt = self.runtime.lock().expect("stage mutex");
            rt.next_seq += 1;
            rt.status.keep_workbench_open = keep_workbench_open;
            rt.status.security_alert_banner = None;
            (format!("stage-{}", rt.next_seq), rt.next_seq)
        };

        let worker_override = self.worker_bin_override.clone();
        let worker_path = tokio::task::spawn_blocking(move || Self::find_worker(worker_override.as_ref()))
            .await
            .ok()
            .flatten();

        let Some(worker_path) = worker_path else {
            let mut serialized = serde_json::to_string(&req).unwrap_or_default();
            serialized.zeroize();
            req.client_pkcs8_hex.zeroize();
            req.easytier_pipe_json.zeroize();
            if dry_run_handshake {
                let status = {
                    let mut rt = self.runtime.lock().expect("stage mutex");
                    let entry = StageSessionEntry {
                        session_id: session_id.clone(),
                        host_pubkey_hex: host_key.clone(),
                        target_endpoint: req.target_endpoint.clone(),
                        app_id: req.app_id,
                        pid: Some(10_000 + seq as u32),
                        phase: StageLifecyclePhase::StreamingZeroWebview,
                    };
                    rt.sessions.insert(session_id.clone(), entry);
                    rt.host_to_session.insert(host_key, session_id.clone());
                    rt.controls.insert(
                        session_id,
                        SessionControl {
                            stop_tx: None,
                            dry_run_on_exit: Some(Box::new(on_session_exit)),
                        },
                    );
                    rt.status.last_exit_code = 0;
                    rt.status.webview_destroyed_for_zero_ram = !keep_workbench_open;
                    rt.sync_aggregate();
                    rt.status.clone()
                };
                on_stage_ready(keep_workbench_open);
                return status;
            }
            let mut rt = self.runtime.lock().expect("stage mutex");
            if rt.sessions.is_empty() {
                rt.status.phase = StageLifecyclePhase::Failed;
                rt.status.webview_destroyed_for_zero_ram = false;
            }
            rt.status.last_exit_code = VIBE_ERR_EINVAL;
            rt.status.security_alert_banner = Some(crate::ui_language::missing_player().into());
            return rt.status.clone();
        };

        let target_endpoint = req.target_endpoint.clone();
        let app_id = req.app_id;
        let (mut cmd, mut payload_bytes, prepared) =
            match self.prepare_worker_command(&worker_path, &mut req, dry_run_handshake) {
                Ok(v) => v,
                Err(status) => return status,
            };

        let Ok(Ok(mut child)) = tokio::task::spawn_blocking(move || cmd.spawn()).await else {
            payload_bytes.zeroize();
            let mut rt = self.runtime.lock().expect("stage mutex");
            if rt.sessions.is_empty() {
                rt.status.phase = StageLifecyclePhase::Failed;
            }
            rt.status.last_exit_code = VIBE_ERR_EINVAL;
            rt.status.security_alert_banner = Some(crate::ui_language::start_player().into());
            return rt.status.clone();
        };

        let pid = child.id();
        let (stop_tx, stop_rx) = oneshot::channel();
        let initial_status = {
            let mut rt = self.runtime.lock().expect("stage mutex");
            let entry = StageSessionEntry {
                session_id: session_id.clone(),
                host_pubkey_hex: host_key.clone(),
                target_endpoint,
                app_id,
                pid,
                phase: StageLifecyclePhase::Handshaking,
            };
            rt.sessions.insert(session_id.clone(), entry);
            rt.host_to_session.insert(host_key.clone(), session_id.clone());
            rt.controls.insert(
                session_id.clone(),
                SessionControl { stop_tx: Some(stop_tx), dry_run_on_exit: None },
            );
            rt.sync_aggregate();
            rt.status.clone()
        };

        drop(prepared);
        if let Some(mut child_stdin) = child.stdin.take() {
            let _ = child_stdin.write_all(&payload_bytes).await;
            let _ = child_stdin.shutdown().await;
        }
        payload_bytes.zeroize();

        let sup = Arc::clone(self);
        let mut ready_cb = Some(on_stage_ready);
        tokio::spawn(async move {
            let (_, is_last, final_code) = sup
                .monitor_worker_child(
                    session_id,
                    host_key,
                    approval,
                    keep_workbench_open,
                    child,
                    Some(stop_rx),
                    move |keep_open| {
                        if let Some(cb) = ready_cb.take() {
                            cb(keep_open);
                        }
                    },
                )
                .await;
            on_session_exit(is_last, final_code);
        });

        initial_status
    }

    /// Blocking single-launch path preserved for `--connect` direct-launch zero-WebView shortcuts
    /// and existing synchronous callers.
    pub async fn launch_stage_session<FReady>(
        &self,
        mut req: StageLaunchRequest,
        local_host_ed25519_hex: &str,
        dry_run_handshake: bool,
        mut on_stage_ready_close_webview: FReady,
    ) -> StageSupervisorStatus
    where
        FReady: FnMut(),
    {
        let (host_key, approval) = match self.preflight_validate(&mut req, local_host_ed25519_hex) {
            Ok(v) => v,
            Err(status) => return status,
        };

        let session_id = {
            let mut rt = self.runtime.lock().expect("stage mutex");
            rt.next_seq += 1;
            rt.status.phase = StageLifecyclePhase::Handshaking;
            rt.status.security_alert_banner = None;
            format!("stage-{}", rt.next_seq)
        };

        let worker_override = self.worker_bin_override.clone();
        let Ok(Some(worker_path)) =
            tokio::task::spawn_blocking(move || Self::find_worker(worker_override.as_ref())).await
        else {
            let mut serialized = serde_json::to_string(&req).unwrap_or_default();
            serialized.zeroize();
            req.client_pkcs8_hex.zeroize();
            req.easytier_pipe_json.zeroize();
            let mut rt = self.runtime.lock().expect("stage mutex");
            if dry_run_handshake {
                on_stage_ready_close_webview();
                rt.status.phase = StageLifecyclePhase::ExitedCleanly;
                rt.status.last_exit_code = 0;
                rt.status.webview_destroyed_for_zero_ram = true;
            } else {
                rt.status.phase = StageLifecyclePhase::Failed;
                rt.status.last_exit_code = VIBE_ERR_EINVAL;
                rt.status.webview_destroyed_for_zero_ram = false;
                rt.status.security_alert_banner = Some(crate::ui_language::missing_player().into());
            }
            return rt.status.clone();
        };

        let target_endpoint = req.target_endpoint.clone();
        let app_id = req.app_id;
        let (mut cmd, mut payload_bytes, prepared) =
            match self.prepare_worker_command(&worker_path, &mut req, dry_run_handshake) {
                Ok(v) => v,
                Err(status) => return status,
            };

        let Ok(Ok(mut child)) = tokio::task::spawn_blocking(move || cmd.spawn()).await else {
            payload_bytes.zeroize();
            let mut rt = self.runtime.lock().expect("stage mutex");
            if rt.sessions.is_empty() {
                rt.status.phase = StageLifecyclePhase::Failed;
            }
            rt.status.last_exit_code = VIBE_ERR_EINVAL;
            rt.status.security_alert_banner = Some(crate::ui_language::start_player().into());
            return rt.status.clone();
        };

        let pid = child.id();
        {
            let mut rt = self.runtime.lock().expect("stage mutex");
            let entry = StageSessionEntry {
                session_id: session_id.clone(),
                host_pubkey_hex: host_key.clone(),
                target_endpoint,
                app_id,
                pid,
                phase: StageLifecyclePhase::Handshaking,
            };
            rt.sessions.insert(session_id.clone(), entry);
            rt.host_to_session.insert(host_key.clone(), session_id.clone());
            rt.sync_aggregate();
        }

        drop(prepared);
        if let Some(mut child_stdin) = child.stdin.take() {
            let _ = child_stdin.write_all(&payload_bytes).await;
            let _ = child_stdin.shutdown().await;
        }
        payload_bytes.zeroize();

        let (status, _, _) = self
            .monitor_worker_child(
                session_id,
                host_key,
                approval,
                false,
                child,
                None,
                move |_| on_stage_ready_close_webview(),
            )
            .await;
        status
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    fn make_req(endpoint: &str, host_key: &str) -> StageLaunchRequest {
        StageLaunchRequest {
            target_endpoint: endpoint.into(), client_ed25519_pubkey_hex: "aa".repeat(32),
            client_pkcs8_hex: "secret-pkcs8".into(), pinned_server_ed25519_hex: host_key.into(),
            app_id: 1, width: 1920, height: 1080, fps_x100: 6000, target_max_bitrate_kbps: 40000,
            display_index: 0, enable_hdr10: false, enable_duplex_mic: false,
            target_supports_vsp1: true, easytier_pipe_json: String::new(),
        }
    }

    #[tokio::test]
    async fn concurrent_distinct_hosts_and_duplicate_guard() {
        let sup = Arc::new(StageSupervisor::new(Some(PathBuf::from("/nonexistent/worker"))));
        let (host_a, host_b, local_fp) = ("11".repeat(32), "22".repeat(32), "99".repeat(32));
        let (closed, last_exit) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
        let c1 = Arc::clone(&closed);
        let st1 = sup.start_stage_session(make_req("192.0.2.10:47999", &host_a), &local_fp, true, true, move |keep| { if !keep { c1.fetch_add(1, Ordering::SeqCst); } }, |_, _| {}).await;
        assert!(st1.active_sessions.len() == 1 && st1.active_sessions[0].host_pubkey_hex == host_a);
        assert!(st1.keep_workbench_open && !st1.webview_destroyed_for_zero_ram && closed.load(Ordering::SeqCst) == 0);
        let ex = Arc::clone(&last_exit);
        let st2 = sup.start_stage_session(make_req("192.0.2.11:47999", &host_b), &local_fp, true, true, |_| {}, move |is_last, _| { if is_last { ex.store(true, Ordering::SeqCst); } }).await;
        assert!(st2.active_sessions.len() == 2 && sup.active_session_count() == 2);
        let st_dup = sup.start_stage_session(make_req("192.0.2.10:47999", &host_a), &local_fp, true, true, |_| {}, |_, _| {}).await;
        assert!(st_dup.active_sessions.len() == 2 && sup.focus_session(&host_a).is_some());
        let st_after_a = sup.disconnect_session(&host_a);
        assert!(st_after_a.active_sessions.len() == 1 && st_after_a.active_sessions[0].host_pubkey_hex == host_b && st_after_a.phase == StageLifecyclePhase::StreamingZeroWebview && !last_exit.load(Ordering::SeqCst));
        let st_after_b = sup.disconnect_session(&host_b);
        assert!(st_after_b.active_sessions.is_empty() && st_after_b.phase == StageLifecyclePhase::ExitedCleanly && last_exit.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn webview_teardown_runs_only_when_keep_workbench_open_is_false() {
        let sup = Arc::new(StageSupervisor::new(Some(PathBuf::from("/nonexistent/worker"))));
        let (host_a, local_fp, torn_down) = ("33".repeat(32), "99".repeat(32), Arc::new(AtomicBool::new(false)));
        let flag = Arc::clone(&torn_down);
        let st = sup.start_stage_session(make_req("192.0.2.12:47999", &host_a), &local_fp, true, false, move |keep| { if !keep { flag.store(true, Ordering::SeqCst); } }, |_, _| {}).await;
        assert!(torn_down.load(Ordering::SeqCst) && st.webview_destroyed_for_zero_ram && !st.keep_workbench_open);
        sup.disconnect_session(&host_a);
    }
}
