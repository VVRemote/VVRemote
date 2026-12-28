//! Native stage worker supervisor (`StageSup`, `unified-desktop-ui-fusion-architecture.md` §4.2):
//! - Tracks multiple concurrent `vv-stage-worker` sessions keyed by session ID and host public key;
//! - Prevents duplicate connections to the same host while allowing concurrent workers for distinct hosts;
//! - Spawns `vv-stage-worker` via `tokio::process::Command` with a one-shot anonymous `stdin` pipe,
//!   writing secrets once and immediately wiping memory via `zeroize::Zeroize`;
//! - Respects `keep_workbench_open` (zero-RAM WebView teardown when disabled, reopening only when
//!   the last active worker exits);
//! - Supports single-flight launch reservation, handshake cancellation, P2P startup diagnostics,
//!   and `--connect <endpoint>` direct-launch zero-WebView CLI shortcuts.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::oneshot;
use zeroize::{Zeroize, Zeroizing};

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

// Also wipe on early return and when a pending launch future is dropped.
impl Drop for StageLaunchRequest {
    fn drop(&mut self) {
        self.client_pkcs8_hex.zeroize();
        self.easytier_pipe_json.zeroize();
    }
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
    #[serde(default)]
    pub revision: u64,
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
            revision: 0,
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

#[path = "stage_reservation.rs"]
mod reservation;
use reservation::*;

pub struct StageSupervisor {
    pub peers: Arc<crate::peer_cache::PeerCache>,
    worker_bin_override: Option<PathBuf>,
    session_control: bool,
    store: Option<Arc<crate::local_store::LocalDesktopStore>>,
    file_sessions: crate::file_session_pool::FileSessionPool,
    state: Arc<Mutex<StageSupervisorInner>>,
}

impl Default for StageSupervisor {
    fn default() -> Self {
        Self::new(None)
    }
}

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
            // External test workers retain their original read-to-EOF contract.
            session_control: worker_bin_override.is_none(),
            worker_bin_override,
            store: None,
            peers: Default::default(),
            state: Default::default(),
            file_sessions: Default::default(),
        }
    }

    pub fn with_store(store: Arc<crate::local_store::LocalDesktopStore>) -> Self {
        let files = crate::file_session_pool::FileSessionPool::for_store(&store);
        Self::with_store_and_files(store, files)
    }

    pub(crate) fn with_store_and_files(
        store: Arc<crate::local_store::LocalDesktopStore>,
        file_sessions: crate::file_session_pool::FileSessionPool,
    ) -> Self {
        let keep_open = store.keep_workbench_open();
        let mut inner = StageSupervisorInner::default();
        inner.status.keep_workbench_open = keep_open;
        Self {
            worker_bin_override: None,
            session_control: true,
            store: Some(store),
            peers: Default::default(),
            file_sessions,
            state: Arc::new(Mutex::new(inner)),
        }
    }

    pub fn status(&self) -> StageSupervisorStatus {
        self.state
            .lock()
            .expect("stage supervisor mutex")
            .status
            .clone()
    }

    pub fn set_keep_workbench_open(&self, enabled: bool) -> StageSupervisorStatus {
        let mut inner = self.state.lock().expect("stage supervisor mutex");
        inner.status.keep_workbench_open = enabled;
        inner.status.revision += 1;
        inner.status.clone()
    }

    pub fn active_session_count(&self) -> usize {
        self.state
            .lock()
            .expect("stage supervisor mutex")
            .sessions
            .len()
    }

    pub fn clear_security_banner(&self) {
        let mut inner = self.state.lock().expect("stage supervisor mutex");
        inner.status.revision += 1;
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

    fn prepare_worker_command(
        &self,
        worker_path: &Path,
        req: &mut StageLaunchRequest,
        dry_run_handshake: bool,
    ) -> Result<
        (
            Command,
            Zeroizing<Vec<u8>>,
            Option<vibe_quic_core::p2p_prewarm::PreparedRoute>,
        ),
        &'static str,
    > {
        let mut cmd = Command::new(worker_path);
        let route = vibe_quic_core::controller_route::ControllerRoute::current()
            .and_then(|value| serde_json::to_string(&value).map_err(|e| e.to_string()));
        let snapshot = route.map_err(|_| crate::ui_language::review_network())?;
        // If a caller cancels during spawn_blocking, its returned Child is
        // dropped without ever reaching our monitor.
        cmd.kill_on_drop(true);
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
        let prepared = self
            .peers
            .take(&req.pinned_server_ed25519_hex, &req.target_endpoint);
        if let Some(hint) = prepared.as_ref().and_then(|item| item.launch_hint()) {
            cmd.env(hint_env, hint);
        }
        if dry_run_handshake {
            cmd.arg("--dry-run-handshake").arg("--frames").arg("2");
        } else if self.session_control {
            cmd.arg("--session-control");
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
        let options = profiles
            .as_ref()
            .and_then(|p| p.get(&req.pinned_server_ed25519_hex));
        if let Some(settings) = options {
            settings.apply(req);
        }
        let payload_bytes = serde_json::to_vec(&WorkerInput {
            request: req,
            controller: options,
            theme: profiles.as_ref().map(|p| p.theme).unwrap_or_default(),
            download_dir: self
                .store
                .as_ref()
                .map(|s| s.download_dir())
                .unwrap_or_default(),
            default_experiments: profiles
                .as_ref()
                .map_or(0, |p| p.defaults.experiment_requests),
        })
        .map_err(|_| crate::ui_language::start_player())?;
        req.client_pkcs8_hex.zeroize();
        req.easytier_pipe_json.zeroize();
        Ok((cmd, Zeroizing::new(payload_bytes), prepared))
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
