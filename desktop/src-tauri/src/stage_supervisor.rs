//! Native stage worker supervisor (`StageSup`, `unified-desktop-ui-fusion-architecture.md` §4.2):
//! - Tracks multiple concurrent `vv-stage-worker` sessions keyed by session ID and host public key;
//! - Prevents duplicate connections to the same host while allowing concurrent workers for distinct hosts;
//! - Spawns `vv-stage-worker` via `tokio::process::Command` with a one-shot anonymous `stdin` pipe,
//!   writing secrets once and immediately wiping memory via `zeroize::Zeroize`;
//! - Respects `keep_workbench_open` (zero-RAM WebView teardown when disabled, reopening only when
//!   the last active worker exits);
//! - Supports single-flight launch reservation, handshake cancellation, P2P startup diagnostics,
//!   and `--connect <endpoint>` direct-launch zero-WebView CLI shortcuts.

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

#[path = "stage_diagnostics.rs"]
mod diagnostics;
use diagnostics::*;

use crate::ssot_constants::{
    VIBE_ERR_EINVAL, VSP_CONNECT_ERR_SECURITY_PIN_REJECTED, VSP_CONNECT_ERR_SELF_LOOPBACK,
    VSP_ERR_APP_UNAVAILABLE, VSP_ERR_CONNECTION_TIMED_OUT, VSP_ERR_DISPLAY_UNAVAILABLE,
    VSP_ERR_HOST_DISCONNECTED, VSP_ERR_PRIVACY_UNAVAILABLE,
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
    pub progress: Option<StageProgressInfo>,
    #[serde(default)]
    pub abort_reason: Option<String>,
    #[serde(default)]
    pub p2p_startup: Option<P2pStartupDiagnostic>,
    // The original WebView may have been destroyed before an unexpected exit.
    // Retain only the public pin and app id, never the one-shot launch payload.
    #[serde(default)]
    pub retry_target: Option<(String, u32)>,
    #[serde(default)]
    pub active_sessions: Vec<StageSessionEntry>,
    #[serde(default)]
    pub keep_workbench_open: bool,
}

impl StageSupervisorStatus {
    pub fn should_reopen_lobby_webview(&self) -> bool {
        self.active_worker_pid.is_none()
            && self.active_sessions.is_empty()
            && !matches!(
                self.phase,
                StageLifecyclePhase::Handshaking | StageLifecyclePhase::StreamingZeroWebview
            )
    }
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
            progress: None,
            abort_reason: None,
            p2p_startup: None,
            retry_target: None,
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
struct StageSupervisorInner {
    status: StageSupervisorStatus,
    session_generation: u64,
    active_generation: Option<u64>,
    cancel_tx: Option<tokio::sync::watch::Sender<bool>>,
    sessions: HashMap<String, StageSessionEntry>,
    host_to_session: HashMap<String, String>,
    controls: HashMap<String, SessionControl>,
    next_seq: u64,
}

impl StageSupervisorInner {
    fn is_session_active(&self) -> bool {
        !self.sessions.is_empty()
            || matches!(
                self.status.phase,
                StageLifecyclePhase::Handshaking | StageLifecyclePhase::StreamingZeroWebview
            )
            || self.status.active_worker_pid.is_some()
    }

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

pub(crate) struct LaunchSlot {
    generation: u64,
    cancel_rx: tokio::sync::watch::Receiver<bool>,
}

pub struct StageSupervisor {
    pub peers: Arc<crate::peer_cache::PeerCache>,
    worker_bin_override: Option<PathBuf>,
    store: Option<Arc<crate::local_store::LocalDesktopStore>>,
    state: Mutex<StageSupervisorInner>,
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

fn apply_exit_code_status(status: &mut StageSupervisorStatus, final_code: i32) {
    if final_code == 0 {
        status.abort_reason = None;
        status.p2p_startup = None;
    }
    match final_code {
        0 => {
            status.phase = StageLifecyclePhase::ExitedCleanly;
            status.security_alert_banner = None;
        }
        VSP_CONNECT_ERR_SECURITY_PIN_REJECTED => {
            status.phase = StageLifecyclePhase::SecurityPinRejected;
            status.security_alert_banner = Some(crate::ui_language::key_mismatch().into());
        }
        VSP_CONNECT_ERR_SELF_LOOPBACK => {
            status.phase = StageLifecyclePhase::SelfLoopbackBlocked;
            status.security_alert_banner = Some(crate::ui_language::self_connection().into());
        }
        VSP_ERR_PRIVACY_UNAVAILABLE => {
            status.phase = StageLifecyclePhase::Failed;
            status.security_alert_banner = Some(crate::ui_language::privacy_unsupported().into());
        }
        VSP_ERR_APP_UNAVAILABLE | VSP_ERR_DISPLAY_UNAVAILABLE => {
            status.phase = StageLifecyclePhase::Failed;
            status.security_alert_banner = Some(
                if final_code == VSP_ERR_APP_UNAVAILABLE {
                    crate::ui_language::app_unavailable()
                } else {
                    crate::ui_language::display_unavailable()
                }
                .into(),
            );
        }
        VSP_ERR_HOST_DISCONNECTED => {
            status.phase = StageLifecyclePhase::ExitedCleanly;
            status.security_alert_banner = Some(crate::ui_language::closed_by_host().into());
        }
        _ => {
            status.phase = StageLifecyclePhase::Failed;
            status.security_alert_banner = Some(
                resolve_p2p_failure_banner(
                    status.abort_reason.as_deref(),
                    status.p2p_startup.as_ref(),
                )
                .unwrap_or_else(|| {
                    if final_code == VSP_ERR_CONNECTION_TIMED_OUT {
                        crate::ui_language::reconnect_timeout().into()
                    } else {
                        crate::ui_language::player_exit().into()
                    }
                }),
            );
        }
    }
    if status.phase != StageLifecyclePhase::Failed {
        status.retry_target = None;
    }
}

impl StageSupervisor {
    pub fn new(worker_bin_override: Option<PathBuf>) -> Self {
        Self {
            worker_bin_override,
            store: None,
            peers: Default::default(),
            state: Mutex::new(StageSupervisorInner::default()),
        }
    }

    pub fn with_store(store: Arc<crate::local_store::LocalDesktopStore>) -> Self {
        let keep_open = store.keep_workbench_open();
        let mut inner = StageSupervisorInner::default();
        inner.status.keep_workbench_open = keep_open;
        Self {
            worker_bin_override: None,
            store: Some(store),
            peers: Default::default(),
            state: Mutex::new(inner),
        }
    }

    pub fn status(&self) -> StageSupervisorStatus {
        self.state.lock().expect("stage supervisor mutex").status.clone()
    }

    pub fn set_keep_workbench_open(&self, enabled: bool) -> StageSupervisorStatus {
        let mut inner = self.state.lock().expect("stage supervisor mutex");
        inner.status.keep_workbench_open = enabled;
        inner.status.clone()
    }

    pub fn active_session_count(&self) -> usize {
        self.state.lock().expect("stage supervisor mutex").sessions.len()
    }

    pub fn focus_session(&self, session_or_host: &str) -> Option<StageSessionEntry> {
        let entry = {
            let inner = self.state.lock().expect("stage supervisor mutex");
            let id = inner.resolve_session_id(session_or_host)?;
            inner.sessions.get(&id).cloned()?
        };
        if let Some(pid) = entry.pid {
            try_focus_pid_window(pid);
        }
        Some(entry)
    }

    pub fn disconnect_session(&self, session_or_host: &str) -> StageSupervisorStatus {
        let (stop_tx, dry_run_cb, remaining_empty, status) = {
            let mut inner = self.state.lock().expect("stage supervisor mutex");
            let Some(id) = inner.resolve_session_id(session_or_host) else {
                return inner.status.clone();
            };
            let ctrl = inner.controls.remove(&id);
            if let Some(entry) = inner.sessions.remove(&id) {
                if inner
                    .host_to_session
                    .get(&entry.host_pubkey_hex)
                    .is_some_and(|sid| sid == &id)
                {
                    inner.host_to_session.remove(&entry.host_pubkey_hex);
                }
            }
            inner.sync_aggregate();
            let empty = inner.sessions.is_empty();
            if empty {
                inner.status.phase = StageLifecyclePhase::ExitedCleanly;
                inner.status.last_exit_code = 0;
                inner.status.security_alert_banner = None;
                inner.status.progress = None;
                inner.status.retry_target = None;
            }
            let (tx, cb) = match ctrl {
                Some(mut c) => (c.stop_tx.take(), c.dry_run_on_exit.take()),
                None => (None, None),
            };
            (tx, cb, empty, inner.status.clone())
        };
        if let Some(tx) = stop_tx {
            let _ = tx.send(());
        } else if let Some(cb) = dry_run_cb {
            cb(remaining_empty, 0);
        }
        status
    }

    // Reserve before the first asynchronous IPC query so cancellation during
    // host discovery also applies to this launch.
    pub(crate) fn reserve_launch(&self) -> Result<LaunchSlot, StageSupervisorStatus> {
        let mut inner = self.state.lock().expect("stage supervisor mutex");
        if inner.is_session_active() {
            return Err(inner.status.clone());
        }
        let (tx, cancel_rx) = tokio::sync::watch::channel(false);
        inner.session_generation = inner.session_generation.wrapping_add(1);
        let generation = inner.session_generation;
        inner.active_generation = Some(generation);
        inner.cancel_tx = Some(tx);
        let keep_open = inner.status.keep_workbench_open;
        inner.status = StageSupervisorStatus {
            phase: StageLifecyclePhase::Handshaking,
            keep_workbench_open: keep_open,
            ..Default::default()
        };
        Ok(LaunchSlot { generation, cancel_rx })
    }

    pub fn cancel_stage_launch(&self) -> StageSupervisorStatus {
        let mut stop_txs = Vec::new();
        let status = {
            let mut inner = self.state.lock().expect("stage supervisor mutex");
            if inner.status.phase == StageLifecyclePhase::Handshaking
                && let Some(tx) = inner.cancel_tx.take()
            {
                let _ = tx.send(true);
                inner.active_generation = None;
                let keep_open = inner.status.keep_workbench_open;
                inner.status = StageSupervisorStatus {
                    keep_workbench_open: keep_open,
                    ..Default::default()
                };
            }
            let handshaking_ids: Vec<String> = inner
                .sessions
                .iter()
                .filter(|(_, s)| s.phase == StageLifecyclePhase::Handshaking)
                .map(|(id, _)| id.clone())
                .collect();
            for id in handshaking_ids {
                if let Some(mut ctrl) = inner.controls.remove(&id)
                    && let Some(tx) = ctrl.stop_tx.take()
                {
                    stop_txs.push(tx);
                }
                if let Some(entry) = inner.sessions.remove(&id)
                    && inner
                        .host_to_session
                        .get(&entry.host_pubkey_hex)
                        .is_some_and(|sid| sid == &id)
                {
                    inner.host_to_session.remove(&entry.host_pubkey_hex);
                }
            }
            if !stop_txs.is_empty() {
                inner.sync_aggregate();
                if inner.sessions.is_empty() {
                    let keep_open = inner.status.keep_workbench_open;
                    inner.status = StageSupervisorStatus {
                        keep_workbench_open: keep_open,
                        ..Default::default()
                    };
                }
            }
            inner.status.clone()
        };
        for tx in stop_txs {
            let _ = tx.send(());
        }
        status
    }

    pub fn clear_security_banner(&self) {
        let mut inner = self.state.lock().expect("stage supervisor mutex");
        inner.status.security_alert_banner = None;
        inner.status.pairing_target = None;
        inner.status.progress = None;
        inner.status.abort_reason = None;
        inner.status.p2p_startup = None;
        inner.status.retry_target = None;
        if inner.sessions.is_empty()
            && matches!(
                inner.status.phase,
                StageLifecyclePhase::SecurityPinRejected
                    | StageLifecyclePhase::SelfLoopbackBlocked
                    | StageLifecyclePhase::Failed
            )
        {
            inner.status.phase = StageLifecyclePhase::Idle;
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
        self.state.lock().expect("stage mutex").status.pairing_target = None;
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
            let mut inner = self.state.lock().expect("stage mutex");
            if inner.sessions.is_empty() {
                inner.status.phase = StageLifecyclePhase::SelfLoopbackBlocked;
                inner.status.webview_destroyed_for_zero_ram = false;
            }
            inner.status.last_exit_code = VSP_CONNECT_ERR_SELF_LOOPBACK;
            inner.status.security_alert_banner = Some(crate::ui_language::own_address().into());
            return Err(inner.status.clone());
        }

        // 2. Reject stale shortcuts / unpaired or non-VSP1 targets (`-403`).
        let key = req.pinned_server_ed25519_hex.to_ascii_lowercase();
        let approval = self.store.as_ref().map_or(0, |store| store.pairing_revision(&key));
        let blocked = self.store.as_ref().is_some_and(|store| store.requires_pairing(&key));
        if blocked || !req.target_supports_vsp1 || key.len() != 64 {
            req.client_pkcs8_hex.zeroize();
            req.easytier_pipe_json.zeroize();
            let mut inner = self.state.lock().expect("stage mutex");
            if inner.sessions.is_empty() {
                inner.status.phase = StageLifecyclePhase::SecurityPinRejected;
                inner.status.webview_destroyed_for_zero_ram = false;
            }
            if blocked {
                inner.status.pairing_target = self.store.as_ref().and_then(|store| {
                    store
                        .saved_hosts()
                        .into_iter()
                        .find(|card| card.ed25519_pubkey_hex.eq_ignore_ascii_case(&key))
                });
            }
            inner.status.last_exit_code = VSP_CONNECT_ERR_SECURITY_PIN_REJECTED;
            inner.status.security_alert_banner =
                Some(crate::ui_language::enter_pairing_code().into());
            return Err(inner.status.clone());
        }

        // 3. Duplicate host guard: focus/return existing session instead of spawning a duplicate.
        let existing_pid = {
            let inner = self.state.lock().expect("stage mutex");
            if let Some(existing_id) = inner.host_to_session.get(&key)
                && let Some(entry) = inner.sessions.get(existing_id)
            {
                Some((entry.pid, inner.status.clone()))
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
    ) -> Result<
        (Command, Vec<u8>, Option<vibe_quic_core::p2p_prewarm::PreparedRoute>),
        StageSupervisorStatus,
    > {
        let mut cmd = Command::new(worker_path);
        let route = vibe_quic_core::controller_route::ControllerRoute::current()
            .and_then(|value| serde_json::to_string(&value).map_err(|e| e.to_string()));
        let Ok(snapshot) = route else {
            req.client_pkcs8_hex.zeroize();
            req.easytier_pipe_json.zeroize();
            let mut inner = self.state.lock().expect("stage mutex");
            if inner.sessions.is_empty() {
                inner.status.phase = StageLifecyclePhase::Failed;
            }
            inner.status.last_exit_code = VIBE_ERR_EINVAL;
            inner.status.security_alert_banner =
                Some(crate::ui_language::review_network().into());
            return Err(inner.status.clone());
        };
        cmd.env("VVREMOTE_UI_LANGUAGE", crate::ui_language::current().tag());
        cmd.env(vibe_quic_core::controller_route::STAGE_ROUTE_ENV, snapshot);
        cmd.env(
            "VVREMOTE_ALLOW_OVERLAY_ADAPTERS",
            if vibe_quic_core::phys_net::allow_overlay_adapters() {
                "1"
            } else {
                "0"
            },
        );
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
}

#[path = "stage_supervisor_launch.rs"]
mod launch;

#[cfg(test)]
#[path = "stage_supervisor_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "stage_supervisor_multi_tests.rs"]
mod multi_session_tests;
