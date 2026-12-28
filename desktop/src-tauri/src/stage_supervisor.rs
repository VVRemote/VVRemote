//! Native stage worker supervisor (`StageSup`, `unified-desktop-ui-fusion-architecture.md` §4.2):
//! - Spawns `vv-stage-worker` via `tokio::process::Command` with a one-shot anonymous `stdin` pipe;
//! - Serializes the launch block, writes it once, and immediately wipes memory via `zeroize::Zeroize`;
//! - Closes `L1` WebView (`0 MB` browser RAM) as soon as `{"event":"STAGE_READY"}` arrives on `stdout`;
//! - Reopens `L1` workbench in `< 80 ms` on exit code `0`, or surfaces targeted security alerts on
//!   `-403` (`VSP_CONNECT_ERR_SECURITY_PIN_REJECTED`) and `-409` (`VSP_CONNECT_ERR_SELF_LOOPBACK`);
//! - Parses `--connect <endpoint>` CLI shortcuts to launch `vv-stage-worker` directly without ever
//!   instantiating a WebView!

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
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
}

impl StageSupervisorStatus {
    pub fn should_reopen_lobby_webview(&self) -> bool {
        self.active_worker_pid.is_none()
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

#[derive(Default)]
struct StageSupervisorInner {
    status: StageSupervisorStatus,
    session_generation: u64,
    active_generation: Option<u64>,
    cancel_tx: Option<tokio::sync::watch::Sender<bool>>,
}

impl StageSupervisorInner {
    fn is_session_active(&self) -> bool {
        matches!(
            self.status.phase,
            StageLifecyclePhase::Handshaking | StageLifecyclePhase::StreamingZeroWebview
        ) || self.status.active_worker_pid.is_some()
    }
}

pub(crate) struct LaunchSlot {
    generation: u64,
    cancel_rx: tokio::sync::watch::Receiver<bool>,
}

pub struct StageSupervisor {
    pub peers: std::sync::Arc<crate::peer_cache::PeerCache>,
    worker_bin_override: Option<PathBuf>,
    store: Option<std::sync::Arc<crate::local_store::LocalDesktopStore>>,
    state: Mutex<StageSupervisorInner>,
}

impl Default for StageSupervisor {
    fn default() -> Self {
        Self::new(None)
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

    pub fn with_store(store: std::sync::Arc<crate::local_store::LocalDesktopStore>) -> Self {
        Self {
            store: Some(store),
            ..Self::default()
        }
    }

    pub fn status(&self) -> StageSupervisorStatus {
        self.state
            .lock()
            .expect("stage supervisor mutex")
            .status
            .clone()
    }

    // Reserve before the first asynchronous IPC query so cancellation during
    // host discovery also applies to this launch.
    #[allow(clippy::result_large_err)]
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
        inner.status = StageSupervisorStatus {
            phase: StageLifecyclePhase::Handshaking,
            ..Default::default()
        };
        Ok(LaunchSlot {
            generation,
            cancel_rx,
        })
    }

    pub fn cancel_stage_launch(&self) -> StageSupervisorStatus {
        let mut inner = self.state.lock().expect("stage supervisor mutex");
        if inner.status.phase == StageLifecyclePhase::Handshaking
            && let Some(tx) = inner.cancel_tx.take()
        {
            let _ = tx.send(true);
            inner.active_generation = None;
            inner.status = StageSupervisorStatus::default();
        }
        inner.status.clone()
    }

    pub fn clear_security_banner(&self) {
        let mut inner = self.state.lock().expect("stage supervisor mutex");
        inner.status.security_alert_banner = None;
        inner.status.pairing_target = None;
        inner.status.progress = None;
        inner.status.abort_reason = None;
        inner.status.p2p_startup = None;
        inner.status.retry_target = None;
        if matches!(
            inner.status.phase,
            StageLifecyclePhase::SecurityPinRejected
                | StageLifecyclePhase::SelfLoopbackBlocked
                | StageLifecyclePhase::Failed
        ) {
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
        if let Some(p) = worker_override
            && is_real_bin(p)
        {
            return Some(p.clone());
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

    /// Validates preflight security locks (`-409` self-loopback & `-403` pin requirement) and spawns
    /// `vv-stage-worker` via a one-shot anonymous pipe, invoking callbacks on `STAGE_READY` and exit.
    pub async fn launch_stage_session<FReady>(
        &self,
        mut req: StageLaunchRequest,
        local_host_ed25519_hex: &str,
        dry_run_handshake: bool,
        on_stage_ready_close_webview: FReady,
    ) -> StageSupervisorStatus
    where
        FReady: FnMut(),
    {
        let slot = match self.reserve_launch() {
            Ok(slot) => slot,
            Err(status) => {
                req.client_pkcs8_hex.zeroize();
                req.easytier_pipe_json.zeroize();
                return status;
            }
        };
        self.launch_reserved(
            slot,
            req,
            local_host_ed25519_hex,
            dry_run_handshake,
            on_stage_ready_close_webview,
        )
        .await
    }

    pub(crate) async fn launch_reserved<FReady>(
        &self,
        slot: LaunchSlot,
        mut req: StageLaunchRequest,
        local_host_ed25519_hex: &str,
        dry_run_handshake: bool,
        mut on_stage_ready_close_webview: FReady,
    ) -> StageSupervisorStatus
    where
        FReady: FnMut(),
    {
        let LaunchSlot {
            generation,
            mut cancel_rx,
        } = slot;
        if *cancel_rx.borrow() {
            req.client_pkcs8_hex.zeroize();
            req.easytier_pipe_json.zeroize();
            return self.status();
        }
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
            if inner.active_generation != Some(generation) {
                return inner.status.clone();
            }
            inner.active_generation = None;
            inner.cancel_tx = None;
            inner.status.phase = StageLifecyclePhase::SelfLoopbackBlocked;
            inner.status.last_exit_code = VSP_CONNECT_ERR_SELF_LOOPBACK;
            inner.status.webview_destroyed_for_zero_ram = false;
            inner.status.security_alert_banner = Some(crate::ui_language::own_address().into());
            return inner.status.clone();
        }

        // Reject stale shortcuts before they can use a suspended identity.
        let key = req.pinned_server_ed25519_hex.to_ascii_lowercase();
        let approval = self
            .store
            .as_ref()
            .map_or(0, |store| store.pairing_revision(&key));
        let blocked = self
            .store
            .as_ref()
            .is_some_and(|store| store.requires_pairing(&key));
        if blocked || !req.target_supports_vsp1 || key.len() != 64 {
            req.client_pkcs8_hex.zeroize();
            req.easytier_pipe_json.zeroize();
            let mut inner = self.state.lock().expect("stage mutex");
            if inner.active_generation != Some(generation) {
                return inner.status.clone();
            }
            inner.active_generation = None;
            inner.cancel_tx = None;
            inner.status.phase = StageLifecyclePhase::SecurityPinRejected;
            if blocked {
                inner.status.pairing_target = self.store.as_ref().and_then(|store| {
                    store
                        .saved_hosts()
                        .into_iter()
                        .find(|card| card.ed25519_pubkey_hex.eq_ignore_ascii_case(&key))
                });
            }
            inner.status.last_exit_code = VSP_CONNECT_ERR_SECURITY_PIN_REJECTED;
            inner.status.webview_destroyed_for_zero_ram = false;
            inner.status.security_alert_banner =
                Some(crate::ui_language::enter_pairing_code().into());
            return inner.status.clone();
        }

        {
            let mut inner = self.state.lock().expect("stage mutex");
            if inner.active_generation != Some(generation) {
                req.client_pkcs8_hex.zeroize();
                req.easytier_pipe_json.zeroize();
                return inner.status.clone();
            }
            inner.status.retry_target = Some((key, req.app_id));
        }

        let worker_override = self.worker_bin_override.clone();
        let Ok(Some(worker_path)) =
            tokio::task::spawn_blocking(move || Self::find_worker(worker_override.as_ref())).await
        else {
            let mut serialized = serde_json::to_string(&req).unwrap_or_default();
            serialized.zeroize();
            req.client_pkcs8_hex.zeroize();
            req.easytier_pipe_json.zeroize();
            let mut inner = self.state.lock().expect("stage mutex");
            if inner.active_generation != Some(generation) || *cancel_rx.borrow() {
                return inner.status.clone();
            }
            inner.active_generation = None;
            inner.cancel_tx = None;
            inner.status.active_worker_pid = None;
            if dry_run_handshake {
                on_stage_ready_close_webview();
                inner.status.phase = StageLifecyclePhase::ExitedCleanly;
                inner.status.last_exit_code = 0;
                inner.status.webview_destroyed_for_zero_ram = true;
            } else {
                inner.status.phase = StageLifecyclePhase::Failed;
                inner.status.last_exit_code = VIBE_ERR_EINVAL;
                inner.status.webview_destroyed_for_zero_ram = false;
                inner.status.security_alert_banner =
                    Some(crate::ui_language::missing_player().into());
            }
            return inner.status.clone();
        };

        if *cancel_rx.borrow() {
            req.client_pkcs8_hex.zeroize();
            req.easytier_pipe_json.zeroize();
            return self.status();
        }

        self.spawn_worker_process(
            &worker_path,
            req,
            approval,
            dry_run_handshake,
            generation,
            &mut cancel_rx,
            on_stage_ready_close_webview,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn spawn_worker_process<FReady>(
        &self,
        worker_path: &Path,
        mut req: StageLaunchRequest,
        approval: u64,
        dry_run_handshake: bool,
        generation: u64,
        cancel_rx: &mut tokio::sync::watch::Receiver<bool>,
        mut on_stage_ready_close_webview: FReady,
    ) -> StageSupervisorStatus
    where
        FReady: FnMut(),
    {
        let mut cmd = Command::new(worker_path);
        let route = vibe_quic_core::controller_route::ControllerRoute::current()
            .and_then(|value| serde_json::to_string(&value).map_err(|e| e.to_string()));
        let Ok(snapshot) = route else {
            req.client_pkcs8_hex.zeroize();
            req.easytier_pipe_json.zeroize();
            let mut inner = self.state.lock().expect("stage mutex");
            if inner.active_generation != Some(generation) || *cancel_rx.borrow() {
                return inner.status.clone();
            }
            inner.active_generation = None;
            inner.cancel_tx = None;
            inner.status.active_worker_pid = None;
            inner.status.phase = StageLifecyclePhase::Failed;
            inner.status.last_exit_code = VIBE_ERR_EINVAL;
            inner.status.security_alert_banner = Some(crate::ui_language::review_network().into());
            return inner.status.clone();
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
        let prepared = self
            .peers
            .take(&req.pinned_server_ed25519_hex, &req.target_endpoint);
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
        let options = profiles
            .as_ref()
            .and_then(|p| p.get(&req.pinned_server_ed25519_hex));
        if let Some(settings) = options {
            settings.apply(&mut req);
        }
        let mut payload_bytes = serde_json::to_vec(&WorkerInput {
            request: &req,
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
        .unwrap_or_default();
        req.client_pkcs8_hex.zeroize();
        req.easytier_pipe_json.zeroize();

        let Ok(Ok(mut child)) = tokio::task::spawn_blocking(move || cmd.spawn()).await else {
            payload_bytes.zeroize();
            let mut inner = self.state.lock().expect("stage mutex");
            if inner.active_generation != Some(generation) || *cancel_rx.borrow() {
                return inner.status.clone();
            }
            inner.active_generation = None;
            inner.cancel_tx = None;
            inner.status.active_worker_pid = None;
            inner.status.phase = StageLifecyclePhase::Failed;
            inner.status.last_exit_code = VIBE_ERR_EINVAL;
            inner.status.security_alert_banner = Some(crate::ui_language::start_player().into());
            return inner.status.clone();
        };

        let pid = child.id();
        let still_active = {
            let mut inner = self.state.lock().expect("stage mutex");
            if inner.active_generation == Some(generation) && !*cancel_rx.borrow() {
                inner.status.active_worker_pid = pid;
                true
            } else {
                false
            }
        };
        if !still_active {
            payload_bytes.zeroize();
            drop(prepared);
            let _ = child.kill().await;
            let _ = child.wait().await;
            return self.status();
        }

        // Write one-shot launch block to anonymous pipe and zeroize buffer immediately (`§4.2`).
        // The child cannot dial until it reads this block. Release the probed
        // UDP port as late as possible so the child can claim it for QUIC.
        drop(prepared);
        let mut cancelled = false;
        if let Some(mut child_stdin) = child.stdin.take() {
            tokio::select! {
                biased;
                changed = cancel_rx.changed() => {
                    if changed.is_ok() && *cancel_rx.borrow() {
                        cancelled = true;
                    }
                }
                _ = async {
                    let _ = child_stdin.write_all(&payload_bytes).await;
                    let _ = child_stdin.shutdown().await;
                } => {}
            }
        }
        payload_bytes.zeroize();

        if cancelled || *cancel_rx.borrow() {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return self.status();
        }

        let mut structured_abort_code: Option<i32> = None;
        let mut saw_stage_ready = false;

        if let Some(child_stdout) = child.stdout.take() {
            let mut lines = BufReader::new(child_stdout).lines();
            loop {
                let next_line = if saw_stage_ready {
                    lines.next_line().await
                } else {
                    tokio::select! {
                        biased;
                        changed = cancel_rx.changed() => {
                            if changed.is_ok() && *cancel_rx.borrow() {
                                cancelled = true;
                                break;
                            }
                            continue;
                        }
                        line = lines.next_line() => line,
                    }
                };
                let Ok(Some(line)) = next_line else {
                    break;
                };
                if let Ok(ev) = serde_json::from_str::<Value>(&line) {
                    let event = ev.get("event").and_then(Value::as_str);
                    if !saw_stage_ready && *cancel_rx.borrow() {
                        cancelled = true;
                        break;
                    }
                    if event == Some("STAGE_READY") && !saw_stage_ready {
                        {
                            let mut inner = self.state.lock().expect("stage mutex");
                            if inner.active_generation != Some(generation) || *cancel_rx.borrow() {
                                cancelled = true;
                                break;
                            }
                            inner.cancel_tx = None;
                            inner.status.phase = StageLifecyclePhase::StreamingZeroWebview;
                            inner.status.progress = None;
                            inner.status.webview_destroyed_for_zero_ram = true;
                        }
                        saw_stage_ready = true;
                        on_stage_ready_close_webview();
                    }
                    if saw_stage_ready
                        && matches!(event, Some("STAGE_READY" | "CAPABILITIES"))
                        && let Some(store) = &self.store
                        && let Some(bits) = ev["experimentCapabilities"]
                            .as_u64()
                            .and_then(|v| u8::try_from(v).ok())
                    {
                        let key = req.pinned_server_ed25519_hex.clone();
                        let _ = store
                            .write(move |s| s.remember_capabilities(&key, bits))
                            .await;
                    }
                    match event {
                        Some("APPEARANCE") if saw_stage_ready => {
                            if let Some(store) = &self.store
                                && let Ok(theme) = serde_json::from_value(ev["theme"].clone())
                            {
                                let _ = store.write(move |s| s.save_theme(theme)).await;
                            }
                        }
                        Some("STAGE_PROGRESS") if !saw_stage_ready => {
                            if let Some(progress) = parse_stage_progress_event(&ev) {
                                let mut inner = self.state.lock().expect("stage mutex");
                                if inner.active_generation == Some(generation)
                                    && !*cancel_rx.borrow()
                                {
                                    inner.status.progress = Some(progress);
                                }
                            }
                        }
                        // The locked display may prevent STAGE_READY. Accept only
                        // this fixed patch for the same still-paired launch.
                        Some("STARTUP_PRIVACY_RELEASED") if !dry_run_handshake => {
                            if let Some(store) = &self.store {
                                let key = req.pinned_server_ed25519_hex.clone();
                                let saved = store
                                    .write(move |s| {
                                        if !s.is_paired_pubkey(&key)
                                            || s.pairing_revision(&key) != approval
                                        {
                                            return Ok(());
                                        }
                                        s.update_live(
                                            &key,
                                            &serde_json::json!({
                                                "privacyScreen": false, "privacyCurtain": false
                                            }),
                                        )
                                    })
                                    .await;
                                if let Err(error) = saved.and_then(|r| r) {
                                    eprintln!("privacy settings: {error}");
                                }
                            }
                        }
                        Some("CONTROLLER_SETTINGS") if saw_stage_ready => {
                            if let Some(store) = &self.store {
                                let key = req.pinned_server_ed25519_hex.clone();
                                let saved = store
                                    .write(move |s| s.update_live(&key, &ev["changes"]))
                                    .await;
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
                            let (code, reason, diag) = parse_stage_abort_event(&ev);
                            let mut inner = self.state.lock().expect("stage mutex");
                            if inner.active_generation == Some(generation) && !*cancel_rx.borrow() {
                                structured_abort_code = code;
                                inner.status.abort_reason = reason;
                                inner.status.p2p_startup = diag;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        if cancelled || (!saw_stage_ready && *cancel_rx.borrow()) {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return self.status();
        }

        // A worker can close stdout before exiting. Cancellation must also
        // interrupt this last wait, until the ready handshake is accepted.
        let result = if saw_stage_ready {
            child.wait().await
        } else {
            tokio::select! {
                biased;
                _ = cancel_rx.changed() => {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    return self.status();
                }
                result = child.wait() => result,
            }
        };
        let os_code = result
            .ok()
            .and_then(|s| s.code())
            .unwrap_or(VIBE_ERR_EINVAL);
        {
            let mut inner = self.state.lock().expect("stage mutex");
            if inner.active_generation != Some(generation) || inner.status.active_worker_pid != pid
            {
                return inner.status.clone();
            }
            inner.cancel_tx = None;
        }
        let final_code = structured_abort_code.unwrap_or(os_code);
        let pairing_target = if structured_abort_code == Some(VSP_CONNECT_ERR_SECURITY_PIN_REJECTED)
            && let Some(store) = &self.store
        {
            let key = req.pinned_server_ed25519_hex;
            store
                .write(move |s| s.suspend_pairing(&key, approval))
                .await
                .unwrap_or_default()
        } else {
            None
        };
        if pairing_target.is_some() {
            self.peers.invalidate();
        }

        self.finish_worker_exit(generation, pid, final_code, saw_stage_ready, pairing_target)
    }

    fn finish_worker_exit(
        &self,
        generation: u64,
        pid: Option<u32>,
        final_code: i32,
        saw_stage_ready: bool,
        pairing_target: Option<crate::fleet_discovery::FleetDeviceCard>,
    ) -> StageSupervisorStatus {
        let mut inner = self.state.lock().expect("stage mutex");
        if inner.active_generation != Some(generation) || inner.status.active_worker_pid != pid {
            return inner.status.clone();
        }
        inner.active_generation = None;
        inner.cancel_tx = None;
        inner.status.active_worker_pid = None;
        inner.status.last_exit_code = final_code;
        inner.status.pairing_target = pairing_target;
        inner.status.webview_destroyed_for_zero_ram = saw_stage_ready;
        inner.status.progress = None;
        if final_code == 0 {
            inner.status.abort_reason = None;
            inner.status.p2p_startup = None;
        }

        match final_code {
            0 => {
                inner.status.phase = StageLifecyclePhase::ExitedCleanly;
                inner.status.security_alert_banner = None;
            }
            VSP_CONNECT_ERR_SECURITY_PIN_REJECTED => {
                inner.status.phase = StageLifecyclePhase::SecurityPinRejected;
                inner.status.security_alert_banner =
                    Some(crate::ui_language::key_mismatch().into());
            }
            VSP_CONNECT_ERR_SELF_LOOPBACK => {
                inner.status.phase = StageLifecyclePhase::SelfLoopbackBlocked;
                inner.status.security_alert_banner =
                    Some(crate::ui_language::self_connection().into());
            }
            VSP_ERR_PRIVACY_UNAVAILABLE => {
                inner.status.phase = StageLifecyclePhase::Failed;
                inner.status.security_alert_banner =
                    Some(crate::ui_language::privacy_unsupported().into());
            }
            VSP_ERR_APP_UNAVAILABLE | VSP_ERR_DISPLAY_UNAVAILABLE => {
                inner.status.phase = StageLifecyclePhase::Failed;
                inner.status.security_alert_banner = Some(
                    if final_code == VSP_ERR_APP_UNAVAILABLE {
                        crate::ui_language::app_unavailable()
                    } else {
                        crate::ui_language::display_unavailable()
                    }
                    .into(),
                );
            }
            VSP_ERR_HOST_DISCONNECTED => {
                inner.status.phase = StageLifecyclePhase::ExitedCleanly;
                inner.status.security_alert_banner =
                    Some(crate::ui_language::closed_by_host().into());
            }
            _ => {
                inner.status.phase = StageLifecyclePhase::Failed;
                inner.status.security_alert_banner = Some(
                    resolve_p2p_failure_banner(
                        inner.status.abort_reason.as_deref(),
                        inner.status.p2p_startup.as_ref(),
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
        if inner.status.phase != StageLifecyclePhase::Failed {
            inner.status.retry_target = None;
        }
        inner.status.clone()
    }
}

#[cfg(test)]
#[path = "stage_supervisor_tests.rs"]
mod tests;
