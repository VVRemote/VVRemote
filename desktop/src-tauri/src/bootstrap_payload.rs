//! Workbench bootstrap payload assembly with partial degradation for non-critical startup checks.

use serde_json::{Value, json};

use crate::autostart::AutostartStatus;
use crate::fleet_discovery::{FleetDeviceCard, NatDiagnosticsReport};
use crate::host_audio_driver::HostAudioDriverStatus;
use crate::stage_supervisor::StageSupervisorStatus;

pub(crate) struct WorkbenchBootstrapInputs {
    pub ipc_endpoint: String,
    pub host_status: Value,
    pub host_config: Value,
    pub host_diagnostics: Value,
    pub host_audio_driver: HostAudioDriverStatus,
    pub paired_clients: Value,
    pub host_apps: Value,
    pub telemetry: Option<Value>,
    pub fleet: Result<Vec<FleetDeviceCard>, String>,
    pub controller_profiles: Value,
    pub p2p_prewarm: bool,
    pub wol_macs: Value,
    pub default_download_dir: String,
    pub controller_ed25519_pubkey_hex: String,
    pub nat_diagnostics: NatDiagnosticsReport,
    pub stage_status: StageSupervisorStatus,
    pub autostart: Result<AutostartStatus, String>,
}

/// Assemble the `get_workbench_bootstrap` JSON payload while degrading non-critical
/// subsystem failures (`fleet_for_store` and `autostart_status`) into fallback values
/// and `bootstrap_warnings` entries instead of failing the entire startup IPC call.
pub(crate) fn build_workbench_bootstrap_payload(inputs: WorkbenchBootstrapInputs) -> Value {
    let mut bootstrap_warnings = Vec::new();

    let fleet = match inputs.fleet {
        Ok(cards) => cards,
        Err(err) => {
            bootstrap_warnings.push(crate::ui_language::bootstrap_fleet_degraded(&err));
            Vec::new()
        }
    };

    let autostart_status = match inputs.autostart {
        Ok(status) => json!(status),
        Err(err) => {
            bootstrap_warnings.push(crate::ui_language::bootstrap_autostart_degraded(&err));
            Value::Null
        }
    };

    json!({
        "ipc_endpoint": inputs.ipc_endpoint,
        "host_status": inputs.host_status,
        "host_config": inputs.host_config,
        "host_diagnostics": inputs.host_diagnostics,
        "host_audio_driver": inputs.host_audio_driver,
        "paired_clients": inputs.paired_clients,
        "host_apps": inputs.host_apps,
        "telemetry": inputs.telemetry,
        "fleet": fleet,
        "controller_profiles": inputs.controller_profiles,
        "running_app_ids": {},
        "p2p_prewarm": inputs.p2p_prewarm,
        "wol_macs": inputs.wol_macs,
        "default_download_dir": inputs.default_download_dir,
        "controller_ed25519_pubkey_hex": inputs.controller_ed25519_pubkey_hex,
        "nat_diagnostics": inputs.nat_diagnostics,
        "stage_status": inputs.stage_status,
        "autostart_status": autostart_status,
        "bootstrap_warnings": bootstrap_warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::{WorkbenchBootstrapInputs, build_workbench_bootstrap_payload};
    use crate::autostart::AutostartStatus;
    use crate::fleet_discovery::{FleetDeviceCard, FleetRouteBadge, NatDiagnosticsReport};
    use crate::host_audio_driver::HostAudioDriverStatus;
    use crate::stage_supervisor::{StageLifecyclePhase, StageSupervisorStatus};
    use serde_json::json;

    fn sample_inputs(
        fleet: Result<Vec<FleetDeviceCard>, String>,
        autostart: Result<AutostartStatus, String>,
    ) -> WorkbenchBootstrapInputs {
        WorkbenchBootstrapInputs {
            ipc_endpoint: "/tmp/vvremote-test.sock".into(),
            host_status: json!({ "ipc_connected": true, "host_enabled": true }),
            host_config: json!({ "vsp_quic_port": 47999 }),
            host_diagnostics: json!({ "udp_quic_listening": true }),
            host_audio_driver: HostAudioDriverStatus {
                supported_os: true,
                physical_render_count: 1,
                virtual_sink_installed: true,
                virtual_sink_name: "Steam Streaming Speakers".into(),
            },
            paired_clients: json!([]),
            host_apps: json!([]),
            telemetry: Some(json!({})),
            fleet,
            controller_profiles: json!({}),
            p2p_prewarm: false,
            wol_macs: json!({}),
            default_download_dir: "/tmp/downloads".into(),
            controller_ed25519_pubkey_hex: "a".repeat(64),
            nat_diagnostics: NatDiagnosticsReport {
                nat_tier_code: 1,
                nat_tier_label: "Open".into(),
                detected_port_stride: 0,
                punch_strategy: "Direct".into(),
                upnp_pcp_status: "Mapped".into(),
                ipv6_global_available: false,
            },
            stage_status: StageSupervisorStatus {
                phase: StageLifecyclePhase::Idle,
                active_worker_pid: None,
                last_exit_code: 0,
                security_alert_banner: None,
                pairing_target: None,
                webview_destroyed_for_zero_ram: false,
            },
            autostart,
        }
    }

    fn sample_device() -> FleetDeviceCard {
        FleetDeviceCard {
            device_id: "dev-1".into(),
            display_name: "Studio Host".into(),
            os_family: "linux".into(),
            endpoint: "192.168.1.20:47999".into(),
            ed25519_pubkey_hex: "b".repeat(64),
            route_badge: FleetRouteBadge::LanDirect,
            rtt_ms: 2,
            gpu_encoder: "NVENC".into(),
            max_resolution: "1920x1080".into(),
            max_fps: 60,
            hdr10_capable: false,
            paired: true,
            is_self_host: false,
            connectable: true,
            apps: vec![],
        }
    }

    #[test]
    fn bootstrap_payload_succeeds_without_warnings_when_subsystems_healthy() {
        let payload = build_workbench_bootstrap_payload(sample_inputs(
            Ok(vec![sample_device()]),
            Ok(AutostartStatus {
                enabled: true,
                service_registered: true,
                user_logon_registered: false,
            }),
        ));

        assert_eq!(payload["fleet"].as_array().map(Vec::len), Some(1));
        assert_eq!(payload["autostart_status"]["enabled"], json!(true));
        assert_eq!(payload["bootstrap_warnings"], json!([]));
    }

    #[test]
    fn bootstrap_payload_degrades_fleet_error_into_empty_list_and_warning() {
        let payload = build_workbench_bootstrap_payload(sample_inputs(
            Err("peer cache worker panicked".into()),
            Ok(AutostartStatus {
                enabled: false,
                service_registered: false,
                user_logon_registered: false,
            }),
        ));

        assert_eq!(payload["fleet"], json!([]));
        assert_eq!(payload["autostart_status"]["enabled"], json!(false));
        let warnings = payload["bootstrap_warnings"]
            .as_array()
            .expect("bootstrap_warnings must be an array");
        assert_eq!(warnings.len(), 1);
        assert!(
            warnings[0]
                .as_str()
                .is_some_and(|w| w.contains("peer cache worker panicked"))
        );
    }

    #[test]
    fn bootstrap_payload_degrades_autostart_error_into_null_and_warning() {
        let payload = build_workbench_bootstrap_payload(sample_inputs(
            Ok(vec![sample_device()]),
            Err("registry access denied".into()),
        ));

        assert_eq!(payload["fleet"].as_array().map(Vec::len), Some(1));
        assert!(payload["autostart_status"].is_null());
        let warnings = payload["bootstrap_warnings"]
            .as_array()
            .expect("bootstrap_warnings must be an array");
        assert_eq!(warnings.len(), 1);
        assert!(
            warnings[0]
                .as_str()
                .is_some_and(|w| w.contains("registry access denied"))
        );
    }

    #[test]
    fn bootstrap_payload_degrades_both_fleet_and_autostart_errors() {
        let payload = build_workbench_bootstrap_payload(sample_inputs(
            Err("store read timeout".into()),
            Err("service manager unavailable".into()),
        ));

        assert_eq!(payload["fleet"], json!([]));
        assert!(payload["autostart_status"].is_null());
        let warnings = payload["bootstrap_warnings"]
            .as_array()
            .expect("bootstrap_warnings must be an array");
        assert_eq!(warnings.len(), 2);
        assert!(
            warnings
                .iter()
                .any(|w| w.as_str().is_some_and(|s| s.contains("store read timeout")))
        );
        assert!(warnings.iter().any(|w| {
            w.as_str()
                .is_some_and(|s| s.contains("service manager unavailable"))
        }));
        assert_eq!(payload["ipc_endpoint"], json!("/tmp/vvremote-test.sock"));
    }
}
