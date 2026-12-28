//! One reservation per paired key, from IPC setup through worker exit.
//! Only the generation owning an entry may attach, report events or remove it.

use super::*;
use crate::fleet_discovery::FleetDeviceCard;
use std::fs::{File, OpenOptions, TryLockError};

// --connect intentionally bypasses the workbench's single-instance gate.
// Keep the inode in place. Unlinking it would allow two concurrent owners.
struct HostLock(File);

impl HostLock {
    fn acquire(path: &Path) -> Result<Self, &'static str> {
        let mut options = OpenOptions::new();
        options.create(true).read(true).write(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW).mode(0o600);
        }
        let file = options
            .open(path)
            .map_err(|_| crate::ui_language::start_player())?;
        match file.try_lock() {
            Ok(()) => Ok(Self(file)),
            Err(TryLockError::WouldBlock) => Err(crate::ui_language::stage_in_use()),
            Err(TryLockError::Error(_)) => Err(crate::ui_language::start_player()),
        }
    }
}

impl Drop for HostLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PlayerCommand {
    Idle,
    Focus,
    Quit,
}

pub(super) type PlayerControl = tokio::sync::watch::Sender<PlayerCommand>;

pub(super) struct Session {
    entry: StageSessionEntry,
    progress: Option<StageProgressInfo>,
    stop: oneshot::Sender<()>,
    // Installed only after this worker reports READY.
    control: Option<PlayerControl>,
    on_exit: Option<ExitCallback>,
    host_lock: Option<HostLock>,
}

impl Session {
    // Coalesce queued focus clicks. Quit is terminal, including while the
    // worker flushes a recording, so a later click cannot supersede it.
    fn request(&self, command: PlayerCommand) -> bool {
        let Some(tx) = &self.control else {
            return false;
        };
        tx.send_if_modified(|current| {
            if *current == PlayerCommand::Quit {
                return false;
            }
            *current = command;
            true
        });
        true
    }
}

#[derive(Default)]
pub(super) struct StageSupervisorInner {
    pub(super) status: StageSupervisorStatus,
    pub(super) sessions: BTreeMap<u64, Session>,
    next_generation: u64,
}

#[derive(Default)]
pub(super) struct WorkerExit {
    pub(super) code: i32,
    pub(super) banner: Option<&'static str>,
    pub(super) reason: Option<String>,
    pub(super) diag: Option<P2pStartupDiagnostic>,
    pub(super) pairing_target: Option<FleetDeviceCard>,
}

impl StageSupervisorInner {
    pub(super) fn session_endpoint(&self, generation: u64) -> Option<String> {
        self.sessions
            .get(&generation)
            .map(|s| s.entry.target_endpoint.clone())
    }

    fn find(&self, id: &str) -> Option<u64> {
        self.sessions.iter().find_map(|(gen_id, s)| {
            (s.entry.session_id == id || s.entry.host_pubkey_hex.eq_ignore_ascii_case(id.trim()))
                .then_some(*gen_id)
        })
    }

    fn publish(&mut self) -> StageSupervisorStatus {
        let status = &mut self.status;
        status.revision += 1;
        status.active_sessions = self.sessions.values().map(|s| s.entry.clone()).collect();
        status.progress = self
            .sessions
            .values()
            .rev()
            .find_map(|s| s.progress.clone());
        status.active_worker_pid = status.active_sessions.iter().find_map(|s| s.pid);
        if !self.sessions.is_empty() {
            status.phase = if status
                .active_sessions
                .iter()
                .any(|s| s.phase == StageLifecyclePhase::StreamingZeroWebview)
            {
                StageLifecyclePhase::StreamingZeroWebview
            } else {
                StageLifecyclePhase::Handshaking
            };
        }
        status.clone()
    }

    fn record(&mut self, result: WorkerExit, retry: Option<(String, u32)>) {
        let st = &mut self.status;
        // A different host closing normally must not dismiss a pending
        // re-pair prompt or replace the failed host's retry target.
        if result.code == 0 && st.security_alert_banner.is_some() {
            if self.sessions.is_empty() {
                st.phase = if st.pairing_target.is_some() {
                    StageLifecyclePhase::SecurityPinRejected
                } else if st.retry_target.is_some() {
                    StageLifecyclePhase::Failed
                } else {
                    StageLifecyclePhase::ExitedCleanly
                };
            }
            return;
        }
        st.last_exit_code = result.code;
        st.pairing_target = result.pairing_target;
        st.abort_reason = result.reason;
        st.p2p_startup = result.diag;
        st.retry_target = retry;
        apply_exit_code_status(st, result.code);
        if let Some(message) = result.banner {
            st.security_alert_banner = Some(message.into());
        }
    }

    fn remove(
        &mut self,
        generation: u64,
        result: WorkerExit,
        cancel: bool,
    ) -> (StageSupervisorStatus, Option<ExitCallback>) {
        let Some(session) = self.sessions.remove(&generation) else {
            return (self.status.clone(), None);
        };
        let _ = session.stop.send(());
        self.record(
            result,
            Some((session.entry.host_pubkey_hex, session.entry.app_id)),
        );
        if cancel && self.sessions.is_empty() && self.status.security_alert_banner.is_none() {
            self.status.phase = StageLifecyclePhase::Idle;
            self.status.webview_destroyed_for_zero_ram = false;
        }
        (self.publish(), session.on_exit)
    }
}

fn notify_exit(
    (status, callback): (StageSupervisorStatus, Option<ExitCallback>),
    code: i32,
) -> StageSupervisorStatus {
    if let Some(cb) = callback {
        cb(status.active_sessions.is_empty(), code);
    }
    status
}

pub(crate) struct LaunchSlot {
    state: Arc<Mutex<StageSupervisorInner>>,
    pub(super) generation: u64,
    pub(super) host_key: String,
    pub(super) approval: u64,
    pub(super) cancel_rx: oneshot::Receiver<()>,
    // Before attach the registry owns the lock, so cancelling during discovery
    // releases immediately. A spawned worker retains it until it is reaped.
    worker_lock: Option<HostLock>,
    armed: bool,
}

impl Drop for LaunchSlot {
    fn drop(&mut self) {
        if self.armed {
            let removed = self.state.lock().expect("stage mutex").remove(
                self.generation,
                WorkerExit::default(),
                true,
            );
            notify_exit(removed, 0);
        }
    }
}

impl LaunchSlot {
    #[cfg(feature = "desktop-shell")]
    pub(crate) async fn cancelled(&mut self) {
        let _ = (&mut self.cancel_rx).await;
    }

    pub(super) fn is_current(&self) -> bool {
        self.state
            .lock()
            .expect("stage mutex")
            .sessions
            .contains_key(&self.generation)
    }

    pub(super) fn set_callback(&self, callback: ExitCallback) -> bool {
        let mut inner = self.state.lock().expect("stage mutex");
        let Some(session) = inner.sessions.get_mut(&self.generation) else {
            return false;
        };
        session.on_exit = Some(callback);
        true
    }

    pub(super) fn attach(&mut self, pid: Option<u32>) -> bool {
        let mut inner = self.state.lock().expect("stage mutex");
        let Some(session) = inner.sessions.get_mut(&self.generation) else {
            return false;
        };
        session.entry.pid = pid;
        self.worker_lock = session.host_lock.take();
        inner.publish();
        true
    }

    pub(super) fn progress(&self, progress: StageProgressInfo) {
        let mut inner = self.state.lock().expect("stage mutex");
        if let Some(session) = inner.sessions.get_mut(&self.generation)
            && session.entry.phase == StageLifecyclePhase::Handshaking
        {
            session.progress = Some(progress);
            inner.publish();
        }
    }

    pub(super) fn ready(&self) -> Option<bool> {
        self.ready_with_control(None)
    }

    pub(super) fn ready_with_control(&self, control: Option<PlayerControl>) -> Option<bool> {
        let mut inner = self.state.lock().expect("stage mutex");
        let session = inner.sessions.get_mut(&self.generation)?;
        if session.entry.phase != StageLifecyclePhase::Handshaking {
            return None;
        }
        session.control = control;
        session.entry.phase = StageLifecyclePhase::StreamingZeroWebview;
        session.progress = None;
        let keep_open = inner.status.keep_workbench_open;
        inner.status.webview_destroyed_for_zero_ram = !keep_open;
        inner.publish();
        Some(keep_open)
    }

    // A simulated worker has no monitoring task. Only disconnect ends it.
    pub(super) fn retain_mock(&mut self) {
        self.armed = false;
    }

    pub(super) fn finish(&mut self, pid: Option<u32>, result: WorkerExit) -> StageSupervisorStatus {
        let code = result.code;
        let removed = {
            let mut inner = self.state.lock().expect("stage mutex");
            if inner
                .sessions
                .get(&self.generation)
                .is_none_or(|s| s.entry.pid != pid)
            {
                return inner.status.clone();
            }
            self.armed = false;
            self.worker_lock.take();
            inner.remove(self.generation, result, false)
        };
        notify_exit(removed, code)
    }
}

impl StageSupervisor {
    pub fn focus_session(&self, session_or_host: &str) -> Option<StageSessionEntry> {
        let inner = self.state.lock().expect("stage mutex");
        let session = inner.sessions.get(&inner.find(session_or_host)?)?;
        session.request(PlayerCommand::Focus);
        Some(session.entry.clone())
    }

    pub fn disconnect_session(&self, session_or_host: &str) -> StageSupervisorStatus {
        self.stop_session(Some(session_or_host), false)
    }

    pub fn cancel_stage_launch(&self) -> StageSupervisorStatus {
        self.cancel_pending(None)
    }

    pub(crate) fn cancel_pending(&self, session_or_host: Option<&str>) -> StageSupervisorStatus {
        self.stop_session(session_or_host, true)
    }

    fn stop_session(&self, id: Option<&str>, pending_only: bool) -> StageSupervisorStatus {
        let removed = {
            let mut inner = self.state.lock().expect("stage mutex");
            let generation = match id {
                Some(id) => inner.find(id),
                None => inner.sessions.iter().rev().find_map(|(id, session)| {
                    (session.entry.phase == StageLifecyclePhase::Handshaking).then_some(*id)
                }),
            };
            let Some(generation) = generation else {
                return inner.status.clone();
            };
            let session = &inner.sessions[&generation];
            if session.entry.phase == StageLifecyclePhase::StreamingZeroWebview
                && (pending_only || session.request(PlayerCommand::Quit))
            {
                // A real session keeps its identity lock and exit callback
                // until the worker has finished normal shutdown or timed out.
                return inner.status.clone();
            }
            inner.remove(generation, WorkerExit::default(), pending_only)
        };
        notify_exit(removed, 0)
    }

    /// Called synchronously before even the local configuration IPC. All
    /// launch paths share one check-and-insert and the same ownership token.
    pub(crate) fn reserve_launch(
        &self,
        req: &mut StageLaunchRequest,
    ) -> Result<LaunchSlot, StageSupervisorStatus> {
        let key = req.pinned_server_ed25519_hex.trim().to_ascii_lowercase();
        req.pinned_server_ed25519_hex = key.clone();
        let mut inner = self.state.lock().expect("stage mutex");
        let approval = self
            .store
            .as_ref()
            .map_or(0, |store| store.pairing_revision(&key));
        let invalid = !req.target_supports_vsp1
            || key.len() != 64
            || !key.bytes().all(|v| v.is_ascii_hexdigit())
            || self
                .store
                .as_ref()
                .is_some_and(|store| !store.is_paired_pubkey(&key));
        let own = !key.is_empty()
            && (key.eq_ignore_ascii_case(req.client_ed25519_pubkey_hex.trim())
                || self.store.as_ref().is_some_and(|s| {
                    key.eq_ignore_ascii_case(&s.controller_record().ed25519_pubkey_hex)
                }));
        if invalid || own {
            let mut result = WorkerExit::default();
            if own {
                result.code = VSP_CONNECT_ERR_SELF_LOOPBACK;
                result.banner = Some(crate::ui_language::own_address());
            } else {
                result.code = VSP_CONNECT_ERR_SECURITY_PIN_REJECTED;
                result.banner = Some(crate::ui_language::enter_pairing_code());
                result.pairing_target = self
                    .store
                    .as_ref()
                    .filter(|s| s.requires_pairing(&key))
                    .and_then(|s| {
                        s.saved_hosts()
                            .into_iter()
                            .find(|c| c.ed25519_pubkey_hex.eq_ignore_ascii_case(&key))
                    });
            }
            inner.record(result, None);
            return Err(inner.publish());
        }
        if let Some(id) = inner.find(&key) {
            inner.sessions[&id].request(PlayerCommand::Focus);
            return Err(inner.status.clone());
        }

        let host_lock = match self
            .store
            .as_ref()
            .map(|s| HostLock::acquire(&s.stage_lock_path(&key)))
            .transpose()
        {
            Ok(lock) => lock,
            Err(message) => {
                inner.record(
                    WorkerExit {
                        code: VIBE_ERR_EINVAL,
                        banner: Some(message),
                        ..Default::default()
                    },
                    Some((key, req.app_id)),
                );
                return Err(inner.publish());
            }
        };

        inner.next_generation += 1;
        let generation = inner.next_generation;
        let (stop, cancel_rx) = oneshot::channel();
        let entry = StageSessionEntry {
            session_id: format!("stage-{generation}"),
            host_pubkey_hex: key.clone(),
            target_endpoint: req.target_endpoint.clone(),
            app_id: req.app_id,
            pid: None,
            phase: StageLifecyclePhase::Handshaking,
        };
        if inner.sessions.is_empty() {
            inner.status.webview_destroyed_for_zero_ram = false;
        }
        let status = &mut inner.status;
        status.security_alert_banner = None;
        status.last_exit_code = 0;
        status.retry_target = None;
        status.abort_reason = None;
        status.p2p_startup = None;
        status.pairing_target = None;
        inner.sessions.insert(
            generation,
            Session {
                entry,
                progress: None,
                stop,
                control: None,
                on_exit: None,
                host_lock,
            },
        );
        inner.publish();
        Ok(LaunchSlot {
            state: self.state.clone(),
            generation,
            host_key: key,
            approval,
            cancel_rx,
            worker_lock: None,
            armed: true,
        })
    }
}
