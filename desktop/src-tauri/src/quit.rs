//! The request may arrive while the tray owns no webview. Keep a single
//! outstanding confirmation until the lobby answers or closes.
use std::sync::Mutex;

#[derive(Default)]
pub struct ExitRequests(Mutex<ExitState>);

#[derive(Default)]
struct ExitState {
    sequence: u32,
    pending: Option<(u32, bool)>,
}

#[derive(PartialEq, Eq, Debug)]
enum Action {
    None,
    RestoreTray,
    Quit,
}

impl ExitRequests {
    fn ask(&self, from_tray_only: bool) -> u32 {
        let mut state = self.0.lock().expect("exit request mutex");
        if let Some((id, _)) = state.pending {
            return id;
        }
        state.sequence = state.sequence.wrapping_add(1).max(1);
        let id = state.sequence;
        state.pending = Some((id, from_tray_only));
        id
    }

    fn current(&self) -> Option<u32> {
        self.0
            .lock()
            .expect("exit request mutex")
            .pending
            .map(|(id, _)| id)
    }

    pub fn clear(&self) {
        self.0.lock().expect("exit request mutex").pending = None;
    }

    fn answer(&self, token: u32, confirmed: bool) -> Action {
        let mut state = self.0.lock().expect("exit request mutex");
        let Some((id, from_tray_only)) = state.pending else {
            return Action::None;
        };
        if token != id {
            return Action::None;
        }
        state.pending = None;
        if confirmed {
            Action::Quit
        } else if from_tray_only {
            Action::RestoreTray
        } else {
            Action::None
        }
    }
}

#[cfg(feature = "desktop-shell")]
pub mod commands {
    use super::Action;
    use crate::AppDaemonState;
    use crate::win_gate::tauri_shell::{
        LOBBY_WINDOW_LABEL, destroy_lobby_webview_to_zero_ram, open_or_focus_lobby_webview,
    };
    use tauri::{AppHandle, Emitter, Manager, State};

    pub fn ask(app: &AppHandle) -> Result<u32, String> {
        let state = app.state::<AppDaemonState>();
        if state.win_gate.is_explicit_quit_requested() {
            return Ok(0);
        }
        let token = state
            .exit_requests
            .ask(app.get_webview_window(LOBBY_WINDOW_LABEL).is_none());
        if let Err(error) = open_or_focus_lobby_webview(app) {
            state.exit_requests.clear();
            return Err(error);
        }
        // Existing windows receive the event. A new window may not have a
        // listener yet, so it also reads the pending token on mount.
        let _ = app.emit_to(LOBBY_WINDOW_LABEL, "vvremote://confirm-exit", token);
        Ok(token)
    }

    #[tauri::command]
    pub fn request_desktop_exit(app: AppHandle) -> Result<u32, String> {
        ask(&app)
    }

    #[tauri::command]
    pub fn pending_desktop_exit(state: State<'_, AppDaemonState>) -> Option<u32> {
        state.exit_requests.current()
    }

    #[tauri::command]
    pub fn answer_desktop_exit(
        window: tauri::WebviewWindow,
        app: AppHandle,
        state: State<'_, AppDaemonState>,
        token: u32,
        confirmed: bool,
    ) {
        if window.label() != LOBBY_WINDOW_LABEL || state.win_gate.is_explicit_quit_requested() {
            return;
        }
        match state.exit_requests.answer(token, confirmed) {
            Action::None => {}
            Action::RestoreTray => destroy_lobby_webview_to_zero_ram(&app),
            Action::Quit => {
                state.win_gate.request_explicit_quit();
                tauri::async_runtime::spawn(async move {
                    let state = app.state::<AppDaemonState>();
                    #[cfg(target_os = "macos")]
                    state.host_daemon_sup.stop_macos_host(&state.host_ipc).await;
                    state.host_daemon_sup.shutdown_all_daemons().await;
                    app.exit(0);
                });
            }
        }
    }
}

#[test]
fn tray_exit_is_reversible_and_confirmation_is_one_shot() {
    let requests = ExitRequests::default();
    assert_eq!(requests.answer(0, true), Action::None);
    let a = requests.ask(true);
    assert_eq!(requests.ask(false), a);
    assert_eq!(requests.current(), Some(a));
    assert_eq!(requests.answer(a, false), Action::RestoreTray);
    let b = requests.ask(false);
    assert_eq!(requests.answer(a, true), Action::None);
    assert_eq!(requests.answer(b, false), Action::None);
    let c = requests.ask(true);
    requests.clear();
    assert_eq!(requests.answer(c, true), Action::None);
    let d = requests.ask(false);
    assert_eq!(requests.answer(d, true), Action::Quit);
    assert_eq!(requests.answer(d, true), Action::None);
}
