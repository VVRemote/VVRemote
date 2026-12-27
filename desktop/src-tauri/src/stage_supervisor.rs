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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StageSupervisorStatus {
    pub phase: StageLifecyclePhase,
    pub active_worker_pid: Option<u32>,
    pub last_exit_code: i32,
    pub security_alert_banner: Option<String>,
    #[serde(default)]
    pub pairing_target: Option<crate::fleet_discovery::FleetDeviceCard>,
    pub webview_destroyed_for_zero_ram: bool,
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
        Self { store: Some(store), ..Self::default() }
    }

    pub fn status(&self) -> StageSupervisorStatus {
        self.state.lock().expect("stage supervisor mutex").status.clone()
    }

    pub fn cancel_stage_launch(&self) -> StageSupervisorStatus {
        let mut inner = self.state.lock().expect("stage supervisor mutex");
        if inner.status.phase != StageLifecyclePhase::Handshaking {
            return inner.status.clone();
        }
        if let Some(tx) = inner.cancel_tx.take() {
            let _ = tx.send(true);
        }
        inner.active_generation = None;
        inner.status.active_worker_pid = None;
        inner.status.phase = StageLifecyclePhase::Idle;
        inner.status.security_alert_banner = None;
        inner.status.pairing_target = None;
        inner.status.webview_destroyed_for_zero_ram = false;
        inner.status.clone()
    }

    pub fn clear_security_banner(&self) {
        let mut inner = self.state.lock().expect("stage supervisor mutex");
        inner.status.security_alert_banner = None;
        inner.status.pairing_target = None;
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
        mut on_stage_ready_close_webview: FReady,
    ) -> StageSupervisorStatus
    where
        FReady: FnMut(),
    {
        {
            let mut inner = self.state.lock().expect("stage mutex");
            if inner.is_session_active() {
                req.client_pkcs8_hex.zeroize();
                req.easytier_pipe_json.zeroize();
                return inner.status.clone();
            }
            inner.status.pairing_target = None;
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
            if inner.is_session_active() {
                return inner.status.clone();
            }
            inner.status.phase = StageLifecyclePhase::SelfLoopbackBlocked;
            inner.status.last_exit_code = VSP_CONNECT_ERR_SELF_LOOPBACK;
            inner.status.webview_destroyed_for_zero_ram = false;
            inner.status.security_alert_banner = Some(
                crate::ui_language::own_address().into(),
            );
            return inner.status.clone();
        }

        // Reject stale shortcuts before they can use a suspended identity.
        let key = req.pinned_server_ed25519_hex.to_ascii_lowercase();
        let approval = self.store.as_ref().map_or(0, |store| store.pairing_revision(&key));
        let blocked = self.store.as_ref().is_some_and(|store| store.requires_pairing(&key));
        if blocked || !req.target_supports_vsp1 || key.len() != 64 {
            req.client_pkcs8_hex.zeroize();
            req.easytier_pipe_json.zeroize();
            let mut inner = self.state.lock().expect("stage mutex");
            if inner.is_session_active() {
                return inner.status.clone();
            }
            inner.status.phase = StageLifecyclePhase::SecurityPinRejected;
            if blocked {
                inner.status.pairing_target = self.store.as_ref().and_then(|store| store.saved_hosts()
                    .into_iter().find(|card| card.ed25519_pubkey_hex.eq_ignore_ascii_case(&key)));
            }
            inner.status.last_exit_code = VSP_CONNECT_ERR_SECURITY_PIN_REJECTED;
            inner.status.webview_destroyed_for_zero_ram = false;
            inner.status.security_alert_banner = Some(
                crate::ui_language::enter_pairing_code().into(),
            );
            return inner.status.clone();
        }

        let (generation, mut cancel_rx) = {
            let mut inner = self.state.lock().expect("stage mutex");
            if inner.is_session_active() {
                req.client_pkcs8_hex.zeroize();
                req.easytier_pipe_json.zeroize();
                return inner.status.clone();
            }
            inner.session_generation = inner.session_generation.wrapping_add(1);
            let generation = inner.session_generation;
            let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
            inner.active_generation = Some(generation);
            inner.cancel_tx = Some(cancel_tx);
            inner.status.phase = StageLifecyclePhase::Handshaking;
            inner.status.security_alert_banner = None;
            inner.status.pairing_target = None;
            inner.status.webview_destroyed_for_zero_ram = false;
            (generation, cancel_rx)
        };

        let worker_override = self.worker_bin_override.clone();
        let Ok(Some(worker_path)) = tokio::task::spawn_blocking(move ||
            Self::find_worker(worker_override.as_ref())
        ).await else {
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
                inner.status.security_alert_banner = Some(
                    crate::ui_language::missing_player().into(),
                );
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
        if let Some(settings) = options { settings.apply(&mut req); }
        let mut payload_bytes = serde_json::to_vec(&WorkerInput {
            request: &req, controller: options,
            theme: profiles.as_ref().map(|p| p.theme).unwrap_or_default(),
            download_dir: self.store.as_ref().map(|s| s.download_dir()).unwrap_or_default(),
            default_experiments: profiles.as_ref().map_or(0, |p| p.defaults.experiment_requests),
        }).unwrap_or_default();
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
                    if (event == Some("STAGE_READY") || (saw_stage_ready && event == Some("CAPABILITIES")))
                        && let Some(store) = &self.store
                        && let Some(bits) = ev["experimentCapabilities"].as_u64().and_then(|v| u8::try_from(v).ok())
                    {
                        let key = req.pinned_server_ed25519_hex.clone();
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
                            let accepted = {
                                let mut inner = self.state.lock().expect("stage mutex");
                                if inner.active_generation == Some(generation) && !*cancel_rx.borrow() {
                                    inner.cancel_tx = None;
                                    inner.status.phase = StageLifecyclePhase::StreamingZeroWebview;
                                    inner.status.webview_destroyed_for_zero_ram = true;
                                    true
                                } else {
                                    false
                                }
                            };
                            if accepted {
                                saw_stage_ready = true;
                                on_stage_ready_close_webview();
                            } else {
                                cancelled = true;
                                break;
                            }
                        }
                        Some("CONTROLLER_SETTINGS") if saw_stage_ready => {
                            if let Some(store) = &self.store {
                                let key = req.pinned_server_ed25519_hex.clone();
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

        if cancelled || (!saw_stage_ready && *cancel_rx.borrow()) {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return self.status();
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
            let key = req.pinned_server_ed25519_hex;
            store.write(move |s| s.suspend_pairing(&key, approval)).await.unwrap_or_default()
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

        match final_code {
            0 => {
                inner.status.phase = StageLifecyclePhase::ExitedCleanly;
                inner.status.security_alert_banner = None;
            }
            VSP_CONNECT_ERR_SECURITY_PIN_REJECTED => {
                inner.status.phase = StageLifecyclePhase::SecurityPinRejected;
                inner.status.security_alert_banner = Some(
                    crate::ui_language::key_mismatch().into(),
                );
            }
            VSP_CONNECT_ERR_SELF_LOOPBACK => {
                inner.status.phase = StageLifecyclePhase::SelfLoopbackBlocked;
                inner.status.security_alert_banner = Some(
                    crate::ui_language::self_connection().into(),
                );
            }
            VSP_ERR_PRIVACY_UNAVAILABLE => {
                inner.status.phase = StageLifecyclePhase::Failed;
                inner.status.security_alert_banner = Some(
                    crate::ui_language::privacy_unsupported().into(),
                );
            }
            VSP_ERR_HOST_DISCONNECTED => {
                inner.status.phase = StageLifecyclePhase::ExitedCleanly;
                inner.status.security_alert_banner = Some(crate::ui_language::closed_by_host().into());
            }
            VSP_ERR_CONNECTION_TIMED_OUT => {
                inner.status.phase = StageLifecyclePhase::Failed;
                inner.status.security_alert_banner = Some(
                    crate::ui_language::reconnect_timeout().into(),
                );
            }
            _ => {
                inner.status.phase = StageLifecyclePhase::Failed;
                inner.status.security_alert_banner = Some(crate::ui_language::player_exit().into());
            }
        }
        inner.status.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    fn sample_request(pin: &str) -> StageLaunchRequest {
        StageLaunchRequest {
            target_endpoint: "192.168.1.88:47999".into(),
            client_ed25519_pubkey_hex: "1".repeat(64),
            client_pkcs8_hex: "secret_key_material".into(),
            pinned_server_ed25519_hex: pin.into(),
            app_id: 1,
            width: 1920,
            height: 1080,
            fps_x100: 6000,
            target_max_bitrate_kbps: 20000,
            display_index: 0,
            enable_hdr10: false,
            enable_duplex_mic: false,
            target_supports_vsp1: true,
            easytier_pipe_json: "secret_mesh_pipe".into(),
        }
    }

    #[cfg(unix)]
    fn write_mock_worker_script(name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!(
            "vvremote-stage-sup-{}-{}",
            std::process::id(),
            name
        ));
        let _ = std::fs::create_dir_all(&dir);
        let script = dir.join("vv-stage-worker");
        // Pad > 1024 bytes so StageSupervisor::find_worker accepts it as a real binary.
        let padding = "# ".to_string() + &"x".repeat(1100);
        let content = format!("#!/bin/sh\n{padding}\n{body}\n");
        std::fs::write(&script, content).expect("write mock worker script");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("chmod mock worker");
        script
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn single_flight_rejects_concurrent_launch_without_spawning_second_worker() {
        let count_file = std::env::temp_dir().join(format!(
            "vvremote-spawn-count-{}.log",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&count_file);
        let script = write_mock_worker_script(
            "single-flight",
            &format!(
                "echo spawn >> \"{}\"\n\
                 cat >/dev/null\n\
                 echo '{{\"event\":\"STAGE_READY\"}}'\n\
                 sleep 0.35\n\
                 exit 0",
                count_file.display()
            ),
        );
        let sup = Arc::new(StageSupervisor::new(Some(script.clone())));
        let host_fp = "a".repeat(64);
        let remote_fp = "b".repeat(64);
        let ready_calls = Arc::new(AtomicUsize::new(0));

        let sup1 = sup.clone();
        let ready1 = ready_calls.clone();
        let fp1 = host_fp.clone();
        let req1 = sample_request(&remote_fp);
        let first = tokio::spawn(async move {
            sup1.launch_stage_session(req1, &fp1, false, move || {
                ready1.fetch_add(1, Ordering::SeqCst);
            })
            .await
        });

        // Wait until first worker is active and streaming.
        let mut active_pid = None;
        for _ in 0..50 {
            let st = sup.status();
            if st.phase == StageLifecyclePhase::StreamingZeroWebview && st.active_worker_pid.is_some() {
                active_pid = st.active_worker_pid;
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        let pid1 = active_pid.expect("first worker should reach StreamingZeroWebview with PID");

        // Second concurrent launch must be rejected without spawning or reopening lobby.
        let second_ready = Arc::new(AtomicUsize::new(0));
        let second_ready_c = second_ready.clone();
        let second = sup
            .launch_stage_session(sample_request(&remote_fp), &host_fp, false, move || {
                second_ready_c.fetch_add(1, Ordering::SeqCst);
            })
            .await;
        assert_eq!(second.phase, StageLifecyclePhase::StreamingZeroWebview);
        assert_eq!(second.active_worker_pid, Some(pid1));
        assert!(!second.should_reopen_lobby_webview());
        assert_eq!(second_ready.load(Ordering::SeqCst), 0);

        let first_outcome = first.await.expect("first launch task");
        assert_eq!(first_outcome.phase, StageLifecyclePhase::ExitedCleanly);
        assert_eq!(first_outcome.active_worker_pid, None);
        assert!(first_outcome.should_reopen_lobby_webview());
        assert_eq!(ready_calls.load(Ordering::SeqCst), 1);

        let spawns = std::fs::read_to_string(&count_file).unwrap_or_default();
        assert_eq!(spawns.lines().count(), 1, "only one worker process must spawn");
        let _ = std::fs::remove_file(&count_file);
        let _ = std::fs::remove_dir_all(script.parent().unwrap());
    }

    #[test]
    fn stale_worker_exit_never_clears_active_pid_or_status() {
        let sup = StageSupervisor::default();
        {
            let mut inner = sup.state.lock().expect("stage mutex");
            inner.session_generation = 2;
            inner.active_generation = Some(2);
            inner.status.phase = StageLifecyclePhase::StreamingZeroWebview;
            inner.status.active_worker_pid = Some(2222);
            inner.status.webview_destroyed_for_zero_ram = true;
        }

        // Stale generation exit must be ignored.
        let after_stale_gen = sup.finish_worker_exit(1, Some(1111), -1, false, None);
        assert_eq!(after_stale_gen.phase, StageLifecyclePhase::StreamingZeroWebview);
        assert_eq!(after_stale_gen.active_worker_pid, Some(2222));
        assert!(after_stale_gen.security_alert_banner.is_none());
        assert!(!after_stale_gen.should_reopen_lobby_webview());

        // Matching generation but mismatched PID must also be ignored.
        let after_wrong_pid = sup.finish_worker_exit(2, Some(9999), -1, false, None);
        assert_eq!(after_wrong_pid.phase, StageLifecyclePhase::StreamingZeroWebview);
        assert_eq!(after_wrong_pid.active_worker_pid, Some(2222));

        // Matching generation + PID updates cleanly and uses plain-language alert without raw code.
        let after_match = sup.finish_worker_exit(2, Some(2222), 42, true, None);
        assert_eq!(after_match.phase, StageLifecyclePhase::Failed);
        assert_eq!(after_match.active_worker_pid, None);
        assert_eq!(after_match.last_exit_code, 42);
        assert!(after_match.should_reopen_lobby_webview());
        let banner = after_match.security_alert_banner.expect("plain-language banner");
        assert!(!banner.contains("42"), "banner must not expose raw exit code: {banner}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancel_stage_launch_during_handshake_kills_worker_and_resets_idle() {
        let script = write_mock_worker_script(
            "cancel-handshake",
            "cat >/dev/null\nsleep 10\nexit 1",
        );
        let sup = Arc::new(StageSupervisor::new(Some(script.clone())));
        let host_fp = "a".repeat(64);
        let remote_fp = "c".repeat(64);
        let ready_calls = Arc::new(AtomicUsize::new(0));

        let sup_task = sup.clone();
        let ready_c = ready_calls.clone();
        let fp_c = host_fp.clone();
        let launch_handle = tokio::spawn(async move {
            sup_task
                .launch_stage_session(sample_request(&remote_fp), &fp_c, false, move || {
                    ready_c.fetch_add(1, Ordering::SeqCst);
                })
                .await
        });

        let mut spawned_pid = None;
        for _ in 0..50 {
            let st = sup.status();
            if st.phase == StageLifecyclePhase::Handshaking && st.active_worker_pid.is_some() {
                spawned_pid = st.active_worker_pid;
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert!(spawned_pid.is_some(), "worker should spawn during handshake");

        let cancelled = sup.cancel_stage_launch();
        assert_eq!(cancelled.phase, StageLifecyclePhase::Idle);
        assert_eq!(cancelled.active_worker_pid, None);
        assert!(cancelled.security_alert_banner.is_none());

        let outcome = tokio::time::timeout(Duration::from_secs(3), launch_handle)
            .await
            .expect("cancelled launch should terminate quickly")
            .expect("join launch task");
        assert_eq!(outcome.phase, StageLifecyclePhase::Idle);
        assert_eq!(outcome.active_worker_pid, None);
        assert!(outcome.security_alert_banner.is_none());
        assert_eq!(ready_calls.load(Ordering::SeqCst), 0);

        let _ = std::fs::remove_dir_all(script.parent().unwrap());
    }
}
