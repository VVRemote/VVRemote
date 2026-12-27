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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pStartupDiagnostic {
    pub outcome: u32,
    pub race_us: u32,
    #[serde(default)]
    pub stun_us: Option<u32>,
    #[serde(default)]
    pub mapped_rpc_us: Option<u32>,
    #[serde(default)]
    pub mapping_source: Option<u32>,
    #[serde(default)]
    pub remote_candidates: Option<u32>,
    #[serde(default)]
    pub handshake_us: Option<u32>,
    #[serde(default)]
    pub strict_p2p_only: bool,
    #[serde(default)]
    pub connect_error_kind: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageProgressInfo {
    pub phase: String,
    pub elapsed_ms: u64,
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
        }
    }
}

fn parse_stage_progress_event(ev: &Value) -> Option<StageProgressInfo> {
    let phase = ev.get("phase").and_then(Value::as_str)?.trim();
    if phase.is_empty() {
        return None;
    }
    let elapsed_ms = ev.get("elapsed_ms").and_then(Value::as_u64).unwrap_or(0);
    Some(StageProgressInfo {
        phase: phase.to_string(),
        elapsed_ms,
    })
}

fn parse_stage_abort_event(ev: &Value) -> (Option<i32>, Option<String>, Option<P2pStartupDiagnostic>) {
    let code = ev.get("code").and_then(Value::as_i64).map(|c| c as i32);
    let reason = ev
        .get("reason")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(String::from);
    let p2p_startup = ev
        .get("p2p_startup")
        .and_then(|v| serde_json::from_value::<P2pStartupDiagnostic>(v.clone()).ok());
    (code, reason, p2p_startup)
}

fn resolve_p2p_failure_banner(
    abort_reason: Option<&str>,
    p2p_startup: Option<&P2pStartupDiagnostic>,
) -> Option<String> {
    match abort_reason {
        Some("p2p_udp_blocked") => return Some(crate::ui_language::p2p_udp_blocked().into()),
        Some("p2p_direct_only_failed") => {
            return Some(crate::ui_language::p2p_direct_only_failed().into());
        }
        Some("p2p_nat_traversal_failed") => {
            return Some(crate::ui_language::p2p_nat_traversal_failed().into());
        }
        _ => {}
    }
    let diag = p2p_startup?;
    if diag.outcome == 5 {
        if diag.mapping_source == Some(0) {
            return Some(crate::ui_language::p2p_udp_blocked().into());
        }
        if diag.strict_p2p_only {
            return Some(crate::ui_language::p2p_direct_only_failed().into());
        }
        return Some(crate::ui_language::p2p_nat_traversal_failed().into());
    }
    if diag.mapping_source == Some(0) && diag.stun_us.is_some() {
        return Some(crate::ui_language::p2p_udp_blocked().into());
    }
    None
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

pub struct StageSupervisor {
    pub peers: std::sync::Arc<crate::peer_cache::PeerCache>,
    worker_bin_override: Option<PathBuf>,
    store: Option<std::sync::Arc<crate::local_store::LocalDesktopStore>>,
    state: Mutex<StageSupervisorStatus>,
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
            state: Mutex::new(StageSupervisorStatus::default()),
        }
    }

    pub fn with_store(store: std::sync::Arc<crate::local_store::LocalDesktopStore>) -> Self {
        Self { store: Some(store), ..Self::default() }
    }

    pub fn status(&self) -> StageSupervisorStatus {
        self.state.lock().expect("stage supervisor mutex").clone()
    }

    pub fn clear_security_banner(&self) {
        let mut st = self.state.lock().expect("stage supervisor mutex");
        st.security_alert_banner = None;
        st.pairing_target = None;
        st.progress = None;
        st.abort_reason = None;
        st.p2p_startup = None;
        if matches!(
            st.phase,
            StageLifecyclePhase::SecurityPinRejected
                | StageLifecyclePhase::SelfLoopbackBlocked
                | StageLifecyclePhase::Failed
        ) {
            st.phase = StageLifecyclePhase::Idle;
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
        self.state.lock().expect("stage mutex").pairing_target = None;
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
            let mut st = self.state.lock().expect("stage mutex");
            st.phase = StageLifecyclePhase::SelfLoopbackBlocked;
            st.last_exit_code = VSP_CONNECT_ERR_SELF_LOOPBACK;
            st.webview_destroyed_for_zero_ram = false;
            st.security_alert_banner = Some(
                crate::ui_language::own_address().into(),
            );
            return st.clone();
        }

        // Reject stale shortcuts before they can use a suspended identity.
        let key = req.pinned_server_ed25519_hex.to_ascii_lowercase();
        let approval = self.store.as_ref().map_or(0, |store| store.pairing_revision(&key));
        let blocked = self.store.as_ref().is_some_and(|store| store.requires_pairing(&key));
        if blocked || !req.target_supports_vsp1 || key.len() != 64 {
            req.client_pkcs8_hex.zeroize();
            req.easytier_pipe_json.zeroize();
            let mut st = self.state.lock().expect("stage mutex");
            st.phase = StageLifecyclePhase::SecurityPinRejected;
            if blocked {
                st.pairing_target = self.store.as_ref().and_then(|store| store.saved_hosts()
                    .into_iter().find(|card| card.ed25519_pubkey_hex.eq_ignore_ascii_case(&key)));
            }
            st.last_exit_code = VSP_CONNECT_ERR_SECURITY_PIN_REJECTED;
            st.webview_destroyed_for_zero_ram = false;
            st.security_alert_banner = Some(
                crate::ui_language::enter_pairing_code().into(),
            );
            return st.clone();
        }

        {
            let mut st = self.state.lock().expect("stage mutex");
            st.phase = StageLifecyclePhase::Handshaking;
            st.security_alert_banner = None;
            st.progress = None;
            st.abort_reason = None;
            st.p2p_startup = None;
        }

        let worker_override = self.worker_bin_override.clone();
        let Ok(Some(worker_path)) = tokio::task::spawn_blocking(move ||
            Self::find_worker(worker_override.as_ref())
        ).await else {
            let mut serialized = serde_json::to_string(&req).unwrap_or_default();
            serialized.zeroize();
            req.client_pkcs8_hex.zeroize();
            req.easytier_pipe_json.zeroize();
            let mut st = self.state.lock().expect("stage mutex");
            if dry_run_handshake {
                on_stage_ready_close_webview();
                st.phase = StageLifecyclePhase::ExitedCleanly;
                st.last_exit_code = 0;
                st.webview_destroyed_for_zero_ram = true;
            } else {
                st.phase = StageLifecyclePhase::Failed;
                st.last_exit_code = VIBE_ERR_EINVAL;
                st.webview_destroyed_for_zero_ram = false;
                st.security_alert_banner = Some(
                    crate::ui_language::missing_player().into(),
                );
            }
            return st.clone();
        };

        self.spawn_worker_process(&worker_path, req, approval, dry_run_handshake, on_stage_ready_close_webview)
            .await
    }

    async fn spawn_worker_process<FReady>(
        &self,
        worker_path: &Path,
        mut req: StageLaunchRequest,
        approval: u64,
        dry_run_handshake: bool,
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
            let mut st = self.state.lock().expect("stage mutex");
            st.phase = StageLifecyclePhase::Failed;
            st.last_exit_code = VIBE_ERR_EINVAL;
            st.security_alert_banner = Some(crate::ui_language::review_network().into());
            return st.clone();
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
            let mut st = self.state.lock().expect("stage mutex");
            st.phase = StageLifecyclePhase::Failed;
            st.last_exit_code = VIBE_ERR_EINVAL;
            st.security_alert_banner = Some(crate::ui_language::start_player().into());
            return st.clone();
        };

        let pid = child.id();
        {
            let mut st = self.state.lock().expect("stage mutex");
            st.active_worker_pid = pid;
        }

        // Write one-shot launch block to anonymous pipe and zeroize buffer immediately (`§4.2`).
        // The child cannot dial until it reads this block. Release the probed
        // UDP port as late as possible so the child can claim it for QUIC.
        drop(prepared);
        if let Some(mut child_stdin) = child.stdin.take() {
            let _ = child_stdin.write_all(&payload_bytes).await;
            let _ = child_stdin.shutdown().await;
        }
        payload_bytes.zeroize();

        let mut structured_abort_code: Option<i32> = None;
        let mut structured_abort_reason: Option<String> = None;
        let mut structured_p2p_startup: Option<P2pStartupDiagnostic> = None;
        let mut saw_stage_ready = false;

        if let Some(child_stdout) = child.stdout.take() {
            let mut lines = BufReader::new(child_stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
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
                        Some("STAGE_PROGRESS") if !saw_stage_ready => {
                            if let Some(progress) = parse_stage_progress_event(&ev) {
                                let mut st = self.state.lock().expect("stage mutex");
                                st.progress = Some(progress);
                            }
                        }
                        Some("STAGE_READY") => {
                            saw_stage_ready = true;
                            on_stage_ready_close_webview();
                            let mut st = self.state.lock().expect("stage mutex");
                            st.phase = StageLifecyclePhase::StreamingZeroWebview;
                            st.progress = None;
                            st.webview_destroyed_for_zero_ram = true;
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
                            let (code, reason, diag) = parse_stage_abort_event(&ev);
                            structured_abort_code = code;
                            structured_abort_reason = reason;
                            structured_p2p_startup = diag;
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
            let key = req.pinned_server_ed25519_hex;
            store.write(move |s| s.suspend_pairing(&key, approval)).await.unwrap_or_default()
        } else {
            None
        };
        if pairing_target.is_some() {
            self.peers.invalidate();
        }

        let mut st = self.state.lock().expect("stage mutex");
        st.active_worker_pid = None;
        st.last_exit_code = final_code;
        st.pairing_target = pairing_target;
        st.webview_destroyed_for_zero_ram = saw_stage_ready;
        st.progress = None;
        st.abort_reason = structured_abort_reason.clone();
        st.p2p_startup = structured_p2p_startup.clone();

        match final_code {
            0 => {
                st.phase = StageLifecyclePhase::ExitedCleanly;
                st.security_alert_banner = None;
                st.abort_reason = None;
                st.p2p_startup = None;
            }
            VSP_CONNECT_ERR_SECURITY_PIN_REJECTED => {
                st.phase = StageLifecyclePhase::SecurityPinRejected;
                st.security_alert_banner = Some(
                    crate::ui_language::key_mismatch().into(),
                );
            }
            VSP_CONNECT_ERR_SELF_LOOPBACK => {
                st.phase = StageLifecyclePhase::SelfLoopbackBlocked;
                st.security_alert_banner = Some(
                    crate::ui_language::self_connection().into(),
                );
            }
            VSP_ERR_PRIVACY_UNAVAILABLE => {
                st.phase = StageLifecyclePhase::Failed;
                st.security_alert_banner = Some(
                    crate::ui_language::privacy_unsupported().into(),
                );
            }
            VSP_ERR_HOST_DISCONNECTED => {
                st.phase = StageLifecyclePhase::ExitedCleanly;
                st.security_alert_banner = Some(crate::ui_language::closed_by_host().into());
            }
            VSP_ERR_CONNECTION_TIMED_OUT => {
                st.phase = StageLifecyclePhase::Failed;
                st.security_alert_banner = Some(
                    resolve_p2p_failure_banner(
                        structured_abort_reason.as_deref(),
                        structured_p2p_startup.as_ref(),
                    )
                    .unwrap_or_else(|| crate::ui_language::reconnect_timeout().into()),
                );
            }
            _ => {
                st.phase = StageLifecyclePhase::Failed;
                st.security_alert_banner = Some(
                    resolve_p2p_failure_banner(
                        structured_abort_reason.as_deref(),
                        structured_p2p_startup.as_ref(),
                    )
                    .unwrap_or_else(|| crate::ui_language::player_exit(&final_code)),
                );
            }
        }
        st.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_stage_progress_and_p2p_abort_events() {
        let progress = parse_stage_progress_event(&json!({
            "event": "STAGE_PROGRESS",
            "phase": "mesh_route_discovery",
            "elapsed_ms": 240
        }))
        .expect("progress parsed");
        assert_eq!(progress.phase, "mesh_route_discovery");
        assert_eq!(progress.elapsed_ms, 240);

        let (code, reason, diag) = parse_stage_abort_event(&json!({
            "event": "STAGE_ABORT",
            "code": -22,
            "reason": "p2p_direct_only_failed",
            "p2p_startup": {
                "outcome": 5,
                "race_us": 1450000,
                "stun_us": 28000,
                "mapping_source": 2,
                "remote_candidates": 1,
                "strict_p2p_only": true
            }
        }));
        assert_eq!(code, Some(-22));
        assert_eq!(reason.as_deref(), Some("p2p_direct_only_failed"));
        let diag = diag.expect("p2p_startup parsed");
        assert_eq!(diag.outcome, 5);
        assert!(diag.strict_p2p_only);
        assert_eq!(
            resolve_p2p_failure_banner(reason.as_deref(), Some(&diag)).as_deref(),
            Some(crate::ui_language::p2p_direct_only_failed())
        );
    }

    #[test]
    fn maps_udp_blocked_and_falls_back_when_p2p_startup_absent() {
        let (_, udp_reason, udp_diag) = parse_stage_abort_event(&json!({
            "event": "STAGE_ABORT",
            "code": -408,
            "reason": "p2p_udp_blocked",
            "p2p_startup": {
                "outcome": 5,
                "race_us": 1450000,
                "stun_us": 400000,
                "mapping_source": 0,
                "strict_p2p_only": true
            }
        }));
        assert_eq!(
            resolve_p2p_failure_banner(udp_reason.as_deref(), udp_diag.as_ref()).as_deref(),
            Some(crate::ui_language::p2p_udp_blocked())
        );

        let (legacy_code, legacy_reason, legacy_diag) = parse_stage_abort_event(&json!({
            "event": "STAGE_ABORT",
            "code": -22,
            "reason": "connect_failed"
        }));
        assert_eq!(legacy_code, Some(-22));
        assert_eq!(legacy_reason.as_deref(), Some("connect_failed"));
        assert!(legacy_diag.is_none());
        assert!(resolve_p2p_failure_banner(legacy_reason.as_deref(), legacy_diag.as_ref()).is_none());
    }
}
