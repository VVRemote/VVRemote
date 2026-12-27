//! Native OS system tray (`TrayMgr`, `unified-desktop-ui-fusion-architecture.md` §3.1 & §4.2):
//! Remains responsive at `< 8 MB` even when `lobby` WebView is destroyed (`0 MB`) or while a
//! 4K 240Hz `vv-stage-worker` fullscreen controller session is active!

#[cfg(feature = "desktop-shell")]
pub mod tauri_tray {
    use serde_json::json;
    use tauri::menu::{MenuBuilder, MenuItemBuilder, PredefinedMenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    use tauri::{AppHandle, Manager};

    use crate::win_gate::tauri_shell::open_or_focus_lobby_webview;
    use crate::AppDaemonState;

    pub const MENU_OPEN_LOBBY: &str = "open_lobby";
    pub const MENU_CHECK_UPDATE: &str = "check_or_open_update";
    pub const MENU_TOGGLE_CURTAIN: &str = "toggle_privacy_curtain";
    pub const MENU_PAUSE_INPUT: &str = "toggle_pause_input";
    pub const MENU_KICK_CLIENT: &str = "kick_active_client";
    pub const MENU_RESTART: &str = "restart_application";
    pub const MENU_QUIT_ALL: &str = "quit_all";

    fn opens_workbench(button: MouseButton, state: MouseButtonState) -> bool {
        matches!((button, state), (MouseButton::Left, MouseButtonState::Up))
    }

    #[test]
    fn only_left_release_opens_the_workbench() {
        assert!(opens_workbench(MouseButton::Left, MouseButtonState::Up));
        assert!(!opens_workbench(MouseButton::Left, MouseButtonState::Down));
        assert!(!opens_workbench(MouseButton::Right, MouseButtonState::Up));
        assert!(!opens_workbench(MouseButton::Right, MouseButtonState::Down));
        assert!(!opens_workbench(MouseButton::Middle, MouseButtonState::Up));
    }

    type Label = fn() -> &'static str;
    struct TrayLabels {
        items: Vec<(tauri::menu::MenuItem<tauri::Wry>, Label)>,
        update_item: tauri::menu::MenuItem<tauri::Wry>,
    }

    fn tray_update_texts(app: &AppHandle) -> (String, String) {
        let st = app.state::<AppDaemonState>();
        if let Some(rep) = st
            .update_cache
            .latest_unignored_update(st.store.updater_preferences())
        {
            let item = crate::ui_language::tray_update_ready(&rep.latest_version);
            let tip = format!("{} · {}", crate::ui_language::app_name(), item);
            (item, tip)
        } else {
            (
                crate::ui_language::tray_check_update().to_string(),
                crate::ui_language::app_name().to_string(),
            )
        }
    }

    pub fn refresh_labels(app: &AppHandle) -> Result<(), String> {
        // Updating existing items also works with Linux indicator backends
        // that cannot replace a menu after installation.
        let Some(labels) = app.try_state::<TrayLabels>() else {
            return Ok(());
        };
        for (item, label) in &labels.items {
            item.set_text(label()).map_err(|e| e.to_string())?;
        }
        let (update_label, tooltip) = tray_update_texts(app);
        labels
            .update_item
            .set_text(&update_label)
            .map_err(|e| e.to_string())?;
        #[cfg(not(any(windows, target_os = "macos")))]
        let _ = tooltip;
        #[cfg(any(windows, target_os = "macos"))]
        if let Some(tray) = app.tray_by_id("vvremote-main-tray") {
            tray.set_tooltip(Some(&tooltip)).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn install_system_tray(app: &AppHandle) -> Result<(), String> {
        let open_item = MenuItemBuilder::with_id(MENU_OPEN_LOBBY, crate::ui_language::open_window())
            .build(app)
            .map_err(|e| e.to_string())?;
        let (init_update_label, init_tooltip) = tray_update_texts(app);
        let update_item = MenuItemBuilder::with_id(MENU_CHECK_UPDATE, &init_update_label)
            .build(app)
            .map_err(|e| e.to_string())?;
        #[cfg(windows)]
        let curtain_item = MenuItemBuilder::with_id(MENU_TOGGLE_CURTAIN, crate::ui_language::toggle_curtain())
            .build(app)
            .map_err(|e| e.to_string())?;
        let pause_item = MenuItemBuilder::with_id(MENU_PAUSE_INPUT, crate::ui_language::toggle_input())
            .build(app)
            .map_err(|e| e.to_string())?;
        let kick_item = MenuItemBuilder::with_id(MENU_KICK_CLIENT, crate::ui_language::disconnect())
            .build(app)
            .map_err(|e| e.to_string())?;
        let sep = PredefinedMenuItem::separator(app).map_err(|e| e.to_string())?;
        let restart_item = MenuItemBuilder::with_id(MENU_RESTART, crate::ui_language::restart())
            .build(app)
            .map_err(|e| e.to_string())?;
        let quit_item = MenuItemBuilder::with_id(MENU_QUIT_ALL, crate::ui_language::quit())
            .build(app)
            .map_err(|e| e.to_string())?;

        let menu = MenuBuilder::new(app).items(&[&open_item, &update_item]);
        #[cfg(windows)]
        let menu = menu.item(&curtain_item);
        let menu = menu
            .items(&[&pause_item, &kick_item, &sep, &restart_item, &quit_item])
            .build()
            .map_err(|e| e.to_string())?;

        let builder = TrayIconBuilder::with_id("vvremote-main-tray")
            .icon(crate::interface_icon().map_err(|e| e.to_string())?)
            .tooltip(&init_tooltip)
            .menu(&menu)
            .show_menu_on_left_click(false)
            .on_tray_icon_event(|tray, event| {
                if let TrayIconEvent::Click { button, button_state, .. } = event
                    && opens_workbench(button, button_state)
                {
                    let _ = open_or_focus_lobby_webview(tray.app_handle());
                }
            })
            .on_menu_event(|app_handle, event| {
                handle_tray_menu_action(app_handle, event.id().as_ref());
            });

        builder.build(app).map_err(|e| e.to_string())?;
        use crate::ui_language as ui;
        app.manage(TrayLabels {
            items: vec![
                (open_item, ui::open_window),
                #[cfg(windows)]
                (curtain_item, ui::toggle_curtain),
                (pause_item, ui::toggle_input),
                (kick_item, ui::disconnect),
                (restart_item, ui::restart),
                (quit_item, ui::quit),
            ],
            update_item,
        });
        Ok(())
    }

    fn handle_tray_menu_action(app: &AppHandle, action_id: &str) {
        match action_id {
            MENU_OPEN_LOBBY => {
                let _ = open_or_focus_lobby_webview(app);
            }
            MENU_CHECK_UPDATE => {
                let _ = open_or_focus_lobby_webview(app);
                let app_clone = app.clone();
                tauri::async_runtime::spawn(async move {
                    let st = app_clone.state::<AppDaemonState>();
                    if st.stage_sup.status().active_worker_pid.is_none() {
                        let _ = crate::update_precheck::refresh_once(&app_clone, true, None).await;
                    }
                });
            }
            MENU_TOGGLE_CURTAIN => {
                let app_clone = app.clone();
                tauri::async_runtime::spawn(async move {
                    let st = app_clone.state::<AppDaemonState>();
                    let cur = st.host_ipc.call_or_shadow("host.get_status", json!({})).await;
                    let active = cur
                        .get("privacy_curtain_active")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let _ = st
                        .host_ipc
                        .call_or_shadow("host.set_privacy_curtain", json!({ "enabled": !active }))
                        .await;
                    crate::ui_events::emit_sync(&app_clone, "host");
                });
            }
            MENU_PAUSE_INPUT => {
                let app_clone = app.clone();
                tauri::async_runtime::spawn(async move {
                    let st = app_clone.state::<AppDaemonState>();
                    let cur = st.host_ipc.call_or_shadow("host.get_status", json!({})).await;
                    let paused = cur
                        .get("input_paused")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let _ = st
                        .host_ipc
                        .call_or_shadow("host.set_pause_input", json!({ "paused": !paused }))
                        .await;
                    crate::ui_events::emit_sync(&app_clone, "host");
                });
            }
            MENU_KICK_CLIENT => {
                let app_clone = app.clone();
                tauri::async_runtime::spawn(async move {
                    let st = app_clone.state::<AppDaemonState>();
                    let _ = st
                        .host_ipc
                        .call_or_shadow("host.kick_session", json!({ "reason": "tray_kick" }))
                        .await;
                    crate::ui_events::emit_sync(&app_clone, "host");
                });
            }
            MENU_RESTART => {
                let st = app.state::<AppDaemonState>();
                if st.win_gate.is_explicit_quit_requested() { return; }
                #[cfg(target_os = "macos")]
                {
                    let app_clone = app.clone();
                    tauri::async_runtime::spawn(async move {
                        let st = app_clone.state::<AppDaemonState>();
                        if st.win_gate.is_explicit_quit_requested() { return; }
                        let busy = st.host_ipc.call_raw_ipc("host.get_status", json!({})).await
                            .ok()
                            .and_then(|v| v.get("client_connected").and_then(|b| b.as_bool()))
                            .unwrap_or(false);
                        if !busy {
                            st.host_daemon_sup.stop_macos_host(&st.host_ipc).await;
                            st.host_daemon_sup.shutdown_all_daemons();
                        }
                        match std::env::current_exe().and_then(|path| {
                            std::process::Command::new(path).arg("--relaunch-workbench").spawn()
                        }) {
                            Ok(_) => {
                                st.win_gate.request_explicit_quit();
                                if busy { st.host_daemon_sup.detach_for_relaunch(); }
                                app_clone.exit(0);
                            }
                            Err(error) => {
                                eprintln!("Unable to restart VV Remote: {error}");
                                let _ = open_or_focus_lobby_webview(&app_clone);
                            }
                        }
                    });
                }
                // Never replay --connect, credentials, silent startup or installer arguments.
                // The replacement waits for the single-instance guard before starting Tauri.
                #[cfg(not(target_os = "macos"))]
                match std::env::current_exe().and_then(|path| {
                    std::process::Command::new(path).arg("--relaunch-workbench").spawn()
                }) {
                    Ok(_) => {
                        st.win_gate.request_explicit_quit();
                        st.host_daemon_sup.detach_for_relaunch();
                        app.exit(0);
                    }
                    Err(error) => {
                        eprintln!("Unable to restart VV Remote: {error}");
                        let _ = open_or_focus_lobby_webview(app);
                    }
                }
            }
            MENU_QUIT_ALL => {
                if let Err(error) = crate::quit::commands::ask(app) {
                    eprintln!("Cannot open exit confirmation: {error}");
                }
            }
            _ => {}
        }
    }
}
