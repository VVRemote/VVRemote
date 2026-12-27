//! Non-evicting, pinned remote terminal sessions (`ALPN_VIBE_TERMINAL` / `vsp.terminal.v1`)
//! for the desktop workbench, mirroring `controller_files.rs`.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::sync::Mutex;
use vibe_quic_core::terminal_client::{StandaloneTerminalSession, TerminalWriter};

struct ActiveTerminalSession {
    session: StandaloneTerminalSession,
    writer: Arc<Mutex<TerminalWriter>>,
    reader_task: tokio::task::JoinHandle<()>,
}

/// Manages active controller-side remote terminal sessions stored in `AppDaemonState`.
#[derive(Default)]
pub struct TerminalSessionManager {
    next_id: AtomicU64,
    sessions: Arc<Mutex<HashMap<String, ActiveTerminalSession>>>,
}

impl TerminalSessionManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn next_session_id(&self) -> String {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        format!("term-{id}")
    }

    pub async fn active_count(&self) -> usize {
        self.sessions.lock().await.len()
    }

    pub async fn write(&self, session_id: &str, bytes: &[u8]) -> Result<(), String> {
        let writer = {
            let guard = self.sessions.lock().await;
            guard
                .get(session_id)
                .map(|s| Arc::clone(&s.writer))
                .ok_or_else(|| crate::ui_language::terminal_not_found().to_string())?
        };
        let mut w = writer.lock().await;
        w.send_data(bytes).await
    }

    pub async fn resize(&self, session_id: &str, cols: u16, rows: u16) -> Result<(), String> {
        let writer = {
            let guard = self.sessions.lock().await;
            guard
                .get(session_id)
                .map(|s| Arc::clone(&s.writer))
                .ok_or_else(|| crate::ui_language::terminal_not_found().to_string())?
        };
        let mut w = writer.lock().await;
        w.resize(cols, rows).await
    }

    pub async fn close(&self, session_id: &str) -> Result<(), String> {
        let removed = self.sessions.lock().await.remove(session_id);
        if let Some(active) = removed {
            {
                let mut w = active.writer.lock().await;
                let _ = w.close().await;
            }
            active.session.close();
            active.reader_task.abort();
        }
        Ok(())
    }

    pub async fn close_all(&self) {
        let drained: Vec<ActiveTerminalSession> = {
            let mut guard = self.sessions.lock().await;
            guard.drain().map(|(_, v)| v).collect()
        };
        for active in drained {
            if let Ok(mut w) = active.writer.try_lock() {
                let _ = tokio::time::timeout(Duration::from_millis(200), w.close()).await;
            }
            active.session.close();
            active.reader_task.abort();
        }
    }
}

#[cfg(feature = "desktop-shell")]
async fn connect(
    state: &crate::AppDaemonState,
    device: &str,
) -> Result<StandaloneTerminalSession, String> {
    use vibe_quic_core::controller_route::ControllerRoute;
    use vibe_quic_core::crypto_pair::hex_decode_32;

    let saved = state.store.saved_hosts();
    let card = saved
        .iter()
        .find(|h| h.device_id == device && h.paired && !h.is_self_host)
        .ok_or_else(|| crate::ui_language::choose_paired().to_string())?;
    let pk = hex_decode_32(&card.ed25519_pubkey_hex)
        .map_err(|_| crate::ui_language::invalid_identity().to_string())?;
    let identity = state.store.controller_identity();
    let endpoint = state
        .stage_sup
        .peers
        .fleet_for_store(&state.store)
        .await?
        .into_iter()
        .find(|h| {
            h.paired
                && !h.is_self_host
                && (h.device_id == device
                    || h.ed25519_pubkey_hex
                        .eq_ignore_ascii_case(&card.ed25519_pubkey_hex))
        })
        .map(|h| h.endpoint)
        .unwrap_or_else(|| card.endpoint.clone());
    let address = crate::controller_net::resolve_endpoint(&endpoint).await?;
    tokio::time::timeout(
        Duration::from_secs(5),
        StandaloneTerminalSession::connect(address, identity, pk, ControllerRoute::current()?),
    )
    .await
    .map_err(|_| crate::ui_language::terminal_timeout().to_string())?
}

#[cfg(feature = "desktop-shell")]
#[tauri::command]
pub async fn open_remote_terminal(
    app: tauri::AppHandle,
    device_id: String,
    cols: u16,
    rows: u16,
    state: tauri::State<'_, crate::AppDaemonState>,
) -> Result<serde_json::Value, String> {
    use crate::ui_events::{
        TerminalDataPayload, TerminalExitPayload, emit_terminal_data, emit_terminal_exit,
    };
    use vibe_quic_core::terminal_client::TerminalEvent;

    let session = connect(&state, &device_id).await?;
    let (writer, mut reader) =
        tokio::time::timeout(Duration::from_secs(5), session.open_shell(cols, rows))
            .await
            .map_err(|_| {
                session.close();
                crate::ui_language::terminal_timeout().to_string()
            })?
            .inspect_err(|_| session.close())?;

    let session_id = state.terminals.next_session_id();
    let sid_for_task = session_id.clone();
    let dev_for_task = device_id.clone();
    let sessions_map = Arc::clone(&state.terminals.sessions);
    let reader_task = tokio::spawn(async move {
        let mut exit_code: Option<i32> = None;
        let mut error: Option<String> = None;
        loop {
            match reader.recv_event().await {
                Ok(Some(TerminalEvent::Data(data))) => {
                    if !data.is_empty() {
                        emit_terminal_data(
                            &app,
                            &TerminalDataPayload {
                                session_id: sid_for_task.clone(),
                                device_id: dev_for_task.clone(),
                                data,
                            },
                        );
                    }
                }
                Ok(Some(TerminalEvent::Closed(code))) => {
                    exit_code = Some(code);
                    break;
                }
                Ok(Some(TerminalEvent::Error(msg))) => {
                    error = Some(msg);
                    break;
                }
                Ok(None) => break,
                Err(e) => {
                    error = Some(e);
                    break;
                }
            }
        }
        sessions_map.lock().await.remove(&sid_for_task);
        emit_terminal_exit(
            &app,
            &TerminalExitPayload {
                session_id: sid_for_task,
                device_id: dev_for_task,
                exit_code,
                error,
            },
        );
    });

    state.terminals.sessions.lock().await.insert(
        session_id.clone(),
        ActiveTerminalSession {
            session,
            writer: Arc::new(Mutex::new(writer)),
            reader_task,
        },
    );

    Ok(serde_json::json!({
        "ok": true,
        "session_id": session_id,
    }))
}

#[cfg(feature = "desktop-shell")]
#[tauri::command]
pub async fn write_remote_terminal(
    session_id: String,
    data: String,
    state: tauri::State<'_, crate::AppDaemonState>,
) -> Result<(), String> {
    state.terminals.write(&session_id, data.as_bytes()).await
}

#[cfg(feature = "desktop-shell")]
#[tauri::command]
pub async fn resize_remote_terminal(
    session_id: String,
    cols: u16,
    rows: u16,
    state: tauri::State<'_, crate::AppDaemonState>,
) -> Result<(), String> {
    state.terminals.resize(&session_id, cols, rows).await
}

#[cfg(feature = "desktop-shell")]
#[tauri::command]
pub async fn close_remote_terminal(
    session_id: String,
    state: tauri::State<'_, crate::AppDaemonState>,
) -> Result<(), String> {
    state.terminals.close(&session_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn terminal_session_manager_ids_and_missing_session_errors() {
        let mgr = TerminalSessionManager::new();
        assert_eq!(mgr.active_count().await, 0);
        assert_eq!(mgr.next_session_id(), "term-1");
        assert_eq!(mgr.next_session_id(), "term-2");
        assert!(mgr.write("term-999", b"ls\n").await.is_err());
        assert!(mgr.resize("term-999", 80, 24).await.is_err());
        assert!(mgr.close("term-999").await.is_ok());
    }
}
