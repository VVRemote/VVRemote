use super::*;

impl StageSupervisor {
    async fn monitor_worker_child<FReady>(
        &self,
        session_id: String,
        host_key: String,
        approval: u64,
        dry_run_handshake: bool,
        keep_workbench_open: bool,
        mut child: tokio::process::Child,
        mut stop_rx: Option<oneshot::Receiver<()>>,
        mut on_stage_ready: FReady,
    ) -> (StageSupervisorStatus, bool, i32)
    where
        FReady: FnMut(bool),
    {
        let mut structured_abort_code: Option<i32> = None;
        let mut saw_stage_ready = false;

        if let Some(child_stdout) = child.stdout.take() {
            let mut lines = BufReader::new(child_stdout).lines();
            loop {
                let next_line = match &mut stop_rx {
                    Some(rx) => {
                        tokio::select! {
                            _ = rx => {
                                let _ = child.kill().await;
                                structured_abort_code = Some(0);
                                break;
                            }
                            line = lines.next_line() => line,
                        }
                    }
                    None => lines.next_line().await,
                };
                let Ok(Some(line)) = next_line else { break };
                if let Ok(ev) = serde_json::from_str::<Value>(&line) {
                    let event = ev.get("event").and_then(Value::as_str);
                    if event == Some("STAGE_READY") && !saw_stage_ready {
                        saw_stage_ready = true;
                        {
                            let mut inner = self.state.lock().expect("stage mutex");
                            if let Some(entry) = inner.sessions.get_mut(&session_id) {
                                entry.phase = StageLifecyclePhase::StreamingZeroWebview;
                            }
                            inner.status.progress = None;
                            inner.status.webview_destroyed_for_zero_ram = !keep_workbench_open;
                            inner.sync_aggregate();
                        }
                        on_stage_ready(keep_workbench_open);
                    }
                    if saw_stage_ready
                        && matches!(event, Some("STAGE_READY" | "CAPABILITIES"))
                        && let Some(store) = &self.store
                        && let Some(bits) = ev["experimentCapabilities"]
                            .as_u64()
                            .and_then(|v| u8::try_from(v).ok())
                    {
                        let key = host_key.clone();
                        let _ = store
                            .write(move |s| s.remember_capabilities(&key, bits))
                            .await;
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
                                let mut inner = self.state.lock().expect("stage mutex");
                                inner.status.progress = Some(progress);
                            }
                        }
                        Some("STARTUP_PRIVACY_RELEASED") if !dry_run_handshake => {
                            if let Some(store) = &self.store {
                                let key = host_key.clone();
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
                                                "privacyScreen": false,
                                                "privacyCurtain": false
                                            }),
                                        )
                                    })
                                    .await;
                                if let Err(error) = saved.and_then(|r| r) {
                                    eprintln!("privacy settings: {error}");
                                }
                            }
                        }
                        Some("CONTROLLER_SETTINGS") if saw_stage_ready => {
                            if let Some(store) = &self.store {
                                let key = host_key.clone();
                                let saved = store
                                    .write(move |s| s.update_live(&key, &ev["changes"]))
                                    .await;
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
                            let mut inner = self.state.lock().expect("stage mutex");
                            inner.status.abort_reason = reason;
                            inner.status.p2p_startup = diag;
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
            let key = host_key.clone();
            store
                .write(move |s| s.suspend_pairing(&key, approval))
                .await
                .unwrap_or_default()
        } else {
            None
        };
        if pairing_target.is_some() {
            self.peers.invalidate();
        }

        let mut inner = self.state.lock().expect("stage mutex");
        inner.sessions.remove(&session_id);
        inner.controls.remove(&session_id);
        if inner
            .host_to_session
            .get(&host_key)
            .is_some_and(|id| id == &session_id)
        {
            inner.host_to_session.remove(&host_key);
        }
        let is_last_session = inner.sessions.is_empty();
        inner.status.last_exit_code = final_code;
        inner.status.pairing_target = pairing_target;
        inner.status.progress = None;
        inner.sync_aggregate();

        if is_last_session {
            inner.status.webview_destroyed_for_zero_ram = saw_stage_ready && !keep_workbench_open;
            apply_exit_code_status(&mut inner.status, final_code);
        }
        (inner.status.clone(), is_last_session, final_code)
    }

    /// Non-blocking multi-session launcher: validates preflight security locks (`-409`, `-403`),
    /// checks duplicate host sessions, spawns `vv-stage-worker` with one-shot `stdin` secret delivery,
    /// registers the session, and monitors its lifecycle asynchronously.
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
        let (host_key, approval) = match self.preflight_validate(&mut req, local_host_ed25519_hex) {
            Ok(v) => v,
            Err(status) => return status,
        };

        let (session_id, seq) = {
            let mut inner = self.state.lock().expect("stage mutex");
            inner.next_seq += 1;
            inner.status.keep_workbench_open = keep_workbench_open;
            inner.status.security_alert_banner = None;
            inner.status.retry_target = Some((host_key.clone(), req.app_id));
            (format!("stage-{}", inner.next_seq), inner.next_seq)
        };

        let worker_override = self.worker_bin_override.clone();
        let worker_path =
            tokio::task::spawn_blocking(move || Self::find_worker(worker_override.as_ref()))
                .await
                .ok()
                .flatten();

        let Some(worker_path) = worker_path else {
            let mut serialized = serde_json::to_string(&req).unwrap_or_default();
            serialized.zeroize();
            req.client_pkcs8_hex.zeroize();
            req.easytier_pipe_json.zeroize();
            if dry_run_handshake {
                let status = {
                    let mut inner = self.state.lock().expect("stage mutex");
                    let entry = StageSessionEntry {
                        session_id: session_id.clone(),
                        host_pubkey_hex: host_key.clone(),
                        target_endpoint: req.target_endpoint.clone(),
                        app_id: req.app_id,
                        pid: Some(10_000 + seq as u32),
                        phase: StageLifecyclePhase::StreamingZeroWebview,
                    };
                    inner.sessions.insert(session_id.clone(), entry);
                    inner.host_to_session.insert(host_key, session_id.clone());
                    inner.controls.insert(
                        session_id,
                        SessionControl {
                            stop_tx: None,
                            dry_run_on_exit: Some(Box::new(on_session_exit)),
                        },
                    );
                    inner.status.last_exit_code = 0;
                    inner.status.webview_destroyed_for_zero_ram = !keep_workbench_open;
                    inner.sync_aggregate();
                    inner.status.clone()
                };
                on_stage_ready(keep_workbench_open);
                return status;
            }
            let mut inner = self.state.lock().expect("stage mutex");
            if inner.sessions.is_empty() {
                inner.status.phase = StageLifecyclePhase::Failed;
                inner.status.webview_destroyed_for_zero_ram = false;
            }
            inner.status.last_exit_code = VIBE_ERR_EINVAL;
            inner.status.security_alert_banner = Some(crate::ui_language::missing_player().into());
            return inner.status.clone();
        };

        let target_endpoint = req.target_endpoint.clone();
        let app_id = req.app_id;
        let (mut cmd, mut payload_bytes, prepared) =
            match self.prepare_worker_command(&worker_path, &mut req, dry_run_handshake) {
                Ok(v) => v,
                Err(status) => return status,
            };

        let Ok(Ok(mut child)) = tokio::task::spawn_blocking(move || cmd.spawn()).await else {
            payload_bytes.zeroize();
            let mut inner = self.state.lock().expect("stage mutex");
            if inner.sessions.is_empty() {
                inner.status.phase = StageLifecyclePhase::Failed;
            }
            inner.status.last_exit_code = VIBE_ERR_EINVAL;
            inner.status.security_alert_banner = Some(crate::ui_language::start_player().into());
            return inner.status.clone();
        };

        let pid = child.id();
        let (stop_tx, stop_rx) = oneshot::channel();
        let initial_status = {
            let mut inner = self.state.lock().expect("stage mutex");
            let entry = StageSessionEntry {
                session_id: session_id.clone(),
                host_pubkey_hex: host_key.clone(),
                target_endpoint,
                app_id,
                pid,
                phase: StageLifecyclePhase::Handshaking,
            };
            inner.sessions.insert(session_id.clone(), entry);
            inner
                .host_to_session
                .insert(host_key.clone(), session_id.clone());
            inner.controls.insert(
                session_id.clone(),
                SessionControl {
                    stop_tx: Some(stop_tx),
                    dry_run_on_exit: None,
                },
            );
            inner.sync_aggregate();
            inner.status.clone()
        };

        drop(prepared);
        if let Some(mut child_stdin) = child.stdin.take() {
            let _ = child_stdin.write_all(&payload_bytes).await;
            let _ = child_stdin.shutdown().await;
        }
        payload_bytes.zeroize();

        let sup = Arc::clone(self);
        let mut ready_cb = Some(on_stage_ready);
        tokio::spawn(async move {
            let (_, is_last, final_code) = sup
                .monitor_worker_child(
                    session_id,
                    host_key,
                    approval,
                    dry_run_handshake,
                    keep_workbench_open,
                    child,
                    Some(stop_rx),
                    move |keep_open| {
                        if let Some(cb) = ready_cb.take() {
                            cb(keep_open);
                        }
                    },
                )
                .await;
            on_session_exit(is_last, final_code);
        });

        initial_status
    }

    /// Blocking single-flight launch path preserved for `--connect` direct-launch zero-WebView
    /// shortcuts and synchronous callers with handshake cancellation support.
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
        let slot = match self.reserve_launch() {
            Ok(slot) => slot,
            Err(status) => {
                req.client_pkcs8_hex.zeroize();
                req.easytier_pipe_json.zeroize();
                return status;
            }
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
        slot: LaunchSlot,
        mut req: StageLaunchRequest,
        local_host_ed25519_hex: &str,
        dry_run_handshake: bool,
        mut on_stage_ready_close_webview: FReady,
    ) -> StageSupervisorStatus
    where
        FReady: FnMut(),
    {
        let LaunchSlot {
            generation,
            mut cancel_rx,
        } = slot;
        if *cancel_rx.borrow() {
            req.client_pkcs8_hex.zeroize();
            req.easytier_pipe_json.zeroize();
            return self.status();
        }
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
            let mut inner = self.state.lock().expect("stage mutex");
            if inner.active_generation != Some(generation) {
                return inner.status.clone();
            }
            inner.active_generation = None;
            inner.cancel_tx = None;
            inner.status.phase = StageLifecyclePhase::SelfLoopbackBlocked;
            inner.status.last_exit_code = VSP_CONNECT_ERR_SELF_LOOPBACK;
            inner.status.webview_destroyed_for_zero_ram = false;
            inner.status.security_alert_banner = Some(crate::ui_language::own_address().into());
            return inner.status.clone();
        }

        let key = req.pinned_server_ed25519_hex.to_ascii_lowercase();
        let approval = self
            .store
            .as_ref()
            .map_or(0, |store| store.pairing_revision(&key));
        let blocked = self
            .store
            .as_ref()
            .is_some_and(|store| store.requires_pairing(&key));
        if blocked || !req.target_supports_vsp1 || key.len() != 64 {
            req.client_pkcs8_hex.zeroize();
            req.easytier_pipe_json.zeroize();
            let mut inner = self.state.lock().expect("stage mutex");
            if inner.active_generation != Some(generation) {
                return inner.status.clone();
            }
            inner.active_generation = None;
            inner.cancel_tx = None;
            inner.status.phase = StageLifecyclePhase::SecurityPinRejected;
            if blocked {
                inner.status.pairing_target = self.store.as_ref().and_then(|store| {
                    store
                        .saved_hosts()
                        .into_iter()
                        .find(|card| card.ed25519_pubkey_hex.eq_ignore_ascii_case(&key))
                });
            }
            inner.status.last_exit_code = VSP_CONNECT_ERR_SECURITY_PIN_REJECTED;
            inner.status.webview_destroyed_for_zero_ram = false;
            inner.status.security_alert_banner =
                Some(crate::ui_language::enter_pairing_code().into());
            return inner.status.clone();
        }

        {
            let mut inner = self.state.lock().expect("stage mutex");
            if inner.active_generation != Some(generation) {
                req.client_pkcs8_hex.zeroize();
                req.easytier_pipe_json.zeroize();
                return inner.status.clone();
            }
            inner.status.retry_target = Some((key, req.app_id));
        }

        let worker_override = self.worker_bin_override.clone();
        let Ok(Some(worker_path)) =
            tokio::task::spawn_blocking(move || Self::find_worker(worker_override.as_ref())).await
        else {
            let mut serialized = serde_json::to_string(&req).unwrap_or_default();
            serialized.zeroize();
            req.client_pkcs8_hex.zeroize();
            req.easytier_pipe_json.zeroize();
            let mut inner = self.state.lock().expect("stage mutex");
            if inner.active_generation != Some(generation) || *cancel_rx.borrow() {
                return inner.status.clone();
            }
            inner.active_generation = None;
            inner.cancel_tx = None;
            inner.status.active_worker_pid = None;
            if dry_run_handshake {
                on_stage_ready_close_webview();
                inner.status.phase = StageLifecyclePhase::ExitedCleanly;
                inner.status.last_exit_code = 0;
                inner.status.webview_destroyed_for_zero_ram = true;
            } else {
                inner.status.phase = StageLifecyclePhase::Failed;
                inner.status.last_exit_code = VIBE_ERR_EINVAL;
                inner.status.webview_destroyed_for_zero_ram = false;
                inner.status.security_alert_banner =
                    Some(crate::ui_language::missing_player().into());
            }
            return inner.status.clone();
        };

        if *cancel_rx.borrow() {
            req.client_pkcs8_hex.zeroize();
            req.easytier_pipe_json.zeroize();
            return self.status();
        }

        self.spawn_worker_process(
            &worker_path,
            req,
            approval,
            dry_run_handshake,
            generation,
            &mut cancel_rx,
            on_stage_ready_close_webview,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn spawn_worker_process<FReady>(
        &self,
        worker_path: &Path,
        mut req: StageLaunchRequest,
        approval: u64,
        dry_run_handshake: bool,
        generation: u64,
        cancel_rx: &mut tokio::sync::watch::Receiver<bool>,
        mut on_stage_ready_close_webview: FReady,
    ) -> StageSupervisorStatus
    where
        FReady: FnMut(),
    {
        let host_key = req.pinned_server_ed25519_hex.clone();
        let (mut cmd, mut payload_bytes, prepared) =
            match self.prepare_worker_command(worker_path, &mut req, dry_run_handshake) {
                Ok(v) => v,
                Err(_) => {
                    let mut inner = self.state.lock().expect("stage mutex");
                    if inner.active_generation != Some(generation) || *cancel_rx.borrow() {
                        return inner.status.clone();
                    }
                    inner.active_generation = None;
                    inner.cancel_tx = None;
                    inner.status.active_worker_pid = None;
                    return inner.status.clone();
                }
            };

        let Ok(Ok(mut child)) = tokio::task::spawn_blocking(move || cmd.spawn()).await else {
            payload_bytes.zeroize();
            let mut inner = self.state.lock().expect("stage mutex");
            if inner.active_generation != Some(generation) || *cancel_rx.borrow() {
                return inner.status.clone();
            }
            inner.active_generation = None;
            inner.cancel_tx = None;
            inner.status.active_worker_pid = None;
            inner.status.phase = StageLifecyclePhase::Failed;
            inner.status.last_exit_code = VIBE_ERR_EINVAL;
            inner.status.security_alert_banner = Some(crate::ui_language::start_player().into());
            return inner.status.clone();
        };

        let pid = child.id();
        let still_active = {
            let mut inner = self.state.lock().expect("stage mutex");
            if inner.active_generation == Some(generation) && !*cancel_rx.borrow() {
                inner.status.active_worker_pid = pid;
                true
            } else {
                false
            }
        };
        if !still_active {
            payload_bytes.zeroize();
            drop(prepared);
            let _ = child.kill().await;
            let _ = child.wait().await;
            return self.status();
        }

        drop(prepared);
        let mut cancelled = false;
        if let Some(mut child_stdin) = child.stdin.take() {
            tokio::select! {
                biased;
                changed = cancel_rx.changed() => {
                    if changed.is_ok() && *cancel_rx.borrow() {
                        cancelled = true;
                    }
                }
                _ = async {
                    let _ = child_stdin.write_all(&payload_bytes).await;
                    let _ = child_stdin.shutdown().await;
                } => {}
            }
        }
        payload_bytes.zeroize();

        if cancelled || *cancel_rx.borrow() {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return self.status();
        }

        let mut structured_abort_code: Option<i32> = None;
        let mut saw_stage_ready = false;

        if let Some(child_stdout) = child.stdout.take() {
            let mut lines = BufReader::new(child_stdout).lines();
            loop {
                let next_line = if saw_stage_ready {
                    lines.next_line().await
                } else {
                    tokio::select! {
                        biased;
                        changed = cancel_rx.changed() => {
                            if changed.is_ok() && *cancel_rx.borrow() {
                                cancelled = true;
                                break;
                            }
                            continue;
                        }
                        line = lines.next_line() => line,
                    }
                };
                let Ok(Some(line)) = next_line else {
                    break;
                };
                if let Ok(ev) = serde_json::from_str::<Value>(&line) {
                    let event = ev.get("event").and_then(Value::as_str);
                    if !saw_stage_ready && *cancel_rx.borrow() {
                        cancelled = true;
                        break;
                    }
                    if event == Some("STAGE_READY") && !saw_stage_ready {
                        {
                            let mut inner = self.state.lock().expect("stage mutex");
                            if inner.active_generation != Some(generation) || *cancel_rx.borrow() {
                                cancelled = true;
                                break;
                            }
                            inner.cancel_tx = None;
                            inner.status.phase = StageLifecyclePhase::StreamingZeroWebview;
                            inner.status.progress = None;
                            inner.status.webview_destroyed_for_zero_ram = true;
                        }
                        saw_stage_ready = true;
                        on_stage_ready_close_webview();
                    }
                    if saw_stage_ready
                        && matches!(event, Some("STAGE_READY" | "CAPABILITIES"))
                        && let Some(store) = &self.store
                        && let Some(bits) = ev["experimentCapabilities"]
                            .as_u64()
                            .and_then(|v| u8::try_from(v).ok())
                    {
                        let key = host_key.clone();
                        let _ = store
                            .write(move |s| s.remember_capabilities(&key, bits))
                            .await;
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
                                let mut inner = self.state.lock().expect("stage mutex");
                                if inner.active_generation == Some(generation)
                                    && !*cancel_rx.borrow()
                                {
                                    inner.status.progress = Some(progress);
                                }
                            }
                        }
                        Some("STARTUP_PRIVACY_RELEASED") if !dry_run_handshake => {
                            if let Some(store) = &self.store {
                                let key = host_key.clone();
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
                                                "privacyScreen": false,
                                                "privacyCurtain": false
                                            }),
                                        )
                                    })
                                    .await;
                                if let Err(error) = saved.and_then(|r| r) {
                                    eprintln!("privacy settings: {error}");
                                }
                            }
                        }
                        Some("CONTROLLER_SETTINGS") if saw_stage_ready => {
                            if let Some(store) = &self.store {
                                let key = host_key.clone();
                                let saved = store
                                    .write(move |s| s.update_live(&key, &ev["changes"]))
                                    .await;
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
                            let mut inner = self.state.lock().expect("stage mutex");
                            if inner.active_generation == Some(generation) && !*cancel_rx.borrow() {
                                structured_abort_code = code;
                                inner.status.abort_reason = reason;
                                inner.status.p2p_startup = diag;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        if cancelled || (!saw_stage_ready && *cancel_rx.borrow()) {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return self.status();
        }

        let result = if saw_stage_ready {
            child.wait().await
        } else {
            tokio::select! {
                biased;
                _ = cancel_rx.changed() => {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    return self.status();
                }
                result = child.wait() => result,
            }
        };
        let os_code = result
            .ok()
            .and_then(|s| s.code())
            .unwrap_or(VIBE_ERR_EINVAL);
        {
            let mut inner = self.state.lock().expect("stage mutex");
            if inner.active_generation != Some(generation) || inner.status.active_worker_pid != pid
            {
                return inner.status.clone();
            }
            inner.cancel_tx = None;
        }
        let final_code = structured_abort_code.unwrap_or(os_code);
        let pairing_target = if structured_abort_code == Some(VSP_CONNECT_ERR_SECURITY_PIN_REJECTED)
            && let Some(store) = &self.store
        {
            let key = host_key.clone();
            store
                .write(move |s| s.suspend_pairing(&key, approval))
                .await
                .unwrap_or_default()
        } else {
            None
        };
        if pairing_target.is_some() {
            self.peers.invalidate();
        }

        self.finish_worker_exit(generation, pid, final_code, saw_stage_ready, pairing_target)
    }

    pub(super) fn finish_worker_exit(
        &self,
        generation: u64,
        pid: Option<u32>,
        final_code: i32,
        saw_stage_ready: bool,
        pairing_target: Option<crate::fleet_discovery::FleetDeviceCard>,
    ) -> StageSupervisorStatus {
        let mut inner = self.state.lock().expect("stage mutex");
        if inner.active_generation != Some(generation) || inner.status.active_worker_pid != pid {
            return inner.status.clone();
        }
        inner.active_generation = None;
        inner.cancel_tx = None;
        inner.status.active_worker_pid = None;
        inner.status.last_exit_code = final_code;
        inner.status.pairing_target = pairing_target;
        inner.status.webview_destroyed_for_zero_ram = saw_stage_ready;
        inner.status.progress = None;
        apply_exit_code_status(&mut inner.status, final_code);
        inner.status.clone()
    }
}
