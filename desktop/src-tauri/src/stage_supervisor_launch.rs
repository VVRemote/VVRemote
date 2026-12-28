use super::*;
use tokio::process::{Child, ChildStdin};
use tokio::sync::watch;
use tokio::time::{Duration, Instant, sleep_until, timeout, timeout_at};

const QUIT_GRACE: Duration = Duration::from_millis(2500);

pub(super) async fn write_launch(
    child: &mut Child,
    payload: &[u8],
    interactive: bool,
) -> std::io::Result<()> {
    let mut stdin = child.stdin.take().ok_or(std::io::ErrorKind::BrokenPipe)?;
    stdin.write_all(payload).await?;
    if interactive {
        stdin.write_all(b"\n").await?;
        stdin.flush().await?;
        child.stdin = Some(stdin);
    } else {
        stdin.shutdown().await?;
    }
    Ok(())
}

// Poll independently of stdout and storage writes. This future only completes
// when a requested graceful shutdown has exceeded its entire time budget.
async fn quit_deadline(stdin: Option<ChildStdin>, mut rx: watch::Receiver<PlayerCommand>) {
    if let Some(mut stdin) = stdin {
        while rx.changed().await.is_ok() {
            let command = *rx.borrow_and_update();
            match command {
                PlayerCommand::Focus => {
                    let _ = timeout(Duration::from_millis(100), stdin.write_all(b"F")).await;
                }
                PlayerCommand::Quit => {
                    let deadline = Instant::now() + QUIT_GRACE;
                    let _ = timeout_at(deadline, stdin.write_all(b"Q")).await;
                    sleep_until(deadline).await;
                    return;
                }
                PlayerCommand::Idle => {}
            }
        }
    }
    std::future::pending::<()>().await;
}

impl StageSupervisor {
    /// Start a worker and return once its monitor owns the child. Callers that
    /// need to query IPC first use reserve_launch followed by start_reserved.
    pub async fn start_stage_session<FReady, FExit>(
        self: &Arc<Self>,
        mut req: StageLaunchRequest,
        local_host_ed25519_hex: &str,
        dry_run_handshake: bool,
        keep_workbench_open: bool,
        on_stage_ready: FReady,
        on_session_exit: FExit,
    ) -> StageSupervisorStatus
    where
        FReady: FnOnce(bool) + Send + 'static,
        FExit: FnOnce(bool, i32) + Send + 'static,
    {
        let slot = match self.reserve_launch(&mut req) {
            Ok(slot) => slot,
            Err(status) => return status,
        };
        self.set_keep_workbench_open(keep_workbench_open);
        self.start_reserved(
            slot,
            req,
            local_host_ed25519_hex,
            dry_run_handshake,
            on_stage_ready,
            on_session_exit,
        )
        .await
    }

    pub(crate) async fn start_reserved<FReady, FExit>(
        self: &Arc<Self>,
        mut slot: LaunchSlot,
        req: StageLaunchRequest,
        local_host_ed25519_hex: &str,
        dry_run_handshake: bool,
        on_stage_ready: FReady,
        on_session_exit: FExit,
    ) -> StageSupervisorStatus
    where
        FReady: FnOnce(bool) + Send + 'static,
        FExit: FnOnce(bool, i32) + Send + 'static,
    {
        if !slot.set_callback(Box::new(on_session_exit)) {
            return self.status();
        }
        match self
            .spawn_worker(&mut slot, req, local_host_ed25519_hex, dry_run_handshake)
            .await
        {
            Err(status) => return status,
            Ok(None) => {
                if let Some(keep_open) = slot.ready() {
                    slot.retain_mock();
                    on_stage_ready(keep_open);
                }
            }
            Ok(Some(child)) => {
                let sup = Arc::clone(self);
                tokio::spawn(async move {
                    sup.monitor_worker_child(slot, child, dry_run_handshake, on_stage_ready)
                        .await;
                });
            }
        }
        self.status()
    }

    /// --connect waits for the worker exit. It shares the same reservations,
    /// cancellation, stdin delivery and event path as the workbench.
    pub async fn launch_stage_session<FReady>(
        &self,
        mut req: StageLaunchRequest,
        local_host_ed25519_hex: &str,
        dry_run_handshake: bool,
        on_stage_ready_close_webview: FReady,
    ) -> StageSupervisorStatus
    where
        FReady: FnMut(),
    {
        let slot = match self.reserve_launch(&mut req) {
            Ok(slot) => slot,
            Err(status) => return status,
        };
        self.launch_reserved(
            slot,
            req,
            local_host_ed25519_hex,
            dry_run_handshake,
            on_stage_ready_close_webview,
        )
        .await
    }

    pub(crate) async fn launch_reserved<FReady>(
        &self,
        mut slot: LaunchSlot,
        req: StageLaunchRequest,
        local_host_ed25519_hex: &str,
        dry_run_handshake: bool,
        mut on_stage_ready_close_webview: FReady,
    ) -> StageSupervisorStatus
    where
        FReady: FnMut(),
    {
        match self
            .spawn_worker(&mut slot, req, local_host_ed25519_hex, dry_run_handshake)
            .await
        {
            Err(status) => status,
            Ok(None) => {
                if slot.ready().is_some() {
                    on_stage_ready_close_webview();
                }
                slot.finish(None, WorkerExit::default())
            }
            Ok(Some(child)) => {
                self.monitor_worker_child(slot, child, dry_run_handshake, move |_| {
                    on_stage_ready_close_webview()
                })
                .await
            }
        }
    }

    fn still_approved(&self, slot: &LaunchSlot) -> bool {
        self.store.as_ref().is_none_or(|s| {
            s.is_paired_pubkey(&slot.host_key)
                && s.pairing_revision(&slot.host_key) == slot.approval
        })
    }

    /// Ok(None) is reserved for tests without a real worker executable.
    async fn spawn_worker(
        &self,
        slot: &mut LaunchSlot,
        mut req: StageLaunchRequest,
        local_host: &str,
        dry_run: bool,
    ) -> Result<Option<Child>, StageSupervisorStatus> {
        let fail = |slot: &mut LaunchSlot, code, message| {
            Err(slot.finish(
                None,
                WorkerExit {
                    code,
                    banner: Some(message),
                    ..Default::default()
                },
            ))
        };
        if !slot.is_current() {
            return Err(self.status());
        }
        if slot.host_key.eq_ignore_ascii_case(local_host.trim()) {
            return fail(
                slot,
                VSP_CONNECT_ERR_SELF_LOOPBACK,
                crate::ui_language::own_address(),
            );
        }
        if req.pinned_server_ed25519_hex != slot.host_key || !self.still_approved(slot) {
            return fail(
                slot,
                VSP_CONNECT_ERR_SECURITY_PIN_REJECTED,
                crate::ui_language::enter_pairing_code(),
            );
        }

        let worker_override = self.worker_bin_override.clone();
        let path = tokio::select! {
            biased;
            _ = &mut slot.cancel_rx => return Err(self.status()),
            found = tokio::task::spawn_blocking(move || Self::find_worker(worker_override.as_ref())) => found,
        };
        let path = match path {
            Ok(Some(path)) => path,
            Ok(None) if dry_run => return Ok(None),
            _ => return fail(slot, VIBE_ERR_EINVAL, crate::ui_language::missing_player()),
        };
        let (mut cmd, payload, prepared) =
            match self.prepare_worker_command(&path, &mut req, dry_run) {
                Ok(prepared) => prepared,
                Err(message) => return fail(slot, VIBE_ERR_EINVAL, message),
            };
        if !slot.is_current() {
            return Err(self.status());
        }
        let spawned = tokio::task::spawn_blocking(move || cmd.spawn()).await;
        drop(prepared);
        let Ok(Ok(mut child)) = spawned else {
            return fail(slot, VIBE_ERR_EINVAL, crate::ui_language::start_player());
        };
        let pid = child.id();
        if !slot.attach(pid) {
            let _ = child.kill().await;
            return Err(self.status());
        }

        // A pairing may have changed while discovery or spawn was in flight.
        // A stale request never receives the controller's one-shot payload.
        let error = if !self.still_approved(slot) {
            Some((
                VSP_CONNECT_ERR_SECURITY_PIN_REJECTED,
                crate::ui_language::enter_pairing_code(),
            ))
        } else {
            let written = tokio::select! {
                biased;
                _ = &mut slot.cancel_rx => false,
                result = write_launch(&mut child, &payload, !dry_run && self.session_control) => result.is_ok(),
            };
            (!written).then_some((VIBE_ERR_EINVAL, crate::ui_language::start_player()))
        };
        drop(payload);
        if let Some((code, message)) = error {
            let _ = child.kill().await;
            return Err(slot.finish(
                pid,
                WorkerExit {
                    code,
                    banner: Some(message),
                    ..Default::default()
                },
            ));
        }
        Ok(Some(child))
    }

    pub(super) async fn monitor_worker_child(
        &self,
        mut slot: LaunchSlot,
        mut child: Child,
        dry_run: bool,
        on_stage_ready: impl FnOnce(bool),
    ) -> StageSupervisorStatus {
        let pid = child.id();
        // Taking stdin here keeps Child::wait from closing the control pipe,
        // even if the player closes stdout before it finishes recording.
        let stdin = child.stdin.take();
        let (tx, rx) = watch::channel(PlayerCommand::Idle);
        let control = stdin.is_some().then_some(tx);
        let outcome = tokio::select! {
            biased;
            _ = quit_deadline(stdin, rx) => {
                // The last bytes of a large trailer can arrive on the deadline.
                // Never kill a child already observed to have exited.
                let code = match child.try_wait() {
                    Ok(Some(status)) => status.code().unwrap_or(VIBE_ERR_EINVAL),
                    _ => {
                        let _ = child.kill().await;
                        VIBE_ERR_EINVAL
                    }
                };
                return slot.finish(pid, WorkerExit { code, ..Default::default() });
            }
            result = self.read_worker_events(
                &mut slot, &mut child, dry_run, on_stage_ready, control,
            ) => result,
        };
        let Some((mut result, rejected)) = outcome else {
            // Only unestablished handshakes and one-shot test workers can be
            // removed immediately. Interactive workers always receive Quit.
            let _ = child.kill().await;
            return self.status();
        };
        if rejected {
            result.pairing_target = self.suspend_rejected(&slot).await;
        }
        slot.finish(pid, result)
    }

    async fn read_worker_events(
        &self,
        slot: &mut LaunchSlot,
        child: &mut Child,
        dry_run: bool,
        on_stage_ready: impl FnOnce(bool),
        mut control: Option<PlayerControl>,
    ) -> Option<(WorkerExit, bool)> {
        let mut structured_abort_code = None;
        let mut result = WorkerExit::default();
        let mut ready = Some(on_stage_ready);
        if let Some(stdout) = child.stdout.take() {
            let mut lines = BufReader::new(stdout).lines();
            loop {
                let line = tokio::select! {
                    biased;
                    _ = &mut slot.cancel_rx => return None,
                    line = lines.next_line() => line,
                };
                let Ok(Some(line)) = line else {
                    break;
                };
                let Ok(ev) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if !slot.is_current() {
                    return None;
                }
                let event = ev.get("event").and_then(Value::as_str);
                match event {
                    Some("STAGE_READY") if ready.is_some() => {
                        if let Some(keep) = slot.ready_with_control(control.take())
                            && let Some(callback) = ready.take()
                        {
                            callback(keep);
                        }
                    }
                    Some("STAGE_PROGRESS") if ready.is_some() => {
                        if let Some(progress) = parse_stage_progress_event(&ev) {
                            slot.progress(progress);
                        }
                    }
                    Some("STAGE_ABORT") => {
                        (structured_abort_code, result.reason, result.diag) =
                            parse_stage_abort_event(&ev);
                    }
                    _ => {}
                }
                if let Some(store) = &self.store {
                    let key = slot.host_key.clone();
                    let approval = slot.approval;
                    match event {
                        Some("STAGE_READY" | "CAPABILITIES") if ready.is_none() => {
                            if let Some(bits) = ev["experimentCapabilities"]
                                .as_u64()
                                .and_then(|v| u8::try_from(v).ok())
                            {
                                let _ = store
                                    .write(move |s| {
                                        if s.is_paired_pubkey(&key)
                                            && s.pairing_revision(&key) == approval
                                        {
                                            s.remember_capabilities(&key, bits);
                                        }
                                    })
                                    .await;
                            }
                        }
                        Some("APPEARANCE") if ready.is_none() => {
                            if let Ok(theme) = serde_json::from_value(ev["theme"].clone()) {
                                let _ = store.write(move |s| s.save_theme(theme)).await;
                            }
                        }
                        Some("STARTUP_PRIVACY_RELEASED") if !dry_run => {
                            let saved = store
                                .write(move |s| {
                                    if !s.is_paired_pubkey(&key)
                                        || s.pairing_revision(&key) != approval
                                    {
                                        return Ok(());
                                    }
                                    s.update_live(
                                        &key,
                                        &serde_json::json!({
                                            "privacyScreen": false, "privacyCurtain": false
                                        }),
                                    )
                                })
                                .await;
                            if let Err(error) = saved.and_then(|r| r) {
                                eprintln!("privacy settings: {error}");
                            }
                        }
                        Some("CONTROLLER_SETTINGS") if ready.is_none() => {
                            let saved = store
                                .write(move |s| {
                                    if !s.is_paired_pubkey(&key)
                                        || s.pairing_revision(&key) != approval
                                    {
                                        return Ok(());
                                    }
                                    s.update_live(&key, &ev["changes"])
                                })
                                .await;
                            if let Err(error) = saved.and_then(|r| r) {
                                eprintln!("controller settings: {error}");
                            }
                        }
                        Some("NETWORK_DEBUG") if ready.is_none() => {
                            let _ = store.write(move |s| s.append_network_sample(&ev)).await;
                        }
                        _ => {}
                    }
                }
            }
        }
        // stdout can close while a child is still running.
        let os_code = tokio::select! {
            biased;
            _ = &mut slot.cancel_rx => return None,
            status = child.wait() => status.ok().and_then(|s| s.code()).unwrap_or(VIBE_ERR_EINVAL),
        };
        result.code = structured_abort_code.unwrap_or(os_code);
        Some((
            result,
            structured_abort_code == Some(VSP_CONNECT_ERR_SECURITY_PIN_REJECTED),
        ))
    }

    // Only an explicit, current worker rejection may revoke the given approval.
    // Evict under the same store write gate, before a later re-pair can run.
    pub(super) async fn suspend_rejected(
        &self,
        slot: &LaunchSlot,
    ) -> Option<crate::fleet_discovery::FleetDeviceCard> {
        let store = self.store.as_ref()?;
        let state = self.state.clone();
        let generation = slot.generation;
        let key = slot.host_key.clone();
        let approval = slot.approval;
        let files = self.file_sessions.clone();
        let target = store
            .write(move |s| {
                let endpoint = state
                    .lock()
                    .expect("stage mutex")
                    .session_endpoint(generation)?;
                let target = s.suspend_pairing(&key, approval)?;
                files.evict_peer(&key);
                files.evict_endpoint(&endpoint);
                Some(target)
            })
            .await
            .ok()
            .flatten();
        if target.is_some() {
            self.peers.invalidate();
        }
        target
    }
}
