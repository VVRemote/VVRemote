#![recursion_limit = "512"]
//! `vv-remote` (`L2` Unified Controller + Host Desktop Daemon, `< 8 MB` steady-state Rust 2024).

pub mod app_updater;
#[cfg(any(test, feature = "desktop-shell"))]
pub(crate) mod bootstrap_payload;
mod network_report;
#[cfg(feature = "desktop-shell")]
mod debug_capture;
#[cfg(feature = "desktop-shell")]
mod debug_system;
pub mod autostart;
pub mod commands;
#[cfg(any(test, feature = "desktop-shell"))]
mod mesh_launch;
pub mod controller_net;
mod controller_probe;
#[cfg(feature = "desktop-shell")]
pub mod controller_files;
pub mod controller_terminal;
pub mod controller_settings;
pub mod file_session_pool;
pub mod fleet_discovery;
pub mod host_audio_driver;
pub mod host_daemon_supervisor;
pub mod host_ipc_client;
mod host_reads;
pub mod local_store;
#[cfg(target_os = "linux")]
mod linux_instance;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod macos_instance;
pub mod network_settings;
pub mod peer_cache;
pub mod quit;
pub mod ssot_constants;
pub mod stage_supervisor;
pub mod tray;
pub mod ui_error;
pub mod ui_events;
pub mod ui_language;
pub mod update_download;
pub mod update_precheck;
pub mod win_gate;

use std::sync::{Arc, Mutex};
use std::time::Instant;

use fleet_discovery::NatDiagnosticsReport;
use host_daemon_supervisor::HostDaemonSupervisor;
use host_ipc_client::{HostIpcClient, default_local_ipc_endpoint_path};
use local_store::LocalDesktopStore;
use stage_supervisor::StageSupervisor;
use win_gate::WinGateTracker;

pub type SharedNatCache = Arc<Mutex<Option<(Instant, NatDiagnosticsReport)>>>;

pub struct AppDaemonState {
    pub win_gate: WinGateTracker,
    pub exit_requests: quit::ExitRequests,
    pub host_ipc: HostIpcClient,
    pub host_daemon_sup: HostDaemonSupervisor,
    pub stage_sup: Arc<StageSupervisor>,
    pub store: Arc<LocalDesktopStore>,
    pub network: Arc<network_settings::NetworkSettings>,
    pub cached_nat: SharedNatCache,
    pub update_cache: update_precheck::UpdaterRuntimeCache,
    pub update_download: update_download::UpdaterDownloadTracker,
    pub terminals: controller_terminal::TerminalSessionManager,
    pub file_sessions: file_session_pool::FileSessionPool,
}

impl Default for AppDaemonState {
    fn default() -> Self {
        let store = Arc::new(LocalDesktopStore::default());
        ui_language::set_language(store.language());
        let file_sessions = file_session_pool::FileSessionPool::for_store(&store);
        Self {
            win_gate: WinGateTracker::new(),
            exit_requests: quit::ExitRequests::default(),
            host_ipc: HostIpcClient::new(default_local_ipc_endpoint_path()),
            host_daemon_sup: HostDaemonSupervisor::new(),
            stage_sup: Arc::new(StageSupervisor::with_store_and_files(store.clone(), file_sessions.clone())),
            file_sessions,
            store,
            network: Arc::new(network_settings::NetworkSettings::open(local_store::default_os_app_config_dir())),
            cached_nat: Arc::new(Mutex::new(None)),
            update_cache: update_precheck::UpdaterRuntimeCache::default(),
            update_download: update_download::UpdaterDownloadTracker::default(),
            terminals: controller_terminal::TerminalSessionManager::new(),
        }
    }
}

#[cfg(feature = "desktop-shell")]
pub(crate) fn interface_icon() -> tauri::Result<tauri::image::Image<'static>> {
    tauri::image::Image::from_bytes(include_bytes!("../icons/interface.png"))
}

#[cfg(feature = "desktop-shell")]
#[tauri::command]
async fn set_desktop_theme(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, AppDaemonState>,
    theme: controller_settings::ThemeChoice,
) -> Result<(), ui_error::UiErrorPayload> {
    let previous = state.store.theme();
    window
        .set_theme(theme.native())
        .map_err(|e| ui_error::UiErrorPayload::settings_save_failed(e.to_string()))?;
    if let Err(error) = state.store.write(move |s| s.save_theme(theme)).await.and_then(|r| r) {
        let _ = window.set_theme(previous.native());
        return Err(ui_error::UiErrorPayload::settings_save_failed(error));
    }
    Ok(())
}

#[cfg(feature = "desktop-shell")]
impl AppDaemonState {
    async fn local_host_key(&self) -> String {
        let cached = self.stage_sup.peers.local_public_key();
        if !cached.is_empty() {
            return cached;
        }
        let status = self.host_ipc.call_or_shadow("host.get_status", serde_json::json!({})).await;
        status["host_ed25519_pubkey_hex"].as_str().unwrap_or("").to_owned()
    }
}

#[cfg(feature = "desktop-shell")]
async fn sync_host_language(state: &AppDaemonState) {
    // The per-user setting survives an unavailable host. Only send a locale
    // patch, so changing language cannot overwrite unrelated host options.
    let Ok(config) = state.host_ipc.call_raw_ipc("host.get_config", serde_json::json!({})).await else {
        return;
    };
    if config.get("locale").and_then(|s| s.as_str()) != Some(state.store.language().tag()) {
        save_host_language(state).await;
    }
}

#[cfg(feature = "desktop-shell")]
async fn save_host_language(state: &AppDaemonState) {
    let tag = state.store.language().tag();
    let _ = state.host_ipc.call_raw_ipc("host.save_config",
        serde_json::json!({ "config": { "locale": tag } })).await;
}

#[cfg(feature = "desktop-shell")]
#[tauri::command]
async fn set_desktop_language(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, AppDaemonState>,
    language: ui_language::Language,
) -> Result<(), String> {
    use tauri::Manager;
    state.store.write(move |s| s.save_language(language)).await??;
    ui_language::set_language(language);
    *state.cached_nat.lock().map_err(|e| e.to_string())? = None;
    window.set_title(ui_language::app_name()).map_err(|e| e.to_string())?;
    tray::tauri_tray::refresh_labels(window.app_handle())?;
    #[cfg(target_os = "macos")]
    macos::install_app_menu(window.app_handle()).map_err(|e| e.to_string())?;
    sync_host_language(&state).await;
    ui_events::emit_sync(window.app_handle(), "language");
    Ok(())
}

#[cfg(feature = "desktop-shell")]
pub fn run_desktop_daemon() {
    use commands::tauri_commands::*;
    use network_settings::{get_controller_network, save_controller_network, test_controller_network};
    use peer_cache::{cached_controller_fleet, refresh_controller_fleet, refresh_device_apps, prewarm_controller_peers};
    use stage_supervisor::{parse_direct_connect_cli, StageLaunchRequest};
    use tauri::RunEvent;
    use tray::tauri_tray::install_system_tray;
    use win_gate::tauri_shell::{
        acquire_session_single_instance, open_or_focus_lobby_webview, session_wake_handle,
        spawn_session_wake_listener_handle,
    };

    let relaunch = std::env::args().nth(1).as_deref() == Some("--relaunch-workbench");
    let cli_direct = parse_direct_connect_cli(std::env::args());
    let silent_autostart = autostart::has_silent_autostart_cli_flag(std::env::args());
    if silent_autostart && autostart::is_user_autostart_opted_out() {
        return;
    }
    let _session_guard = if cli_direct.is_none() {
        let Some(guard) = win_gate::acquire_for_launch(relaunch, !silent_autostart, acquire_session_single_instance) else {
            return;
        };
        Some(guard)
    } else {
        None
    };
    let wake_evt = _session_guard.as_ref().and_then(session_wake_handle);

    let app = tauri::Builder::default()
        .manage(AppDaemonState::default())
        .manage(debug_capture::Recorder::default())
        .setup(move |app| {
            use tauri::Manager;
            let handle = app.handle().clone();
            ui_language::set_language(handle.state::<AppDaemonState>().store.language());
            handle.state::<AppDaemonState>().file_sessions.spawn_periodic_sweep();
            if let Some(wake) = wake_evt {
                spawn_session_wake_listener_handle(wake, handle.clone());
            }
            install_system_tray(&handle)?;
            #[cfg(target_os = "macos")]
            macos::install_app_menu(&handle)?;
            if cli_direct.is_none() {
                update_precheck::spawn_background_precheck(handle.clone());
                let handle_for_host = handle.clone();
                tauri::async_runtime::spawn(async move {
                    let st = handle_for_host.state::<AppDaemonState>();
                    let _ = st.host_daemon_sup.ensure_running(&st.host_ipc).await;
                    sync_host_language(&st).await;
                });
            }

            // §4.1 `--connect` direct-launch shortcut bypasses WebView instantiation completely (`0 MB` browser RAM)!
            if let Some(direct) = cli_direct.clone() {
                let handle_for_direct = handle.clone();
                tauri::async_runtime::spawn(async move {
                    use tauri::Manager;
                    let st = handle_for_direct.state::<AppDaemonState>();
                    let rec = st.store.controller_record().clone();
                    let mut pinned_hex = direct.pinned_server_ed25519_hex.trim().to_string();
                    if pinned_hex.is_empty() {
                        let ep_trim = direct.target_endpoint.trim();
                        if let Some(saved) = st.store.saved_hosts().into_iter().find(|c| {
                            c.paired && c.endpoint.trim().eq_ignore_ascii_case(ep_trim)
                        }) {
                            pinned_hex = saved.ed25519_pubkey_hex;
                        }
                    }
                    let mut req = StageLaunchRequest {
                        target_endpoint: direct.target_endpoint,
                        client_ed25519_pubkey_hex: rec.ed25519_pubkey_hex,
                        client_pkcs8_hex: rec.pkcs8_hex,
                        pinned_server_ed25519_hex: pinned_hex.clone(),
                        app_id: direct.app_id,
                        width: 1920,
                        height: 1080,
                        fps_x100: 6000,
                        target_max_bitrate_kbps: 40000,
                        display_index: 0,
                        enable_hdr10: false,
                        enable_duplex_mic: false,
                        target_supports_vsp1: true,
                        easytier_pipe_json: String::new(),
                    };
                    let slot = match st.stage_sup.reserve_launch(&mut req) {
                        Ok(slot) => slot,
                        Err(status) => {
                            if status.should_reopen_lobby_webview() {
                                let _ = open_or_focus_lobby_webview(&handle_for_direct);
                                ui_events::emit_sync(&handle_for_direct, "bootstrap");
                            }
                            return;
                        }
                    };
                    let _ = st.host_daemon_sup.ensure_running(&st.host_ipc).await;
                    let (local_fp, host_cfg) = tokio::join!(
                        st.local_host_key(),
                        st.host_ipc.call_or_shadow("host.get_config", serde_json::json!({})),
                    );
                    // Direct launch has already ensured service readiness and
                    // fetched the configuration. Only a changed locale needs work.
                    if host_cfg["ipc_connected"] == true
                        && host_cfg["locale"].as_str() != Some(st.store.language().tag())
                    {
                        let app = handle_for_direct.clone();
                        tauri::async_runtime::spawn(async move {
                            save_host_language(&app.state::<AppDaemonState>()).await;
                        });
                    }
                    req.easytier_pipe_json = crate::mesh_launch::stage_mesh(&host_cfg, &rec.display_name);
                    let profiles = st.store.profiles();
                    profiles
                        .get(&pinned_hex)
                        .unwrap_or(&profiles.defaults)
                        .apply(&mut req);
                    let outcome = st
                        .stage_sup
                        .launch_reserved(slot, req, &local_fp, false, || {})
                        .await;
                    if outcome.should_reopen_lobby_webview() {
                        let _ = open_or_focus_lobby_webview(&handle_for_direct);
                        ui_events::emit_sync(&handle_for_direct, "bootstrap");
                    }
                });
            } else if !silent_autostart {
                open_or_focus_lobby_webview(&handle)?;
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            debug_capture::start_host_debug_capture,
            debug_capture::host_debug_capture_status,
            debug_capture::stop_host_debug_capture,
            debug_capture::reveal_host_debug_bundle,
            ensure_local_host_daemon,
            get_host_runtime_poll,
            get_workbench_bootstrap,
            get_controller_network,
            save_controller_network,
            test_controller_network,
            cached_controller_fleet,
            refresh_controller_fleet,
            refresh_device_apps,
            prewarm_controller_peers,
            register_remote_host,
            save_controller_settings,
            remove_remote_host,
            save_device_wol_mac,
            send_wake_on_lan,
            host_set_enabled,
            host_save_config,
            host_arm_pairing,
            host_submit_controller_pin,
            host_rename_client,
            host_update_client_permissions,
            host_revoke_client,
            host_kick_active_session,
            host_set_pause_input,
            host_set_privacy_curtain,
            host_save_app,
            host_delete_app,
            host_recover_virtual_display,
            host_capture_preview,
            validate_easytier_uris,
            generate_direct_shortcut,
            launch_controller_stage,
            set_keep_workbench_open,
            focus_stage_session,
            disconnect_stage_session,
            cancel_stage_launch,
            pair_remote_host,
            send_remote_utf8_text,
            controller_files::queue_remote_file_transfer,
            win_gate::tauri_shell::upload_queue_page,
            win_gate::tauri_shell::set_upload_queue_active,
            controller_files::list_remote_files,
            controller_files::create_remote_folder,
            controller_files::download_remote_file,
            controller_terminal::open_remote_terminal,
            controller_terminal::write_remote_terminal,
            controller_terminal::resize_remote_terminal,
            controller_terminal::close_remote_terminal,
            controller_files::cancel_remote_file_transfer,
            push_remote_clipboard,
            pull_remote_clipboard,
            register_remote_custom_app,
            probe_mesh_nodes,
            pick_transfer_directory,
            pick_transfer_files,
            pick_transfer_folder,
            host_push_files_to_controller,
            dismiss_stage_security_banner,
            set_desktop_theme,
            set_desktop_language,
            #[cfg(target_os = "macos")]
            macos::macos_host_permissions,
            quit::commands::request_desktop_exit,
            quit::commands::pending_desktop_exit,
            quit::commands::answer_desktop_exit,
            set_autostart_enabled,
            install_host_virtual_audio_driver,
            network_report::stream_network_report,
            app_updater::commands::check_app_update,
            app_updater::commands::sync_updater_preferences,
            app_updater::commands::open_release_download_page,
            update_download::commands::start_app_update_download,
            update_download::commands::get_app_update_download_status,
            update_download::commands::cancel_app_update_download,
        ])
        .build(tauri::generate_context!())
        .expect("Failed to initialize VV Remote");

    #[cfg(target_os = "macos")]
    let mut session_guard = _session_guard;
    app.run(move |app_handle, event| {
        #[cfg(target_os = "macos")]
        if matches!(&event, RunEvent::Reopen { has_visible_windows: false, .. }) {
            // The Dock can reopen the workbench even after the last webview was destroyed.
            let _ = open_or_focus_lobby_webview(app_handle);
        }
        if matches!(&event, RunEvent::Exit) {
            use tauri::Manager;
            let state = app_handle.state::<AppDaemonState>();
            state.file_sessions.close_all();
            #[cfg(target_os = "macos")]
            {
                state.host_daemon_sup.shutdown_owned_daemon();
                // ExitRequested can be cancelled. Hand off only on final exit.
                drop(session_guard.take());
            }
        }
        if let RunEvent::ExitRequested { api, code, .. } = event {
            use tauri::Manager;
            let state = app_handle.state::<AppDaemonState>();
            // §4.2 Keep `< 8 MB` tray daemon alive when `lobby_window.close()` destroys the last WebView!
            if state.win_gate.should_prevent_process_exit() {
                #[cfg(target_os = "macos")]
                if code.is_none() && !state.win_gate.is_window_closing_to_tray() {
                    if crate::quit::commands::ask(app_handle).is_ok() {
                        api.prevent_exit();
                    }
                    return;
                }
                #[cfg(not(target_os = "macos"))]
                let _ = code;
                api.prevent_exit();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fleet_discovery::{
        build_wake_on_lan_magic_packet, fold_self_host_in_fleet, merge_discovered_and_saved_fleet,
        sample_discovered_fleet, validate_easytier_bootstrap_uris, FleetDeviceCard, FleetRouteBadge,
    };
    use crate::host_ipc_client::encode_ipc_frame;
    use crate::ssot_constants::*;
    use crate::stage_supervisor::{
        build_direct_connect_shortcut_command, parse_direct_connect_cli, StageLaunchRequest,
        StageLifecyclePhase, StageSupervisor,
    };
    use serde_json::json;

    #[test]
    fn verify_ssot_constants_and_typescript_export() {
        assert_eq!(DEFAULT_VSP_QUIC_PORT, 47999);
        assert_eq!(DEFAULT_EASYTIER_LISTENER_PORT, 11010);
        assert_eq!(WEAK_NET_MIGRATION_PROBE_BYTES, 376);
        assert!(3 * (WEAK_NET_MIGRATION_PROBE_BYTES + MIN_QUIC_1RTT_PROBE_OVERHEAD_BYTES) >= 1200);
        assert_eq!(VSP_PERM_TERMINAL, 0x100);
        assert_eq!(VSP_PERM_ALL_DEFAULT, 0x1BF);
        assert_eq!(VSP_PERM_ALL_DEFAULT & VSP_PERM_RESERVED, 0);
        assert_eq!(VSP_CONNECT_ERR_SECURITY_PIN_REJECTED, -403);
        assert_eq!(VSP_CONNECT_ERR_SELF_LOOPBACK, -409);

        let ts = render_typescript_ssot_module();
        assert!(ts.contains("export const DEFAULT_VSP_QUIC_PORT = 47999 as const;"));
        assert!(ts.contains("export const VSP_PERM_TERMINAL = 0x100 as const;"));
        assert!(ts.contains("export const VSP_PERM_ALL_DEFAULT = 0x1BF as const;"));
        assert!(ts.contains("export const VSP_CONNECT_ERR_SELF_LOOPBACK = -409 as const;"));
    }

    #[test]
    fn verify_self_host_ed25519_ui_folding_and_wol_magic_packet() {
        let my_fp = "7f4e9c12a8b03561d4e72890ab12cd34ef560123456789abcdef0123456789ab";
        let fleet = sample_discovered_fleet(my_fp, "Studio-Host");
        let self_cards: Vec<_> = fleet.iter().filter(|c| c.is_self_host).collect();
        assert_eq!(self_cards.len(), 1);
        assert!(!self_cards[0].connectable);
        assert_eq!(self_cards[0].route_badge, FleetRouteBadge::SelfLocalHost);

        let folded = fold_self_host_in_fleet(fleet, &my_fp.to_ascii_uppercase());
        assert!(folded.iter().any(|c| c.is_self_host && !c.connectable));

        // Custom host carrying the local machine's own Ed25519 key must also be folded cleanly
        let custom_self = FleetDeviceCard {
            device_id: "custom-self".into(),
            display_name: "Custom Loopback".into(),
            os_family: "windows".into(),
            endpoint: "192.168.1.50:47999".into(),
            ed25519_pubkey_hex: my_fp.into(),
            route_badge: FleetRouteBadge::LanDirect,
            rtt_ms: 1,
            gpu_encoder: "NVENC".into(),
            max_resolution: "3840x2160".into(),
            max_fps: 120,
            hdr10_capable: true,
            paired: true,
            is_self_host: false,
            connectable: true,
            apps: vec![],
        };
        let merged = merge_discovered_and_saved_fleet(my_fp, "Studio-Host", &[custom_self]);
        assert!(merged[0].is_self_host && !merged[0].connectable);

        // Verify IEEE 102-byte Wake-on-LAN magic packet framing (`6x 0xFF` + `16x MAC`)
        let (pkt, norm_mac) =
            build_wake_on_lan_magic_packet("aa-bb-cc-11-22-33").expect("valid MAC");
        assert_eq!(norm_mac, "AA:BB:CC:11:22:33");
        assert_eq!(&pkt[0..6], &[0xFF; 6]);
        for rep in 0..16 {
            assert_eq!(&pkt[6 + rep * 6..12 + rep * 6], &[0xAA, 0xBB, 0xCC, 0x11, 0x22, 0x33]);
        }
        assert!(build_wake_on_lan_magic_packet("invalid-mac").is_err());
    }

    #[test]
    fn verify_easytier_8_scheme_uri_normalizer_and_loopback_strip() {
        let input = "tcp://public.easytier.top:11010, wss://relay.example.com, txt://mesh.example.org, \
                     tcp://127.0.0.1:11010, udp://[fd56:5350:0100::1]:11010, udp://198.19.254.8:11010, \
                     ftp://bad.scheme.org:21";
        let report = validate_easytier_bootstrap_uris(input);
        assert_eq!(
            report.valid_uris,
            vec![
                "tcp://public.easytier.top:11010",
                "wss://relay.example.com:443",
                "txt://mesh.example.org"
            ]
        );
        assert_eq!(report.stripped_loopback_or_synthetic.len(), 3);
        assert_eq!(report.rejected_entries, vec!["ftp://bad.scheme.org:21"]);
    }

    #[test]
    fn verify_win_gate_prevent_exit_and_direct_cli_parser() {
        let gate = WinGateTracker::new();
        gate.mark_webview_opened();
        assert!(gate.is_webview_alive());
        gate.mark_webview_destroyed_zero_ram();
        assert!(!gate.is_webview_alive());
        assert!(gate.should_prevent_process_exit());
        gate.request_explicit_quit();
        assert!(!gate.should_prevent_process_exit());

        let fp = "a".repeat(64);
        let parsed = parse_direct_connect_cli([
            "vv-remote",
            "--connect",
            "192.168.1.88:47999",
            "--pin",
            &fp,
            "--app",
            "2",
        ])
        .expect("should parse --connect CLI");
        assert_eq!(parsed.target_endpoint, "192.168.1.88:47999");
        assert_eq!(parsed.pinned_server_ed25519_hex, fp);
        assert_eq!(parsed.app_id, 2);

        let cmd = build_direct_connect_shortcut_command("vv-remote", "192.168.1.88:47999", &fp, 2);
        assert!(cmd.contains("--connect 192.168.1.88:47999"));
    }

    #[tokio::test]
    async fn verify_stage_supervisor_409_403_and_shadow_ipc() {
        let sup = StageSupervisor::default();
        let host_fp = "b".repeat(64);

        let st_loop = sup
            .launch_stage_session(
                StageLaunchRequest {
                    target_endpoint: "127.0.0.1:47999".into(),
                    client_ed25519_pubkey_hex: String::new(),
                    client_pkcs8_hex: "secret_key_to_wipe".into(),
                    pinned_server_ed25519_hex: host_fp.clone(),
                    app_id: 1,
                    width: 1920,
                    height: 1080,
                    fps_x100: 6000,
                    target_max_bitrate_kbps: 20000,
                    display_index: 0,
                    enable_hdr10: false,
                    enable_duplex_mic: false,
                    target_supports_vsp1: true,
                    easytier_pipe_json: String::new(),
                },
                &host_fp,
                true,
                || panic!("WebView must NOT close when -409 aborts pre-STAGE_READY"),
            )
            .await;
        assert_eq!(st_loop.phase, StageLifecyclePhase::SelfLoopbackBlocked);
        assert_eq!(st_loop.last_exit_code, -409);

        let st_pin = sup
            .launch_stage_session(
                StageLaunchRequest {
                    target_endpoint: "192.168.1.88:47999".into(),
                    client_ed25519_pubkey_hex: String::new(),
                    client_pkcs8_hex: "secret_key_to_wipe".into(),
                    pinned_server_ed25519_hex: "invalid".into(),
                    app_id: 1,
                    width: 1920,
                    height: 1080,
                    fps_x100: 6000,
                    target_max_bitrate_kbps: 20000,
                    display_index: 0,
                    enable_hdr10: false,
                    enable_duplex_mic: false,
                    target_supports_vsp1: true,
                    easytier_pipe_json: String::new(),
                },
                &host_fp,
                true,
                || panic!("WebView must NOT close when -403 aborts pre-STAGE_READY"),
            )
            .await;
        assert_eq!(st_pin.phase, StageLifecyclePhase::SecurityPinRejected);
        assert_eq!(st_pin.last_exit_code, -403);

        assert!(encode_ipc_frame(b"{}").is_ok());
        let ipc = HostIpcClient::new("/nonexistent/test/ctrl.sock");
        let before = ipc.call_or_shadow("host.get_config", json!({})).await;
        let err = ipc
            .call_live_mutation(
                "host.save_config",
                json!({ "config": { "vsp_quic_port": 90, "easytier_listener_port": 65535 } }),
            )
            .await
            .expect_err("offline host.save_config must fail instead of faking shadow success");
        assert!(!err.is_empty());
        let after = ipc.call_or_shadow("host.get_config", json!({})).await;
        assert_eq!(after["vsp_quic_port"], before["vsp_quic_port"]);
        assert_eq!(
            after["easytier_listener_port"],
            before["easytier_listener_port"]
        );
    }
}
