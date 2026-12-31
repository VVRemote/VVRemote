//! Non-TCP local IPC client (`HostRPC`, `unified-desktop-ui-fusion-architecture.md` §5.1) connecting
//! `L2` (`vv-remote`) to `L4` (`Vibepollo` Host Service):
//! - Windows: `\\.\pipe\vibepollo_local_ctrl_s<sid>`
//! - macOS / Linux: `$XDG_RUNTIME_DIR/vibepollo/ctrl.sock` (verifying owner `uid == geteuid()` and `0600` mode).
//! Zero localhost HTTP/TCP ports are ever opened or dialed.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::ssot_constants::{
    DEFAULT_EASYTIER_BOOTSTRAP_PEER, DEFAULT_EASYTIER_LISTENER_PORT, DEFAULT_VDD_DISCONNECT_GRACE_SEC,
    DEFAULT_VSP_QUIC_PORT, LOCAL_IPC_MAX_FRAME_BYTES,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostStatusSnapshot {
    pub ipc_connected: bool,
    #[serde(default)]
    pub os_family: String,
    pub host_enabled: bool,
    pub quic_running: bool,
    pub quic_bound_port: u16,
    pub host_ed25519_pubkey_hex: String,
    pub host_name: String,
    pub gateway_port_mapper_active: bool,
    pub mapped_wan_endpoint: String,
    pub client_connected: bool,
    pub active_client_name: Option<String>,
    pub active_client_transport: Option<String>,
    pub active_client_bitrate_kbps: u32,
    pub active_client_permissions: u32,
    pub input_paused: bool,
    pub privacy_curtain_active: bool,
    pub vdd_disconnect_grace_sec: u32,
    pub vdd_phase: u32,
    pub easytier_enabled: bool,
}

/// Resolves the exact OS-native non-TCP endpoint matching `server/Vibepollo/src/vsp_local_ipc_protocol.h`.
pub fn default_local_ipc_endpoint_path() -> String {
    #[cfg(windows)]
    {
        let mut session_id: u32 = 0;
        unsafe {
            let pid = windows_sys::Win32::System::Threading::GetCurrentProcessId();
            let _ = windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId(pid, &mut session_id);
        }
        format!(r"\\.\pipe\vibepollo_local_ctrl_s{session_id}")
    }
    #[cfg(not(windows))]
    {
        if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR")
            && xdg.starts_with('/')
        {
            let trimmed = xdg.trim_end_matches('/');
            return format!("{trimmed}/vibepollo/ctrl.sock");
        }
        #[cfg(target_os = "macos")]
        if let Some(base) = crate::macos_instance::darwin_user_temp_dir() {
            return format!("{base}/vibepollo/ctrl.sock");
        }
        let uid = unsafe { libc::geteuid() };
        format!("/tmp/vibepollo-uid-{uid}/ctrl.sock")
    }
}

pub fn encode_ipc_frame(payload_json: &[u8]) -> Result<Vec<u8>, String> {
    if payload_json.len() < 2 || payload_json.len() > LOCAL_IPC_MAX_FRAME_BYTES as usize {
        return Err(format!("IPC frame length {} out of bounds", payload_json.len()));
    }
    let len_le = (payload_json.len() as u32).to_le_bytes();
    let mut frame = Vec::with_capacity(4 + payload_json.len());
    frame.extend_from_slice(&len_le);
    frame.extend_from_slice(payload_json);
    Ok(frame)
}

#[cfg(any(feature = "desktop-shell", test))]
pub(crate) struct RuntimeSnapshot {
    pub(crate) status: Value,
    pub(crate) clients: Value,
    pub(crate) diagnostics: Option<Value>,
    pub(crate) telemetry: Option<Value>,
}

pub struct HostIpcClient {
    endpoint_path: String,
    next_rpc_id: AtomicU64,
    reads: crate::host_reads::HostReads,
    fallback_state: Mutex<OfflineHostShadowState>,
}

struct OfflineHostShadowState {
    host_enabled: bool,
    input_paused: bool,
    privacy_curtain_active: bool,
    host_ed25519_pubkey_hex: String,
    config: Value,
    clients: Vec<Value>,
    apps: Vec<Value>,
}

impl Default for OfflineHostShadowState {
    fn default() -> Self {
        Self {
            host_enabled: true,
            input_paused: false,
            privacy_curtain_active: false,
            host_ed25519_pubkey_hex: String::new(),
            config: json!({
                "sunshine_name": "VVRemote-PC",
                "locale": "zh_CN",
                "virtual_display_mode": "shared",
                "virtual_display_layout": "extended",
                "dd_configuration_option": "ensure_active",
                "dd_resolution_option": "auto",
                "dd_refresh_rate_option": "prefer_highest",
                "dd_hdr_option": "auto",
                "dd_hdr_request_override": "auto",
                "dd_use_sunshine_virtual_display_driver": true,
                "dd_config_revert_on_disconnect": true,
                "dd_virtual_display_scale": "100",
                "capture": "auto",
                "capture_target_mode": "monitor",
                "capture_window_hwnd": 0,
                "capture_window_title": "",
                "encoder": "auto",
                "hevc_mode": "0",
                "av1_mode": "0",
                "max_bitrate": 80000,
                "minimum_fps_target": 60,
                "qp": 20,
                "fec_percentage": 35,
                "nvenc_preset": "1",
                "nvenc_twopass": "quarter_res",
                "nvenc_realtime_hags": "enabled",
                "nvenc_latency_over_power": "enabled",
                "qsv_preset": "veryfast",
                "amd_usage": "ultralowlatency",
                "amd_rc": "vbr_latency",
                "amd_quality": "speed",
                "vt_realtime": "enabled",
                "vaapi_strict_rc_buffer": "disabled",
                "vk_tune": 2,
                "sw_preset": "superfast",
                "sw_tune": "zerolatency",
                "frame_limiter_enable": false,
                "frame_limiter_provider": "auto",
                "wgc_pacing_smoothing": true,
                "wgc_direct_encoder_input": true,
                "stream_audio": true,
                "keep_sink_default": true,
                "auto_capture_sink": true,
                "audio_format": "opus",
                "keyboard": true,
                "mouse": true,
                "keyboard_mouse_backend": "auto",
                "controller": true,
                "gamepad": "auto",
                "high_resolution_scrolling": true,
                "native_pen_touch": true,
                "easytier_enabled": false,
                "easytier_network_name": "",
                "easytier_network_secret": "",
                "easytier_peers": DEFAULT_EASYTIER_BOOTSTRAP_PEER,
                "easytier_listener_port": DEFAULT_EASYTIER_LISTENER_PORT,
                "easytier_need_p2p": true,
                "easytier_enable_upnp": false,
                "easytier_sym_hole_punching": true,
                "easytier_p2p_only": false,
                "easytier_enable_ipv6": true,
                "easytier_latency_first": true,
                "vsp_quic_enabled": true,
                "vsp_quic_port": DEFAULT_VSP_QUIC_PORT,
                "vsp_external_wan_host": "",
                "vsp_external_wan_port": 0,
                "vsp_zero_tax_dynamic_fec": true,
                "vsp_dynamic_hdr_sideband": true,
                "vsp_npu_mv_assist": false,
                "vsp_duplex_mic_aec": true,
                "vsp_spatial_audio_objects": false,
                "vsp_privacy_curtain_enabled": false,
                "vsp_vdd_disconnect_grace_sec": DEFAULT_VDD_DISCONNECT_GRACE_SEC,
                "vsp_wire_e2e_timestamps": true,
                "vsp_observability_interval": 1,
                "upnp": true,
                "enable_discovery": true,
                "address_family": "both",
                "system_tray": true,
                "min_log_level": "2",
                "session_history_enabled": true,
                "hardware_metrics": true,
                "realtime_stats_enabled": true
            }),
            clients: Vec::new(),
            apps: vec![
                json!({
                    "id": "desktop-main",
                    "name": crate::ui_language::desktop_capture(),
                    "cmd": "",
                    "working_dir": "",
                    "image_path": "desktop",
                    "allow_virtual_display": true,
                    "force_hdr10": false
                }),
            ],
        }
    }
}

impl HostIpcClient {
    pub fn new(endpoint_path: impl Into<String>) -> Self {
        Self {
            endpoint_path: endpoint_path.into(),
            next_rpc_id: AtomicU64::new(1),
            reads: crate::host_reads::HostReads::default(),
            fallback_state: Mutex::new(OfflineHostShadowState::default()),
        }
    }

    #[cfg(any(feature = "desktop-shell", test))]
    pub(crate) async fn runtime_snapshot(&self, include_diagnostics: bool) -> RuntimeSnapshot {
        let (mut status, mut clients, (diagnostics, telemetry)) = tokio::join!(
            self.call_or_shadow("host.get_status", json!({})),
            self.call_or_shadow("host.list_clients", json!({})),
            async {
                if !include_diagnostics {
                    return (None, None);
                }
                let (diag, telemetry) = tokio::join!(
                    self.call_raw_ipc("host.get_diagnostics", json!({})),
                    self.call_or_shadow("host.get_telemetry", json!({})),
                );
                (diag.ok(), Some(telemetry))
            }
        );
        // An empty list is authoritative only when both live reads succeeded.
        let available = status["ipc_connected"] == true && clients["ipc_connected"] == true
            && clients["clients"].is_array();
        if let Some(object) = status.as_object_mut() {
            object.insert("clients_ready".to_owned(), json!(available));
        }
        RuntimeSnapshot {
            status,
            clients: clients.get_mut("clients").map(Value::take).unwrap_or_else(|| json!([])),
            diagnostics,
            telemetry,
        }
    }

    pub fn endpoint_path(&self) -> &str {
        &self.endpoint_path
    }

    pub(crate) fn invalidate_reads(&self) {
        self.reads.invalidate();
    }

    /// Sends a raw JSON-RPC 2.0 call strictly over the OS local Named Pipe / Unix Domain Socket.
    pub async fn call_raw_ipc(&self, method: &str, params: Value) -> Result<Value, String> {
        if let Some(key) = crate::host_reads::read_key(method, &params) {
            return self.reads.run(key, self.exchange(method, params)).await;
        }
        let result = self.exchange(method, params).await;
        // A post-mutation read must never join a pre-mutation snapshot.
        if method != "host.ping" {
            self.invalidate_reads();
        }
        result
    }

    async fn exchange(&self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_rpc_id.fetch_add(1, Ordering::Relaxed);
        let req_bytes = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }))
        .map_err(|e| e.to_string())?;
        let out_frame = encode_ipc_frame(&req_bytes)?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = tokio::fs::symlink_metadata(&self.endpoint_path).await
                .map_err(|e| format!("IPC socket unavailable: {e}"))?;
            if meta.file_type().is_symlink() {
                return Err("IPC socket path is a symlink — refusing connection".to_string());
            }
            let my_uid = unsafe { libc::geteuid() };
            if meta.uid() != my_uid {
                return Err("IPC socket UID mismatch — refusing connection".to_string());
            }
            if (meta.mode() & 0o077) != 0 {
                return Err("IPC socket permissions exceed 0600 — refusing connection".to_string());
            }
            let mut stream = tokio::net::UnixStream::connect(&self.endpoint_path)
                .await
                .map_err(|e| format!("Unix IPC connect failed: {e}"))?;
            #[cfg(target_os = "macos")]
            if stream.peer_cred().map_err(|e| e.to_string())?.uid() != my_uid {
                return Err("IPC peer UID mismatch — refusing connection".to_string());
            }
            stream.write_all(&out_frame).await.map_err(|e| e.to_string())?;
            let mut hdr = [0u8; 4];
            stream.read_exact(&mut hdr).await.map_err(|e| e.to_string())?;
            let resp_len = u32::from_le_bytes(hdr) as usize;
            if !(2..=LOCAL_IPC_MAX_FRAME_BYTES as usize).contains(&resp_len) {
                return Err(format!("Invalid IPC response length {resp_len}"));
            }
            let mut buf = vec![0u8; resp_len];
            stream.read_exact(&mut buf).await.map_err(|e| e.to_string())?;
            let mut parsed: Value = serde_json::from_slice(&buf).map_err(|e| e.to_string())?;
            if let Some(err) = parsed.get("error") {
                return Err(err.to_string());
            }
            Ok(parsed.get_mut("result").map(Value::take).unwrap_or(Value::Null))
        }

        #[cfg(windows)]
        {
            const ERROR_PIPE_BUSY_CODE: i32 = 231;
            let mut pipe = {
                let mut attempt = 0u8;
                loop {
                    match tokio::net::windows::named_pipe::ClientOptions::new()
                        .open(&self.endpoint_path)
                    {
                        Ok(p) => break p,
                        Err(e)
                            if e.raw_os_error() == Some(ERROR_PIPE_BUSY_CODE) && attempt < 6 =>
                        {
                            attempt += 1;
                            tokio::time::sleep(std::time::Duration::from_millis(12)).await;
                        }
                        Err(e) => return Err(format!("Named pipe open failed: {e}")),
                    }
                }
            };
            pipe.write_all(&out_frame).await.map_err(|e| e.to_string())?;
            let mut hdr = [0u8; 4];
            pipe.read_exact(&mut hdr).await.map_err(|e| e.to_string())?;
            let resp_len = u32::from_le_bytes(hdr) as usize;
            if !(2..=LOCAL_IPC_MAX_FRAME_BYTES as usize).contains(&resp_len) {
                return Err(format!("Invalid IPC response length {resp_len}"));
            }
            let mut buf = vec![0u8; resp_len];
            pipe.read_exact(&mut buf).await.map_err(|e| e.to_string())?;
            let mut parsed: Value = serde_json::from_slice(&buf).map_err(|e| e.to_string())?;
            if let Some(err) = parsed.get("error") {
                return Err(err.to_string());
            }
            Ok(parsed.get_mut("result").map(Value::take).unwrap_or(Value::Null))
        }
    }

    /// Sends a mutating JSON-RPC 2.0 call strictly over live local IPC without shadow fallback.
    /// Returns a localized error string when the host daemon is unreachable.
    pub async fn call_live_mutation(&self, method: &str, params: Value) -> Result<Value, String> {
        match self.call_raw_ipc(method, params).await {
            Ok(mut live) => {
                if let Some(obj) = live.as_object_mut() {
                    obj.insert("ipc_connected".to_string(), Value::Bool(true));
                }
                Ok(live)
            }
            Err(err) => {
                if let Ok(parsed) = serde_json::from_str::<Value>(&err)
                    && let Some(msg) = parsed.get("message").and_then(Value::as_str)
                    && !msg.trim().is_empty()
                {
                    return Err(msg.trim().to_string());
                }
                Err(crate::ui_language::start_host().to_string())
            }
        }
    }

    /// Calls `L4` `Vibepollo` over live local IPC, or falls back to read-only offline defaults
    /// for snapshot queries when the background host service is not yet started.
    pub async fn call_or_shadow(&self, method: &str, params: Value) -> Value {
        if let Ok(mut live) = self.call_raw_ipc(method, params.clone()).await {
            if let Some(obj) = live.as_object_mut() {
                obj.insert("ipc_connected".to_string(), Value::Bool(true));
            }
            return live;
        }
        self.apply_shadow_fallback(method, params)
    }

    fn apply_shadow_fallback(&self, method: &str, _params: Value) -> Value {
        let st = self.fallback_state.lock().expect("shadow mutex");
        match method {
            "host.get_status" => json!({
                "ipc_connected": false,
                "host_enabled": st.host_enabled,
                "quic_running": false,
                "quic_bound_port": 0,
                "host_ed25519_pubkey_hex": st.host_ed25519_pubkey_hex,
                "host_name": st.config.get("sunshine_name").and_then(Value::as_str).unwrap_or("VVRemote-PC"),
                "gateway_port_mapper_active": false,
                "mapped_wan_endpoint": "",
                "client_connected": false,
                "active_client_permissions": 0,
                "input_paused": st.input_paused,
                "os_family": std::env::consts::OS,
                "privacy_curtain_active": st.privacy_curtain_active,
                "vdd_disconnect_grace_sec": st.config.get("vsp_vdd_disconnect_grace_sec").and_then(Value::as_u64).unwrap_or(300),
                "vdd_phase": 0,
                "easytier_enabled": false,
            }),
            "host.get_config" => {
                let mut config = st.config.clone();
                config["ipc_connected"] = Value::Bool(false);
                config
            }
            "host.list_clients" => json!({ "clients": st.clients }),
            "host.list_apps" => json!({ "apps": st.apps }),
            "host.list_windows" => json!({ "ok": true, "windows": [] }),
            "host.get_telemetry" => json!({
                "capture_dur_us": 0,
                "encode_queue_us": 0,
                "encode_dur_us": 0,
                "pacer_hold_us": 0,
                "net_flight_us": 0,
                "client_decode_dur_us": 0,
                "host_processing_us": 0,
                "target_max_bitrate_kbps": st.config.get("max_bitrate").and_then(Value::as_u64).unwrap_or(80000),
                "active_fec_pct": st.config.get("fec_percentage").and_then(Value::as_u64).unwrap_or(10),
                "uplink_mic_frames_decoded": 0,
                "vdd_phase": 0
            }),
            _ => json!({
                "ok": false,
                "ipc_connected": false,
                "error": crate::ui_language::start_host(),
            }),
        }
    }
}

#[tokio::test]
async fn runtime_queries_skip_optional_work_and_preserve_offline_fallback() {
    let ipc = HostIpcClient::new("/nonexistent/vvremote-test/ctrl.sock");
    let basic = ipc.runtime_snapshot(false).await;
    assert_eq!(ipc.next_rpc_id.load(Ordering::Relaxed), 3);
    assert_eq!(basic.status["ipc_connected"], false);
    assert_eq!(basic.clients, json!([]));
    assert_eq!(basic.status["clients_ready"], false);
    assert!(basic.diagnostics.is_none() && basic.telemetry.is_none());
    let full = ipc.runtime_snapshot(true).await;
    assert_eq!(ipc.next_rpc_id.load(Ordering::Relaxed), 7);
    assert_eq!(full.status, basic.status);
    assert!(full.diagnostics.is_none());
    assert_eq!(full.telemetry.unwrap()["capture_dur_us"], 0);
    let config = ipc.call_or_shadow("host.get_config", json!({})).await;
    assert_eq!(config["ipc_connected"], false);
    assert!(ipc.call_raw_ipc("host.save_config", json!({ "config": {"encoder": "sw"} })).await.is_err());
    assert_eq!(ipc.call_or_shadow("host.get_config", json!({})).await["encoder"], "auto");
}

#[tokio::test]
async fn offline_host_mutations_return_err_and_leave_shadow_state_unchanged() {
    let ipc = HostIpcClient::new("/nonexistent/vvremote-test/ctrl.sock");
    let status_before = ipc.call_or_shadow("host.get_status", json!({})).await;
    let config_before = ipc.call_or_shadow("host.get_config", json!({})).await;
    let clients_before = ipc.call_or_shadow("host.list_clients", json!({})).await;
    let apps_before = ipc.call_or_shadow("host.list_apps", json!({})).await;

    let fp = "ab".repeat(32);
    let mutations = [
        ("host.set_enabled", json!({ "enabled": false })),
        ("host.save_config", json!({ "config": { "vsp_quic_port": 48000, "sunshine_name": "Mutated" } })),
        ("host.arm_pairing", json!({ "high_entropy_qr": true, "host_hint": "" })),
        ("host.submit_controller_pin", json!({ "pin": "123456" })),
        ("host.update_client_permissions", json!({ "ed25519_pubkey_hex": fp, "permissions_mask": 1 })),
        ("host.revoke_client", json!({ "ed25519_pubkey_hex": fp })),
        ("host.kick_session", json!({ "reason": "workbench_kick" })),
        ("host.set_pause_input", json!({ "paused": true })),
        ("host.set_privacy_curtain", json!({ "enabled": true })),
        ("host.save_app", json!({ "id": "custom-1", "name": "Blender", "cmd": "/usr/bin/blender" })),
        ("host.delete_app", json!({ "id": "desktop-main" })),
        ("host.recover_virtual_display", json!({ "mode": "golden_snapshot" })),
    ];

    for (method, params) in &mutations {
        let err = ipc
            .call_live_mutation(method, params.clone())
            .await
            .expect_err(&format!("{method} must fail when IPC socket is unreachable"));
        assert_eq!(err, crate::ui_language::start_host());

        let fallback = ipc.apply_shadow_fallback(method, params.clone());
        assert_eq!(fallback["ok"], false);
        assert_eq!(fallback["ipc_connected"], false);
    }

    assert_eq!(ipc.call_or_shadow("host.get_status", json!({})).await, status_before);
    assert_eq!(ipc.call_or_shadow("host.get_config", json!({})).await, config_before);
    assert_eq!(ipc.call_or_shadow("host.list_clients", json!({})).await, clients_before);
    assert_eq!(ipc.call_or_shadow("host.list_apps", json!({})).await, apps_before);
}

#[tokio::test]
async fn window_capture_config_and_list_windows_shadow_defaults() {
    let ipc = HostIpcClient::new("/nonexistent/vvremote-test/ctrl.sock");
    let listed = ipc.call_or_shadow("host.list_windows", json!({})).await;
    assert_eq!(listed["ok"], true);
    assert_eq!(listed["windows"], json!([]));

    let cfg = ipc.call_or_shadow("host.get_config", json!({})).await;
    assert_eq!(cfg["capture_target_mode"], "monitor");
    assert_eq!(cfg["capture_window_hwnd"], 0);
    assert_eq!(cfg["capture_window_title"], "");

    let params = json!({
        "config": {
            "capture_target_mode": "window",
            "capture_window_hwnd": 4660,
            "capture_window_title": "Visual Studio Code",
        }
    });
    let err = ipc
        .call_live_mutation("host.save_config", params.clone())
        .await
        .expect_err("offline host.save_config must fail when IPC socket is unreachable");
    assert_eq!(err, crate::ui_language::start_host());

    let fallback = ipc.call_or_shadow("host.save_config", params).await;
    assert_eq!(fallback["ok"], false);
    assert_eq!(fallback["ipc_connected"], false);

    let after = ipc.call_or_shadow("host.get_config", json!({})).await;
    assert_eq!(after["capture_target_mode"], "monitor");
    assert_eq!(after["capture_window_hwnd"], 0);
    assert_eq!(after["capture_window_title"], "");
}
