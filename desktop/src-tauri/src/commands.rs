//! Tauri IPC Commands bridging `L1` React 19 Workbench <-> `L2` (`StageSup` + `HostRPC` + `WinGate` + `vibe-quic-core`).

#[cfg(feature = "desktop-shell")]
pub mod tauri_commands {
    use serde_json::{Value, json};
    use tauri::{AppHandle, State};

    use crate::AppDaemonState;
    use crate::autostart::{AutostartStatus, autostart_status};
    use crate::host_audio_driver::{
        HostAudioDriverInstallResult, install_valve_virtual_audio_driver,
        audio_status_from_diagnostics,
    };
    use crate::controller_net::{
        PickedFileEntry, is_endpoint_owned_by_local_machine,
        pair_with_remote_vsp_host, pick_native_directory_dialog, pick_native_files_dialog,
        pick_native_folder_for_transfer,
        pull_clipboard_from_remote_host, push_clipboard_to_remote_host, send_ime_to_remote_host,
        upload_file_to_remote_host,
    };
    use crate::fleet_discovery::{
        EasyTierUriValidationReport, FleetDeviceCard, FleetRouteBadge, NatDiagnosticsReport,
        RemoteAppTile, WakeOnLanDispatchResult, broadcast_wake_on_lan_magic_packet,
        validate_easytier_bootstrap_uris,
    };
    use crate::stage_supervisor::{
        StageLaunchRequest, StageSupervisorStatus, build_direct_connect_shortcut_command,
    };
    use crate::win_gate::tauri_shell::{
        destroy_lobby_webview_to_zero_ram, open_or_focus_lobby_webview,
    };

    fn resolve_pinned_pubkey(
        state: &AppDaemonState,
        endpoint: &str,
        explicit_hex: Option<String>,
    ) -> String {
        if let Some(hex) = explicit_hex {
            let trimmed = hex.trim();
            if trimmed.len() == 64 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
                return if state.store.is_paired_pubkey(trimmed) {
                    trimmed.to_ascii_lowercase()
                } else {
                    String::new()
                };
            }
        }
        state
            .store
            .saved_hosts()
            .into_iter()
            .find(|c| c.paired && c.endpoint == endpoint && c.ed25519_pubkey_hex.len() == 64)
            .map(|c| c.ed25519_pubkey_hex)
            .or_else(|| state.stage_sup.peers.resolve_known_pubkey_by_endpoint(endpoint))
            .filter(|key| state.store.is_paired_pubkey(key))
            .unwrap_or_default()
    }

    #[tauri::command]
    pub async fn ensure_local_host_daemon(state: State<'_, AppDaemonState>) -> Result<Value, String> {
        let online = state.host_daemon_sup.force_start(&state.host_ipc).await;
        let host_status = state.host_ipc.call_or_shadow("host.get_status", json!({})).await;
        Ok(json!({
            "online": online,
            "host_status": host_status,
        }))
    }

    #[tauri::command]
    pub async fn get_host_runtime_poll(
        include_diagnostics: Option<bool>,
        state: State<'_, AppDaemonState>,
    ) -> Result<Value, String> {
        let runtime = state.host_ipc.runtime_snapshot(include_diagnostics.unwrap_or(false)).await;
        Ok(json!({
            "host_status": runtime.status,
            "paired_clients": runtime.clients,
            "host_diagnostics": runtime.diagnostics,
            "telemetry": runtime.telemetry,
            "stage_status": state.stage_sup.status(),
        }))
    }

    #[tauri::command]
    pub async fn get_workbench_bootstrap(state: State<'_, AppDaemonState>) -> Result<Value, String> {
        let ipc = &state.host_ipc;
        let ((runtime, host_config, apps), autostart) = tokio::join!(
            async {
                let _ = state.host_daemon_sup.ensure_running(ipc).await;
                tokio::join!(
                    ipc.runtime_snapshot(true),
                    ipc.call_or_shadow("host.get_config", json!({})),
                    ipc.call_or_shadow("host.list_apps", json!({})),
                )
            },
            autostart_status(None),
        );
        let host_status = runtime.status;
        let local_fp = host_status
            .get("host_ed25519_pubkey_hex")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let local_quic_port = host_status
            .get("quic_bound_port")
            .and_then(Value::as_u64)
            .unwrap_or(0) as u16;
        let mapped_wan = host_status
            .get("mapped_wan_endpoint")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        let background_checks = state.network.background_checks();
        let auto_nat = background_checks && matches!(
            vibe_quic_core::controller_route::ControllerRoute::current(),
            Ok(vibe_quic_core::controller_route::ControllerRoute::System));
        let default_dl_dir = state.store.download_dir();

        // The first paint uses local state. LAN discovery and direct route checks
        // are separate, cancellable-by-generation workbench calls.
        let peers = &state.stage_sup.peers;
        peers.note_host(&local_fp, local_quic_port);
        let host_diagnostics = runtime.diagnostics.unwrap_or_else(|| json!({
            "udp_quic_listening": false, "quic_bound_port": 0, "lan_ip": "127.0.0.1",
            "mapped_wan_endpoint": "", "hw_encoder": crate::ui_language::service_stopped(), "capture_backend": "offline",
            "easytier_running": false, "download_dir": default_dl_dir, "received_files": [],
        }));

        let cached_report = state.cached_nat.lock().ok()
            .and_then(|cache| cache.as_ref().map(|(_, report)| report.clone()));
        let nat = cached_report.unwrap_or(NatDiagnosticsReport {
            nat_tier_code: 0,
            nat_tier_label: if auto_nat { crate::ui_language::probing() } else { crate::ui_language::not_tested() }.into(),
            detected_port_stride: 0,
            punch_strategy: if auto_nat { crate::ui_language::detect_nat() }
                else { crate::ui_language::manual_check() }.into(),
            upnp_pcp_status: if mapped_wan.is_empty() {
                crate::ui_language::gateway_pending().into()
            } else {
                crate::ui_language::gateway_mapped(&mapped_wan)
            },
            ipv6_global_available: false,
            fallback_recommended: false,
            recommended_transport_mode: None,
        });
        let (fleet, host_audio_driver) = tokio::join!(
            peers.fleet_for_store(&state.store),
            audio_status_from_diagnostics(&host_diagnostics),
        );

        Ok(crate::bootstrap_payload::build_workbench_bootstrap_payload(
            crate::bootstrap_payload::WorkbenchBootstrapInputs {
                ipc_endpoint: state.host_ipc.endpoint_path().to_string(),
                host_status,
                host_config,
                host_diagnostics,
                host_audio_driver,
                paired_clients: runtime.clients,
                host_apps: apps.get("apps").cloned().unwrap_or_else(|| json!([])),
                telemetry: runtime.telemetry,
                fleet,
                controller_profiles: json!(state.store.profiles()),
                p2p_prewarm: background_checks,
                wol_macs: json!(state.store.wol_macs()),
                default_download_dir: default_dl_dir,
                controller_ed25519_pubkey_hex: state.store.controller_record().ed25519_pubkey_hex.clone(),
                nat_diagnostics: nat,
                stage_status: state.stage_sup.status(),
                autostart,
            },
        ))
    }

    #[tauri::command]
    pub async fn save_controller_settings(
        host_key: Option<String>,
        settings: Value,
        state: State<'_, AppDaemonState>,
    ) -> Result<(), crate::ui_error::UiErrorPayload> {
        state
            .store
            .write(move |s| s.update_profile(host_key.as_deref(), settings))
            .await
            .and_then(|r| r)
            .map_err(crate::ui_error::UiErrorPayload::settings_save_failed)
    }

    #[tauri::command]
    pub async fn register_remote_host(
        display_name: String,
        endpoint: String,
        ed25519_pubkey_hex: String,
        state: State<'_, AppDaemonState>,
    ) -> Result<FleetDeviceCard, String> {
        let ep = endpoint.trim().to_string();
        let fp = ed25519_pubkey_hex.trim().to_ascii_lowercase();
        if ep.is_empty() {
            return Err(crate::ui_language::empty_endpoint().into());
        }
        let ep = tokio::task::spawn_blocking(move || {
            if is_endpoint_owned_by_local_machine(&ep, 0) {
                return Err(crate::ui_language::self_host().to_string());
            }
            Ok(ep)
        }).await.map_err(|e| e.to_string())??;
        let has_valid_pin = fp.len() == 64 && fp.chars().all(|c| c.is_ascii_hexdigit());
        if !fp.is_empty() && !has_valid_pin {
            return Err(crate::ui_language::public_key().into());
        }
        let dev_id = if has_valid_pin {
            format!("custom-{}", &fp[..12])
        } else {
            format!("unpaired-{}", ep.replace([':', '.', '[', ']'], "-"))
        };
        let card = FleetDeviceCard {
            device_id: dev_id,
            display_name: if display_name.trim().is_empty() {
                ep.clone()
            } else {
                display_name.trim().to_string()
            },
            os_family: "unknown".into(),
            endpoint: ep,
            ed25519_pubkey_hex: fp,
            route_badge: if has_valid_pin {
                FleetRouteBadge::P2pHolePunched
            } else {
                FleetRouteBadge::RelayPendingAuth
            },
            rtt_ms: 0,
            gpu_encoder: crate::ui_language::pending_handshake().into(),
            max_resolution: "1920x1080".into(),
            max_fps: 60,
            hdr10_capable: false,
            paired: has_valid_pin,
            is_self_host: false,
            connectable: has_valid_pin,
            apps: vec![RemoteAppTile {
                app_id: 1,
                title: crate::ui_language::full_desktop().into(),
                category: "desktop".into(),
                supports_hdr10: false,
                cmd: None,
            }],
        };
        let saved = state.store.write(move |store| {
            store.upsert_saved_host(card.clone());
            card
        }).await?;
        state.file_sessions.evict_endpoint(&saved.endpoint);
        if !saved.ed25519_pubkey_hex.is_empty() {
            state.file_sessions.evict_peer(&saved.ed25519_pubkey_hex);
        }
        Ok(saved)
    }

    #[tauri::command]
    pub async fn remove_remote_host(
        device_id: String,
        state: State<'_, AppDaemonState>,
    ) -> Result<Value, String> {
        let removed_card = state
            .store
            .saved_hosts()
            .into_iter()
            .find(|c| c.device_id == device_id);
        state.store.write(move |store| store.remove_saved_host(&device_id)).await??;
        state.stage_sup.peers.invalidate();
        if let Some(card) = removed_card {
            state.file_sessions.evict_peer(&card.ed25519_pubkey_hex);
            state.file_sessions.evict_endpoint(&card.endpoint);
        }
        Ok(json!({ "removed": true }))
    }

    #[tauri::command]
    pub async fn save_device_wol_mac(
        device_id: String,
        mac_address: String,
        state: State<'_, AppDaemonState>,
    ) -> Result<Value, String> {
        state.store.write(move |store| {
            store.set_device_wol_mac(&device_id, &mac_address);
            json!({ "ok": true, "device_id": device_id, "mac_address": mac_address.trim() })
        }).await
    }

    #[tauri::command]
    pub async fn send_wake_on_lan(
        mac_address: String, udp_port: Option<u16>,
    ) -> Result<WakeOnLanDispatchResult, String> {
        tokio::task::spawn_blocking(move ||
            broadcast_wake_on_lan_magic_packet(&mac_address, udp_port.unwrap_or(9))
        ).await.map_err(|e| e.to_string())
    }

    #[tauri::command]
    pub async fn host_set_enabled(
        enabled: bool,
        state: State<'_, AppDaemonState>,
    ) -> Result<Value, String> {
        if enabled {
            let _ = state.host_daemon_sup.force_start(&state.host_ipc).await;
        } else {
            let _ = state.host_daemon_sup.ensure_running(&state.host_ipc).await;
        }
        state
            .host_ipc
            .call_live_mutation("host.set_enabled", json!({ "enabled": enabled }))
            .await
    }

    #[tauri::command]
    pub async fn host_save_config(
        patch: Value,
        state: State<'_, AppDaemonState>,
    ) -> Result<Value, String> {
        let _ = state.host_daemon_sup.ensure_running(&state.host_ipc).await;
        let mesh_changed = patch.as_object().is_some_and(|fields| fields.keys().any(|k|
            k.starts_with("easytier") || k.starts_with("mesh")));
        let res = state
            .host_ipc
            .call_live_mutation("host.save_config", json!({ "config": patch }))
            .await?;
        state.stage_sup.peers.invalidate();
        if mesh_changed { state.file_sessions.close_all(); }
        if let Ok(mut nat) = state.cached_nat.lock() { *nat = None; }
        Ok(res)
    }

    #[tauri::command]
    pub async fn host_arm_pairing(
        high_entropy_qr: bool,
        host_hint: String,
        device_name: Option<String>,
        state: State<'_, AppDaemonState>,
    ) -> Result<Value, String> {
        let _ = state.host_daemon_sup.ensure_running(&state.host_ipc).await;
        state
            .host_ipc
            .call_live_mutation(
                "host.arm_pairing",
                json!({ "high_entropy_qr": high_entropy_qr, "host_hint": host_hint,
                        "device_name": device_name.unwrap_or_default().trim() }),
            )
            .await
    }

    #[tauri::command]
    pub async fn host_submit_controller_pin(
        pin: String,
        device_name: Option<String>,
        state: State<'_, AppDaemonState>,
    ) -> Result<Value, String> {
        let cleaned: String = pin.chars().filter(|c| c.is_ascii_digit()).collect();
        if cleaned.len() != 6 {
            return Err(crate::ui_language::enter_pin().into());
        }
        let _ = state.host_daemon_sup.ensure_running(&state.host_ipc).await;
        state
            .host_ipc
            .call_live_mutation("host.submit_controller_pin", json!({ "pin": cleaned, "device_name": device_name.unwrap_or_default().trim() }))
            .await
    }

    #[tauri::command]
    pub async fn host_rename_client(
        ed25519_pubkey_hex: String, device_name: String, state: State<'_, AppDaemonState>,
    ) -> Result<Value, String> {
        state.host_ipc.call_raw_ipc("host.rename_client", json!({
            "ed25519_pubkey_hex": ed25519_pubkey_hex, "device_name": device_name.trim(),
        })).await
    }

    #[tauri::command]
    pub async fn host_update_client_permissions(
        ed25519_pubkey_hex: String,
        permissions_mask: u32,
        state: State<'_, AppDaemonState>,
    ) -> Result<Value, String> {
        let _ = state.host_daemon_sup.ensure_running(&state.host_ipc).await;
        state
            .host_ipc
            .call_live_mutation(
                "host.update_client_permissions",
                json!({
                    "ed25519_pubkey_hex": ed25519_pubkey_hex,
                    "permissions_mask": permissions_mask
                }),
            )
            .await
    }

    #[tauri::command]
    pub async fn host_revoke_client(
        ed25519_pubkey_hex: String,
        state: State<'_, AppDaemonState>,
    ) -> Result<Value, String> {
        let _ = state.host_daemon_sup.ensure_running(&state.host_ipc).await;
        state
            .host_ipc
            .call_live_mutation(
                "host.revoke_client",
                json!({ "ed25519_pubkey_hex": ed25519_pubkey_hex }),
            )
            .await
    }

    #[tauri::command]
    pub async fn host_kick_active_session(
        state: State<'_, AppDaemonState>,
    ) -> Result<Value, String> {
        state
            .host_ipc
            .call_live_mutation("host.kick_session", json!({ "reason": "workbench_kick" }))
            .await
    }

    #[tauri::command]
    pub async fn host_set_pause_input(
        paused: bool,
        state: State<'_, AppDaemonState>,
    ) -> Result<Value, String> {
        state
            .host_ipc
            .call_live_mutation("host.set_pause_input", json!({ "paused": paused }))
            .await
    }

    #[tauri::command]
    pub async fn host_set_privacy_curtain(
        enabled: bool,
        state: State<'_, AppDaemonState>,
    ) -> Result<Value, String> {
        state
            .host_ipc
            .call_live_mutation("host.set_privacy_curtain", json!({ "enabled": enabled }))
            .await
    }

    #[tauri::command]
    pub async fn host_save_app(
        app_entry: Value,
        state: State<'_, AppDaemonState>,
    ) -> Result<Value, String> {
        let _ = state.host_daemon_sup.ensure_running(&state.host_ipc).await;
        state.host_ipc.call_live_mutation("host.save_app", app_entry).await
    }

    #[tauri::command]
    pub async fn host_delete_app(
        id: String,
        state: State<'_, AppDaemonState>,
    ) -> Result<Value, String> {
        let _ = state.host_daemon_sup.ensure_running(&state.host_ipc).await;
        state
            .host_ipc
            .call_live_mutation("host.delete_app", json!({ "id": id }))
            .await
    }

    #[tauri::command]
    pub async fn host_recover_virtual_display(
        mode: String,
        state: State<'_, AppDaemonState>,
    ) -> Result<Value, String> {
        state
            .host_ipc
            .call_live_mutation("host.recover_virtual_display", json!({ "mode": mode }))
            .await
    }

    #[tauri::command]
    pub async fn host_capture_preview(
        max_width: Option<u32>,
        max_height: Option<u32>,
        state: State<'_, AppDaemonState>,
    ) -> Result<Value, String> {
        let _ = state.host_daemon_sup.ensure_running(&state.host_ipc).await;
        match state
            .host_ipc
            .call_raw_ipc(
                "host.capture_preview",
                json!({
                    "max_width": max_width.unwrap_or(320),
                    "max_height": max_height.unwrap_or(180),
                }),
            )
            .await
        {
            Ok(val) => Ok(val),
            Err(err) => Ok(json!({ "ok": false, "error": err })),
        }
    }

    #[tauri::command]
    pub fn validate_easytier_uris(raw_uris: String) -> EasyTierUriValidationReport {
        validate_easytier_bootstrap_uris(&raw_uris)
    }

    #[tauri::command]
    pub fn generate_direct_shortcut(
        target_endpoint: String,
        pinned_server_ed25519_hex: String,
        app_id: u32,
    ) -> String {
        let exe = std::env::current_exe()
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| {
                if cfg!(windows) {
                    "vv-remote.exe".to_string()
                } else {
                    "vv-remote".to_string()
                }
            });
        build_direct_connect_shortcut_command(
            &exe,
            &target_endpoint,
            &pinned_server_ed25519_hex,
            app_id,
        )
    }

    #[tauri::command]
    pub async fn launch_controller_stage(
        mut request: StageLaunchRequest,
        app: AppHandle,
        state: State<'_, AppDaemonState>,
    ) -> Result<StageSupervisorStatus, String> {
        let rec = state.store.controller_record();
        if request.client_ed25519_pubkey_hex.is_empty() {
            request.client_ed25519_pubkey_hex = rec.ed25519_pubkey_hex.clone();
        }
        if request.client_pkcs8_hex.is_empty() {
            request.client_pkcs8_hex = rec.pkcs8_hex.clone();
        }
        if request.pinned_server_ed25519_hex.is_empty() {
            request.pinned_server_ed25519_hex =
                resolve_pinned_pubkey(&state, &request.target_endpoint, None);
        }
        let mut slot = match state.stage_sup.reserve_launch(&mut request) {
            Ok(slot) => slot,
            Err(status) => return Ok(status),
        };
        crate::ui_events::emit_sync(&app, "bootstrap");
        let (local_fp, host_cfg) = tokio::select! {
            biased;
            _ = slot.cancelled() => return Ok(state.stage_sup.status()),
            info = async {
                tokio::join!(
                    state.local_host_key(),
                    async {
                        if request.easytier_pipe_json.is_empty() {
                            Some(state.host_ipc.call_or_shadow("host.get_config", json!({})).await)
                        } else {
                            None
                        }
                    },
                )
            } => info,
        };
        if let Some(host_cfg) = host_cfg {
            request.easytier_pipe_json = crate::mesh_launch::stage_mesh(&host_cfg, &rec.display_name);
        }

        let app_for_ready = app.clone();
        let app_for_exit = app.clone();
        let outcome = state
            .stage_sup
            .start_reserved(
                slot,
                request,
                &local_fp,
                false,
                move |keep_workbench_open| {
                    if !keep_workbench_open {
                        destroy_lobby_webview_to_zero_ram(&app_for_ready);
                    } else {
                        crate::ui_events::emit_sync(&app_for_ready, "bootstrap");
                    }
                },
                move |is_last_session, _exit_code| {
                    use tauri::Manager;
                    let current = app_for_exit.state::<AppDaemonState>().stage_sup.status();
                    if is_last_session && current.should_reopen_lobby_webview() {
                        let _ = open_or_focus_lobby_webview(&app_for_exit);
                    }
                    crate::ui_events::emit_sync(&app_for_exit, "bootstrap");
                },
            )
            .await;

        crate::ui_events::emit_sync(&app, "bootstrap");
        Ok(outcome)
    }

    #[tauri::command]
    pub async fn set_keep_workbench_open(
        enabled: bool,
        app: AppHandle,
        state: State<'_, AppDaemonState>,
    ) -> Result<StageSupervisorStatus, String> {
        state
            .store
            .write(move |s| s.save_keep_workbench_open(enabled))
            .await??;
        let status = state.stage_sup.set_keep_workbench_open(enabled);
        crate::ui_events::emit_sync(&app, "bootstrap");
        Ok(status)
    }

    #[tauri::command]
    pub fn focus_stage_session(
        session_id: String,
        state: State<'_, AppDaemonState>,
    ) -> StageSupervisorStatus {
        let _ = state.stage_sup.focus_session(&session_id);
        state.stage_sup.status()
    }

    #[tauri::command]
    pub fn disconnect_stage_session(
        session_id: String,
        app: AppHandle,
        state: State<'_, AppDaemonState>,
    ) -> StageSupervisorStatus {
        let status = state.stage_sup.disconnect_session(&session_id);
        crate::ui_events::emit_sync(&app, "bootstrap");
        status
    }

    #[tauri::command]
    pub fn cancel_stage_launch(
        session_id: Option<String>,
        app: AppHandle,
        state: State<'_, AppDaemonState>,
    ) -> StageSupervisorStatus {
        let status = state.stage_sup.cancel_pending(session_id.as_deref());
        crate::ui_events::emit_sync(&app, "bootstrap");
        status
    }

    #[tauri::command]
    pub fn dismiss_stage_security_banner(
        state: State<'_, AppDaemonState>,
    ) -> StageSupervisorStatus {
        state.stage_sup.clear_security_banner();
        state.stage_sup.status()
    }

    #[tauri::command]
    pub async fn pair_remote_host(
        device_id: String,
        endpoint: String,
        pin_code: String,
        mesh_only: Option<bool>,
        state: State<'_, AppDaemonState>,
    ) -> Result<Value, String> {
        let _ = device_id;
        let rec = state.store.controller_record().clone();
        // The embedded network lives in the host daemon. A mesh invitation
        // must not send the pairing request to a same-numbered physical IP.
        let direct = if mesh_only.unwrap_or(false) {
            None
        } else {
            Some(pair_with_remote_vsp_host(
                &endpoint, &pin_code, state.store.controller_identity(), &rec.device_uuid, &rec.display_name,
            ).await)
        };
        match direct {
            Some(Ok(mut card)) => {
                state.stage_sup.peers.apply_discovered_platform(&mut card);
                let msg = crate::ui_language::paired(&card.ed25519_pubkey_hex[..12]);
                let card = state.store.write(move |s| s.save_verified_host(card)).await?;
                state.stage_sup.clear_security_banner();
                state.stage_sup.peers.invalidate();
                state.file_sessions.evict_peer(&card.ed25519_pubkey_hex);
                state.file_sessions.evict_endpoint(&card.endpoint);
                Ok(json!({
                    "ok": true,
                    "endpoint": card.endpoint,
                    "ed25519_pubkey_hex": card.ed25519_pubkey_hex,
                    "card": card,
                    "message": msg,
                }))
            }
            failed => {
                let maybe_uri = if pin_code.trim().starts_with("vsp://") {
                    Some(pin_code.trim().to_string())
                } else if endpoint.trim().starts_with("vsp://") {
                    Some(endpoint.trim().to_string())
                } else {
                    None
                };
                if let Some(uri) = maybe_uri
                    && let Ok(parsed) = vibe_quic_core::pake_pair::EnrollmentUri::parse(&uri)
                    && (!mesh_only.unwrap_or(false) || parsed.host_addr.parse::<std::net::SocketAddr>()
                        .is_ok_and(|ep| vibe_quic_core::transport_ula::is_easytier_virtual_ipv4(ep.ip())))
                    && let Ok(et_res) = state
                        .host_ipc
                        .call_raw_ipc(
                            "host.easytier_pair_remote",
                            json!({
                                "uri": uri,
                                "client_pkcs8_hex": rec.pkcs8_hex,
                                "device_uuid": rec.device_uuid,
                            }),
                        )
                        .await
                    && et_res.get("ok").and_then(Value::as_bool) == Some(true)
                {
                    let fp = et_res
                        .get("ed25519_pubkey_hex")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if fp == vibe_quic_core::crypto_pair::hex_encode(&parsed.pinned_server_ed25519) {
                        let parsed_ep = parsed.host_addr;
                        let ep = et_res
                            .get("endpoint")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .unwrap_or(&parsed_ep)
                            .to_string();
                        let name = et_res
                            .get("host_name")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .unwrap_or_else(|| ep.clone());
                        let mut card = FleetDeviceCard {
                            device_id: format!("paired-{}", &fp[..12]),
                            display_name: name,
                            os_family: "unknown".into(),
                            endpoint: ep.clone(),
                            ed25519_pubkey_hex: fp.clone(),
                            route_badge: FleetRouteBadge::P2pHolePunched,
                            rtt_ms: 0,
                            gpu_encoder: crate::ui_language::hardware_encoder().into(),
                            max_resolution: "3840x2160".into(),
                            max_fps: 120,
                            hdr10_capable: false,
                            paired: true,
                            is_self_host: false,
                            connectable: true,
                            apps: vec![RemoteAppTile {
                                app_id: 1,
                                title: crate::ui_language::full_desktop().into(),
                                category: "desktop".into(),
                                supports_hdr10: false,
                                cmd: None,
                            }],
                        };
                        state.stage_sup.peers.apply_discovered_platform(&mut card);
                        let card = state.store.write(move |s| s.save_verified_host(card)).await?;
                        state.stage_sup.clear_security_banner();
                        state.stage_sup.peers.invalidate();
                        state.file_sessions.evict_peer(&card.ed25519_pubkey_hex);
                        state.file_sessions.evict_endpoint(&card.endpoint);
                        return Ok(json!({
                            "ok": true,
                            "endpoint": ep,
                            "ed25519_pubkey_hex": fp,
                            "card": card,
                            "message": crate::ui_language::mesh_paired(&fp[..12]),
                        }));
                    }
                }
                let err = match failed {
                    Some(Err(err)) => err,
                    _ => crate::ui_error::UiErrorPayload::new("pair.meshUnavailable"),
                };
                Ok(json!({
                    "ok": false,
                    "message": err.localized_message(),
                    "error": err,
                }))
            }
        }
    }

    #[tauri::command]
    pub async fn send_remote_utf8_text(
        endpoint: String,
        text: String,
        pinned_ed25519_hex: Option<String>,
        state: State<'_, AppDaemonState>,
    ) -> Result<Value, String> {
        let pinned = resolve_pinned_pubkey(&state, &endpoint, pinned_ed25519_hex);
        match send_ime_to_remote_host(&endpoint, &pinned, &text, state.store.controller_identity())
            .await
        {
            Ok(bytes) => Ok(json!({
                "ok": true,
                "bytes_committed": bytes,
                "message": crate::ui_language::text_sent(&endpoint, &bytes),
            })),
            Err(err) => Ok(json!({
                "ok": false,
                "bytes_committed": 0,
                "message": err.localized_message(),
                "error": err,
            })),
        }
    }

    #[tauri::command]
    pub async fn queue_remote_file_transfer(
        endpoint: String,
        file_name: String,
        size_label: String,
        target_dir: String,
        source_path: Option<String>,
        pinned_ed25519_hex: Option<String>,
        state: State<'_, AppDaemonState>,
    ) -> Result<Value, String> {
        let _ = (size_label, target_dir);
        let raw_path = source_path.unwrap_or_default();
        if raw_path.trim().is_empty() {
            let err = crate::ui_error::UiErrorPayload::new("transfer.selectLocalFile");
            return Ok(json!({
                "ok": false,
                "file_name": file_name,
                "message": err.localized_message(),
                "error": err,
            }));
        }
        let pinned = resolve_pinned_pubkey(&state, &endpoint, pinned_ed25519_hex);
        match upload_file_to_remote_host(
            &endpoint,
            &pinned,
            &raw_path,
            state.store.controller_identity(),
            &state.file_sessions,
        )
        .await
        {
            Ok(res) => Ok(res),
            Err(err) => Ok(json!({
                "ok": false,
                "file_name": file_name,
                "message": err.localized_message(),
                "error": err,
            })),
        }
    }

    #[tauri::command]
    pub async fn push_remote_clipboard(
        endpoint: String,
        text: String,
        pinned_ed25519_hex: Option<String>,
        state: State<'_, AppDaemonState>,
    ) -> Result<Value, String> {
        let pinned = resolve_pinned_pubkey(&state, &endpoint, pinned_ed25519_hex);
        match push_clipboard_to_remote_host(
            &endpoint,
            &pinned,
            &text,
            state.store.controller_identity(),
        )
        .await
        {
            Ok(()) => Ok(json!({ "ok": true, "text": text })),
            Err(err) => Ok(json!({
                "ok": false,
                "text": text,
                "message": err.localized_message(),
                "error": err,
            })),
        }
    }

    #[tauri::command]
    pub async fn pull_remote_clipboard(
        endpoint: String,
        pinned_ed25519_hex: Option<String>,
        state: State<'_, AppDaemonState>,
    ) -> Result<Value, String> {
        let pinned = resolve_pinned_pubkey(&state, &endpoint, pinned_ed25519_hex);
        match pull_clipboard_from_remote_host(&endpoint, &pinned, state.store.controller_identity())
            .await
        {
            Ok(text) => Ok(json!({ "ok": true, "text": text })),
            Err(err) => Ok(json!({
                "ok": false,
                "text": "",
                "message": err.localized_message(),
                "error": err,
            })),
        }
    }

    #[tauri::command]
    pub async fn register_remote_custom_app(
        device_id: String,
        pinned_ed25519_hex: String,
        app_id: u32,
        title: String,
        cmd: String,
        state: State<'_, AppDaemonState>,
    ) -> Result<Value, String> {
        state.store.write(move |store| {
            store.register_remote_custom_app(&device_id, &pinned_ed25519_hex, app_id, title, cmd)
        }).await??;
        Ok(json!({ "ok": true, "app_id": app_id }))
    }

    #[tauri::command]
    pub async fn probe_mesh_nodes(
        device_id: Option<String>,
        state: State<'_, AppDaemonState>,
    ) -> Result<Value, String> {
        crate::controller_probe::probe_mesh(&state, device_id).await
    }

    #[tauri::command]
    pub async fn pick_transfer_directory(
        current_dir: String,
        state: State<'_, AppDaemonState>,
    ) -> Result<Value, String> {
        let init = if current_dir.trim().is_empty() {
            state.store.download_dir()
        } else {
            current_dir
        };
        if let Some(chosen) = pick_native_directory_dialog(init).await {
            // Selection only. Manual edits and native picks use the same
            // checked save_controller_settings + host_save_config path.
            Ok(json!({
                "ok": true,
                "cancelled": false,
                "path": chosen,
            }))
        } else {
            Ok(json!({
                "ok": false,
                "cancelled": true,
                "path": state.store.download_dir(),
            }))
        }
    }

    #[tauri::command]
    pub async fn pick_transfer_files() -> Result<Vec<PickedFileEntry>, String> {
        Ok(pick_native_files_dialog().await)
    }

    #[tauri::command]
    pub async fn pick_transfer_folder() -> Result<Option<PickedFileEntry>, String> {
        Ok(pick_native_folder_for_transfer().await)
    }

    #[tauri::command]
    pub async fn host_push_files_to_controller(
        paths: Vec<String>,
        state: State<'_, AppDaemonState>,
    ) -> Result<Value, String> {
        let cleaned: Vec<String> = paths
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if cleaned.is_empty() {
            return Ok(json!({ "ok": false, "message": crate::ui_language::no_selection() }));
        }
        let _ = state.host_daemon_sup.ensure_running(&state.host_ipc).await;
        match state
            .host_ipc
            .call_raw_ipc("host.push_files_to_client", json!({ "paths": cleaned }))
            .await
        {
            Ok(val) => Ok(val),
            Err(err) => Ok(json!({ "ok": false, "message": err })),
        }
    }

    #[tauri::command]
    pub async fn set_autostart_enabled(enabled: bool) -> Result<AutostartStatus, String> {
        autostart_status(Some(enabled)).await
    }

    #[tauri::command]
    pub async fn install_host_virtual_audio_driver(
        confirmed: bool,
        state: State<'_, AppDaemonState>,
    ) -> Result<HostAudioDriverInstallResult, String> {
        install_valve_virtual_audio_driver(confirmed, &state.host_ipc).await
    }
}
