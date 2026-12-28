//! Server `VCH1` Extension Unidirectional Stream & Bidirectional Control Stream Handlers (`< 305` lines).

use std::sync::Arc;
use std::sync::atomic::Ordering;

use prost::Message;
use quinn::{Connection, VarInt};

use crate::channels::{
    CHANNEL_CLIPBOARD, CHANNEL_FILE, CHANNEL_IME, CHANNEL_PRESENCE, CHANNEL_TOUCH,
    ClipboardMessage, EXT_FRAME_CLIPBOARD, EXT_FRAME_FILE, EXT_FRAME_IME, EXT_FRAME_TOUCH,
    FileTransferMessage, ImeTextMessage, MAX_IME_FRAME_UTF8_BYTES, TouchPenContactFrame, VCH_MAGIC,
    read_channel_open_header, read_channel_open_header_after_magic, recv_extension_message_raw,
};
use crate::congestion::MIGRATION_UNVALIDATED_CAP_KBPS;
use crate::crypto_pair::{DeviceGrant, hex_encode};
use crate::gcc::LossRecoveryAction;
use crate::observability::{SetObservabilityConfig, SetObservabilityResponse};
use crate::protocol::{
    FRAME_BOOTSTRAP_REQUEST, FRAME_BOOTSTRAP_RESPONSE, FRAME_INPUT_KEY_SYNC,
    FRAME_P2P_RENDEZVOUS_REQUEST, FRAME_P2P_RENDEZVOUS_RESPONSE, FRAME_PRESENCE_PUSH_EVENT,
    FRAME_RECONFIGURE_SESSION_REQUEST, FRAME_RECONFIGURE_SESSION_RESPONSE, FRAME_SESSION_CONTROL,
    FRAME_SET_OBSERVABILITY_CONFIG, FRAME_SET_OBSERVABILITY_RESPONSE, FRAME_SET_RELAY_POLICY,
    FRAME_SET_RELAY_POLICY_RESPONSE, FRAME_START_SESSION_REQUEST, FRAME_START_SESSION_RESPONSE,
    GetHostBootstrapRequest, GetHostBootstrapResponse, HostPresencePushEvent, KeyStateSyncMessage,
    NOTICE_CLIENT_TEARDOWN, NOTICE_DESKTOP_IDLE_STATE, NOTICE_PATH_MIGRATED,
    NOTICE_SET_PRIVACY_CURTAIN, NOTICE_UPDATE_MAX_BITRATE, P2pRendezvousRequest, PERM_CLIPBOARD,
    PERM_FILE, PERM_IME, PERM_INPUT, PERM_LAUNCH, PERM_PRESENCE, ReconfigureSessionRequest,
    ReconfigureSessionResponse, SessionControlNotice, SetRelayPolicyMessage,
    SetRelayPolicyResponse, StartSessionRequest, StartSessionResponse,
    read_control_frame_after_head, read_control_frame_raw, write_control_frame,
};
use crate::relay_gate::legacy_hops_indicator;
use crate::server::{VibeQuicServer, VibeServerState};
use crate::server_conn::SessionTeardownTracker;

impl VibeQuicServer {
    pub(crate) async fn handle_extension_uni_stream(
        recv: &mut quinn::RecvStream,
        state: Arc<VibeServerState>,
        peer: [u8; 32],
        grant: DeviceGrant,
        timing: Arc<crate::input_timing::InputHistory>,
        owner: usize,
    ) -> Result<(), String> {
        let (channel_name, _flags) = read_channel_open_header(recv).await?;
        if channel_name == crate::keyboard_stream::CHANNEL {
            if state.live_permissions(&peer, grant) & PERM_INPUT == 0 {
                return Err("keyboard input not granted".into());
            }
            return crate::keyboard_stream::receive(recv, &state, owner).await;
        }
        while let Ok((ft, raw)) = recv_extension_message_raw(recv).await {
            let live_mask = state.live_permissions(&peer, grant);
            match (channel_name.as_str(), ft) {
                (CHANNEL_IME, EXT_FRAME_IME) if (live_mask & PERM_IME) != 0 => {
                    let msg = ImeTextMessage::decode(raw).map_err(|e| e.to_string())?;
                    if msg.text_utf8.len() > MAX_IME_FRAME_UTF8_BYTES {
                        return Err(format!(
                            "IME frame UTF-8 text exceeds {} bytes",
                            MAX_IME_FRAME_UTF8_BYTES
                        ));
                    }
                    let mut q = state.recent_ime.lock().unwrap();
                    if q.len() >= 32 {
                        q.pop_front();
                    }
                    q.push_back(msg);
                }
                (CHANNEL_TOUCH, EXT_FRAME_TOUCH) if (live_mask & PERM_INPUT) != 0 => {
                    let frame = TouchPenContactFrame::decode_bytes(raw)?;
                    if state.wire_observability_enabled.load(Ordering::Relaxed) {
                        timing.insert(
                            crate::input_timing::key(true, frame.track_id as u8, frame.frame_seq),
                            state.boot_mono.elapsed().as_micros() as u64,
                        );
                    }
                    let mut q = state.recent_touch.lock().unwrap();
                    if q.len() >= 64 {
                        q.pop_front();
                    }
                    q.push_back(frame);
                }
                (CHANNEL_CLIPBOARD, EXT_FRAME_CLIPBOARD) if (live_mask & PERM_CLIPBOARD) != 0 => {
                    let msg = ClipboardMessage::decode(raw).map_err(|e| e.to_string())?;
                    let mut q = state.recent_clipboard.lock().unwrap();
                    if q.len() >= 64 {
                        q.pop_front();
                    }
                    q.push_back(msg);
                }
                (CHANNEL_FILE, EXT_FRAME_FILE) if (live_mask & PERM_FILE) != 0 => {
                    state.pacing_handle.notify_bulk_stream_activity(raw.len());
                    let msg = FileTransferMessage::decode(raw).map_err(|e| e.to_string())?;
                    let mut q = state.recent_files.lock().unwrap();
                    if q.len() >= 4096 {
                        q.pop_front();
                    }
                    q.push_back(msg);
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn bootstrap_reply(
        state: &VibeServerState,
        req: GetHostBootstrapRequest,
        permissions: u32,
    ) -> GetHostBootstrapResponse {
        let b = state.bootstrap.read().unwrap();
        let unmodified =
            !req.cached_applist_etag.is_empty() && req.cached_applist_etag == b.applist_etag;
        let [desktop_width, desktop_height, desktop_fps_x100] = *state.desktop_mode.read().unwrap();
        GetHostBootstrapResponse {
            desktop_width,
            desktop_height,
            desktop_fps_x100,
            experiment_capabilities: crate::performance_options::capabilities(
                state.performance_options.load(Ordering::Acquire),
            ),
            privacy_screen_active: state.privacy_screen_locked.load(Ordering::Acquire),
            server_uuid: b.server_uuid.clone(),
            host_name: b.host_name.clone(),
            running_app_id: b.running_app_id,
            applist_etag: b.applist_etag.clone(),
            applist_unmodified: unmodified,
            capabilities: Some(b.capabilities.clone()),
            apps: if unmodified {
                Vec::new()
            } else {
                b.apps.clone()
            },
            granted_permissions: permissions,
        }
    }

    pub(crate) async fn serve_status_once(
        conn: &Connection,
        state: &VibeServerState,
        peer: [u8; 32],
        grant: DeviceGrant,
    ) -> Result<(), String> {
        // Status connections have no input, media, curtain or session-control handlers.
        let (mut tx, mut rx) = conn.accept_bi().await.map_err(|e| e.to_string())?;
        let (kind, raw) = read_control_frame_raw(&mut rx).await?;
        if kind != FRAME_BOOTSTRAP_REQUEST {
            return Err("expected status request".into());
        }
        let permissions = state.authorized_ed25519.get(&peer).map_or(0, |current| {
            current.permissions_mask & grant.permissions_mask
        });
        if permissions & PERM_PRESENCE == 0 {
            return Err("presence not granted".into());
        }
        let req = GetHostBootstrapRequest::decode(raw).map_err(|e| e.to_string())?;
        let response = Self::bootstrap_reply(state, req, permissions);
        write_control_frame(&mut tx, FRAME_BOOTSTRAP_RESPONSE, &response).await?;
        let _ = tx.finish();
        let _ = tx.stopped().await;
        Ok(())
    }

    pub(crate) async fn handle_bi_stream(
        send: &mut quinn::SendStream,
        recv: &mut quinn::RecvStream,
        conn: &Connection,
        state: Arc<VibeServerState>,
        peer: [u8; 32],
        grant: DeviceGrant,
        teardown_tracker: Arc<SessionTeardownTracker>,
    ) -> Result<(), String> {
        let mut head = [0u8; 4];
        recv.read_exact(&mut head)
            .await
            .map_err(|e| e.to_string())?;
        if &head == VCH_MAGIC {
            let (channel_name, _flags) = read_channel_open_header_after_magic(recv).await?;
            if channel_name == CHANNEL_CLIPBOARD {
                return crate::clipboard_sync::serve_live(send, recv, conn, state).await;
            }
            if channel_name == CHANNEL_FILE {
                let maybe_peer = state
                    .active_connection
                    .read()
                    .unwrap()
                    .as_ref()
                    .filter(|c| c.conn.stable_id() == conn.stable_id())
                    .map(|c| c.pubkey);
                if let Some(peer) = maybe_peer {
                    let res = crate::file_transfer::serve_bi_stream_after_header(
                        send, recv, state, peer, grant,
                    )
                    .await;
                    let _ = send.finish();
                    return res;
                }
                return Ok(());
            }
            if channel_name == CHANNEL_PRESENCE
                && (state.live_permissions(&peer, grant) & PERM_PRESENCE) != 0
            {
                let mut sub = state.presence_tx.subscribe();
                let initial = {
                    let b = state.bootstrap.read().unwrap();
                    HostPresencePushEvent {
                        sequence: state.presence_seq.load(Ordering::Relaxed),
                        event_kind: 1,
                        running_app_id: b.running_app_id,
                        running_app_title: b.running_app_title.clone(),
                        active_width: b.active_width,
                        active_height: b.active_height,
                        active_fps_x100: b.active_fps_x100,
                        applist_etag: b.applist_etag.clone(),
                    }
                };
                write_control_frame(send, FRAME_PRESENCE_PUSH_EVENT, &initial).await?;
                while let Ok(ev) = sub.recv().await {
                    if write_control_frame(send, FRAME_PRESENCE_PUSH_EVENT, &ev)
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            }
            return Ok(());
        }

        let mut pending_first = Some(head);
        loop {
            let (ft, raw) = if let Some(h) = pending_first.take() {
                read_control_frame_after_head(recv, h).await?
            } else {
                let Ok(pair) = read_control_frame_raw(recv).await else {
                    break;
                };
                pair
            };

            let live_mask = state.live_permissions(&peer, grant);
            match ft {
                FRAME_BOOTSTRAP_REQUEST => {
                    let req = GetHostBootstrapRequest::decode(raw).map_err(|e| e.to_string())?;
                    let resp = Self::bootstrap_reply(&state, req, live_mask);
                    write_control_frame(send, FRAME_BOOTSTRAP_RESPONSE, &resp).await?;
                }
                crate::protocol::FRAME_DISPLAY_SCALE_REQUEST => {
                    let req = crate::display_scale::ScaleRequest::decode(raw)
                        .map_err(|e| e.to_string())?;
                    let answer = crate::display_scale::submit(&state, conn, req).await;
                    write_control_frame(
                        send,
                        crate::protocol::FRAME_DISPLAY_SCALE_RESPONSE,
                        &answer,
                    )
                    .await?;
                }
                crate::protocol::FRAME_EXPERIMENT_REQUEST => {
                    let request = crate::experiment_control::Change::decode(raw)
                        .map_err(|e| e.to_string())?;
                    let answer = crate::experiment_control::submit(&state, conn, request).await;
                    write_control_frame(send, crate::protocol::FRAME_EXPERIMENT_RESPONSE, &answer)
                        .await?;
                }
                FRAME_START_SESSION_REQUEST => {
                    let mut req = StartSessionRequest::decode(raw).map_err(|e| e.to_string())?;
                    // App 0 is the NV sidecar. Only a real launch may start desktop capture.
                    let launch_video = req.app_id != 0;
                    let prepare_p2p = launch_video
                        && req.client_media_catalog.as_ref().is_some_and(|cat| {
                            cat.extensions.iter().any(|ext| {
                                ext.namespace_uri == crate::nat_rendezvous::warm::URI
                                    && ext.version == 1
                                    && !ext.critical
                                    && ext.payload.is_empty()
                            })
                        });
                    let duplex_debug = req.client_media_catalog.as_ref().is_some_and(|catalog| {
                        catalog
                            .extensions
                            .iter()
                            .any(|e| e.namespace_uri == crate::network_debug::URI && e.version == 1)
                    });
                    let requested_size = (req.width, req.height);
                    let offer = crate::experiment_control::Offer::from_request(&req);
                    let display_controls = state
                        .bootstrap
                        .read()
                        .unwrap()
                        .capabilities
                        .virtual_display_capable;
                    let physical = req.adjust_physical_display
                        && !req.virtual_display_as_secondary
                        && !req.request_virtual_display
                        && (display_controls || state.host_actions.enabled.load(Ordering::Acquire));
                    let base_display_mode = if physical {
                        3
                    } else if !display_controls {
                        0
                    } else if req.virtual_display_as_secondary {
                        1
                    } else if req.request_virtual_display {
                        2
                    } else {
                        0
                    } | (u32::from(req.stretch_to_fit) << 8);
                    let privacy_ext = req.client_media_catalog.as_ref().and_then(|cat| {
                        cat.extensions
                            .iter()
                            .find(|e| {
                                e.namespace_uri == crate::protocol::PRIVACY_OPTIONS_EXT_URI
                                    && e.version == 1
                            })
                            .and_then(|e| e.payload.first().copied())
                    });
                    let base_audio_mode = req
                        .client_media_catalog
                        .as_ref()
                        .and_then(|cat| {
                            cat.extensions
                                .iter()
                                .find(|e| {
                                    e.namespace_uri == crate::protocol::AUDIO_OUTPUT_EXT_URI
                                        && e.version == 1
                                })
                                .and_then(|e| e.payload.first().copied())
                        })
                        .map(u32::from)
                        .filter(|&m| m <= crate::protocol::AUDIO_OUTPUT_BOTH)
                        .unwrap_or(crate::protocol::AUDIO_OUTPUT_CONTROLLER);
                    let local_cursor = req.prefer_local_cursor_channel;
                    let launch = if live_mask & PERM_LAUNCH != 0
                        && (display_controls || privacy_ext.is_none_or(|flags| flags & 3 == 0))
                    {
                        state.host_actions.start(&state, conn, &req, physical).await
                    } else {
                        Err("launch permission required")
                    };
                    if launch.is_ok()
                        && launch_video
                        && req.request_mic_uplink
                        && live_mask & crate::protocol::PERM_MIC_UPLINK != 0
                    {
                        req.request_mic_uplink = state.mic_probe.available(&state).await;
                    }
                    let mut resp = {
                        let active = state.active_connection.read().unwrap();
                        let Some(client) = active
                            .as_ref()
                            .filter(|c| c.conn.stable_id() == conn.stable_id())
                        else {
                            return Err("superseded connection".into());
                        };
                        let permissions_mask = client.permissions(&state);
                        if permissions_mask & PERM_LAUNCH == 0 {
                            StartSessionResponse {
                                accepted: false,
                                error_message: "launch permission required".into(),
                                ..Default::default()
                            }
                        } else if !display_controls
                            && privacy_ext.is_some_and(|flags| flags & 3 != 0)
                        {
                            // Never start an unprotected stream on a host without a curtain.
                            StartSessionResponse {
                                error_message: crate::protocol::PRIVACY_UNAVAILABLE.into(),
                                ..Default::default()
                            }
                        } else if let Err(reason) = &launch {
                            StartSessionResponse {
                                error_message: (*reason).into(),
                                ..Default::default()
                            }
                        } else {
                            client.media_session_id.store(0, Ordering::Release);
                            Self::process_start_session(
                                &state,
                                conn,
                                DeviceGrant { permissions_mask },
                                req,
                            )
                        }
                    };
                    // The peer may act on a successful response immediately. Publish
                    // all authorized settings and the session ID before sending it.
                    if launch_video && resp.accepted {
                        let active = state.active_connection.read().unwrap();
                        if let Some(client) = active.as_ref()
                            && client.conn.stable_id() == conn.stable_id()
                            && conn.close_reason().is_none()
                            && client.permissions(&state) & PERM_LAUNCH != 0
                        {
                            *state.last_client_ed25519_hex.write().unwrap() =
                                Some(hex_encode(&client.pubkey));
                            state
                                .last_disconnect_was_graceful
                                .store(false, Ordering::Release);
                            // Never apply a predecessor's queued teardown to a new launch.
                            state.privacy_curtain_events.lock().unwrap().clear();
                            if let Some(pbits) = privacy_ext {
                                let pscreen = (pbits & 0x02) != 0;
                                let pcurtain = pscreen || (pbits & 0x01) != 0;
                                if pscreen {
                                    state.privacy_screen_locked.store(true, Ordering::Release);
                                }
                                if pcurtain || state.privacy_screen_locked.load(Ordering::Acquire) {
                                    client.curtain_enabled.store(true, Ordering::Release);
                                    state.push_privacy_curtain_event(1);
                                }
                            } else if state.privacy_screen_locked.load(Ordering::Acquire) {
                                client.curtain_enabled.store(true, Ordering::Release);
                                state.push_privacy_curtain_event(1);
                            }
                            client
                                .base_display_mode
                                .store(base_display_mode, Ordering::Release);
                            let eff_display_mode =
                                if state.privacy_screen_locked.load(Ordering::Acquire) {
                                    (base_display_mode & crate::protocol::DISPLAY_MODE_STRETCH_BIT)
                                        | 2
                                        | crate::protocol::DISPLAY_MODE_PRIVACY_SCREEN_BIT
                                } else {
                                    base_display_mode
                                };
                            client
                                .display_mode
                                .store(eff_display_mode, Ordering::Release);
                            client
                                .base_audio_mode
                                .store(base_audio_mode, Ordering::Release);
                            let eff_audio_mode =
                                if state.privacy_screen_locked.load(Ordering::Acquire) {
                                    crate::protocol::AUDIO_OUTPUT_CONTROLLER
                                } else {
                                    base_audio_mode
                                };
                            client.audio_mode.store(eff_audio_mode, Ordering::Release);
                            state
                                .last_effective_audio_mode
                                .store(eff_audio_mode, Ordering::Release);
                            client.local_cursor.store(local_cursor, Ordering::Release);
                            let plan = crate::performance_options::plan(
                                resp.performance_flags,
                                resp.negotiated_codec,
                                requested_size.0,
                                requested_size.1,
                            );
                            client.performance_plan.store(
                                crate::performance_options::with_capabilities(
                                    plan,
                                    resp.experiment_capabilities,
                                ),
                                Ordering::Release,
                            );
                            client.experiments.begin(offer, &resp);
                            client.patches.start(if resp.desktop_patches {
                                resp.session_id
                            } else {
                                0
                            });
                            client.publish_media_session(&state, &mut resp);
                            state.host_pump.notify();
                            state.note_device_access(client.pubkey);
                            crate::network_debug::HostDebug::begin(
                                &state,
                                conn,
                                resp.session_id,
                                duplex_debug,
                                resp.wire_observability_active,
                            );
                        } else {
                            return Err("session superseded or permission revoked".into());
                        }
                    }
                    drop(launch);
                    // Never hold the owner lock across QUIC writes. A failed
                    // response retires only this launch, never a newer owner.
                    if let Err(error) =
                        write_control_frame(send, FRAME_START_SESSION_RESPONSE, &resp).await
                    {
                        if launch_video
                            && resp.accepted
                            && let Some(client) = state.streaming_client()
                            && client.conn.stable_id() == conn.stable_id()
                            && client
                                .media_session_id
                                .compare_exchange(
                                    resp.session_id,
                                    0,
                                    Ordering::AcqRel,
                                    Ordering::Acquire,
                                )
                                .is_ok()
                        {
                            conn.close(VarInt::from_u32(0), b"session response unavailable");
                        }
                        return Err(error);
                    }
                    if prepare_p2p && resp.accepted && resp.p2p_rendezvous {
                        crate::nat_rendezvous::warm::prepare(&state, conn, resp.session_id);
                    }
                }
                FRAME_RECONFIGURE_SESSION_REQUEST => {
                    let req = ReconfigureSessionRequest::decode(raw).map_err(|e| e.to_string())?;
                    let action = state.host_actions.reconfigure(&state, conn, &req).await;
                    let resp = if let Err(reason) = &action {
                        ReconfigureSessionResponse {
                            error_message: (*reason).into(),
                            ..Default::default()
                        }
                    } else if state
                        .streaming_client()
                        .is_some_and(|c| c.conn.stable_id() == conn.stable_id())
                    {
                        Self::process_reconfigure_session(&state, req)
                    } else {
                        ReconfigureSessionResponse {
                            applied: false,
                            error_message: "no authorized media session".into(),
                            ..Default::default()
                        }
                    };
                    drop(action);
                    write_control_frame(send, FRAME_RECONFIGURE_SESSION_RESPONSE, &resp).await?;
                }
                crate::protocol::FRAME_CURSOR_MODE => {
                    use crate::protocol::{CursorRenderMode, FRAME_CURSOR_MODE_RESPONSE};
                    let req = CursorRenderMode::decode(raw).map_err(|e| e.to_string())?;
                    let applied = state
                        .streaming_client()
                        .filter(|c| c.conn.stable_id() == conn.stable_id())
                        .map(|c| c.local_cursor.store(req.local, Ordering::Release))
                        .is_some();
                    let reply = CursorRenderMode {
                        local: req.local,
                        applied,
                    };
                    write_control_frame(send, FRAME_CURSOR_MODE_RESPONSE, &reply).await?;
                }
                crate::protocol::FRAME_PRIVACY_SCREEN_MODE => {
                    use crate::protocol::{
                        DISPLAY_MODE_PRIVACY_SCREEN_BIT, FRAME_PRIVACY_SCREEN_MODE_RESPONSE,
                        PrivacyScreenMode,
                    };
                    let req = PrivacyScreenMode::decode(raw).map_err(|e| e.to_string())?;
                    let supported = state
                        .bootstrap
                        .read()
                        .unwrap()
                        .capabilities
                        .virtual_display_capable;
                    // Serialize the check and mutation with teardown, replacement
                    // and launch. A stale handle must never clear another lock.
                    let revision = {
                        #[allow(clippy::readonly_write_lock)]
                        let active = state.active_connection.write().unwrap();
                        if let Some(client) = active.as_ref().filter(|c| {
                            let session = c.media_session_id.load(Ordering::Acquire);
                            supported
                                && c.conn.stable_id() == conn.stable_id()
                                && c.conn.close_reason().is_none()
                                && session != 0
                                && (req.session == 0 || session == req.session)
                                && c.permissions(&state) & PERM_LAUNCH != 0
                        }) {
                            state
                                .privacy_screen_locked
                                .store(req.enabled, Ordering::Release);
                            let base = client.base_display_mode.load(Ordering::Acquire);
                            let next_mode = if req.enabled {
                                (base & crate::protocol::DISPLAY_MODE_STRETCH_BIT)
                                    | 2
                                    | DISPLAY_MODE_PRIVACY_SCREEN_BIT
                            } else {
                                base
                            };
                            client.display_mode.store(next_mode, Ordering::Release);
                            let eff_audio = if req.enabled {
                                crate::protocol::AUDIO_OUTPUT_CONTROLLER
                            } else {
                                client
                                    .base_audio_mode
                                    .load(Ordering::Acquire)
                                    .min(crate::protocol::AUDIO_OUTPUT_BOTH)
                            };
                            client.audio_mode.store(eff_audio, Ordering::Release);
                            state
                                .last_effective_audio_mode
                                .store(eff_audio, Ordering::Release);
                            let curtain_on = req.enabled || req.restore_curtain;
                            client.curtain_enabled.store(curtain_on, Ordering::Release);
                            state.push_privacy_curtain_event(u8::from(curtain_on));
                            state.privacy_revision.fetch_add(1, Ordering::AcqRel) + 1
                        } else {
                            0
                        }
                    };
                    let reply = PrivacyScreenMode {
                        enabled: req.enabled,
                        restore_curtain: req.restore_curtain,
                        applied: revision != 0,
                        session: req.session,
                        revision,
                    };
                    write_control_frame(send, FRAME_PRIVACY_SCREEN_MODE_RESPONSE, &reply).await?;
                }
                crate::protocol::FRAME_AUDIO_OUTPUT_MODE => {
                    use crate::protocol::{
                        AUDIO_OUTPUT_BOTH, AUDIO_OUTPUT_CONTROLLER, AudioOutputModeMessage,
                        FRAME_AUDIO_OUTPUT_MODE_RESPONSE,
                    };
                    let req = AudioOutputModeMessage::decode(raw).map_err(|e| e.to_string())?;
                    let (applied, effective_mode) = if let Some(client) = state
                        .streaming_client()
                        .filter(|c| c.conn.stable_id() == conn.stable_id())
                    {
                        let locked = state.privacy_screen_locked.load(Ordering::Acquire);
                        if req.mode > AUDIO_OUTPUT_BOTH
                            || (locked && req.mode != AUDIO_OUTPUT_CONTROLLER)
                        {
                            (false, client.audio_mode.load(Ordering::Acquire))
                        } else {
                            client.base_audio_mode.store(req.mode, Ordering::Release);
                            client.audio_mode.store(req.mode, Ordering::Release);
                            state
                                .last_effective_audio_mode
                                .store(req.mode, Ordering::Release);
                            (true, req.mode)
                        }
                    } else {
                        (false, AUDIO_OUTPUT_CONTROLLER)
                    };
                    let reply = AudioOutputModeMessage {
                        mode: req.mode,
                        applied,
                        effective_mode,
                    };
                    write_control_frame(send, FRAME_AUDIO_OUTPUT_MODE_RESPONSE, &reply).await?;
                }
                FRAME_SET_OBSERVABILITY_CONFIG => {
                    let cfg = SetObservabilityConfig::decode(raw).map_err(|e| e.to_string())?;
                    let interval = cfg.sample_interval_frames.max(1);
                    if !crate::network_debug::set_if_current(
                        &state,
                        Some(conn.stable_id()),
                        None,
                        cfg.enable_wire_timestamps,
                        interval,
                    ) {
                        let off = SetObservabilityResponse {
                            wire_timestamps_active: false,
                            effective_sample_interval_frames: 0,
                        };
                        write_control_frame(send, FRAME_SET_OBSERVABILITY_RESPONSE, &off).await?;
                        continue;
                    }
                    let resp = SetObservabilityResponse {
                        wire_timestamps_active: cfg.enable_wire_timestamps,
                        effective_sample_interval_frames: interval,
                    };
                    write_control_frame(send, FRAME_SET_OBSERVABILITY_RESPONSE, &resp).await?;
                }
                FRAME_INPUT_KEY_SYNC if (live_mask & PERM_INPUT) != 0 => {
                    let mut sync_msg =
                        KeyStateSyncMessage::decode(raw).map_err(|e| e.to_string())?;
                    sync_msg.pressed_vk_codes = sync_msg
                        .pressed_vk_codes
                        .into_iter()
                        .filter_map(|vk| {
                            let norm = crate::dgram_input::InputEdgeEvent::normalize_vk_code(
                                (vk & 0xFFFF) as u16,
                            );
                            (norm != 0).then_some(u32::from(norm))
                        })
                        .collect();
                    let mut q = state.recent_key_syncs.lock().unwrap();
                    if q.len() >= 32 {
                        q.pop_front();
                    }
                    q.push_back(sync_msg);
                }
                FRAME_SET_RELAY_POLICY => {
                    let pol = SetRelayPolicyMessage::decode(raw).map_err(|e| e.to_string())?;
                    // A status query or a stale handle must not authorize another controller's media.
                    {
                        let owners = state.active_connection.read().unwrap();
                        let Some(_) = owners.as_ref().filter(|owner| {
                            owner.conn.stable_id() == conn.stable_id()
                                && owner.media_session_id.load(Ordering::Acquire) != 0
                                && owner.permissions(&state) & PERM_LAUNCH != 0
                        }) else {
                            return Err("no active video session".into());
                        };
                        state.relay_breaker.set_relay_policy(
                            pol.allow_single_session_relay
                                && !state.hybrid_socket.mesh_requires_direct(),
                            pol.relay_max_bitrate_kbps,
                        );
                    }
                    let cap = state.relay_breaker.effective_bitrate_cap_kbps();
                    let decision = {
                        let mut gcc = state.gcc.lock().unwrap();
                        gcc.set_relay_bitrate_cap(cap);
                        gcc.current_decision(LossRecoveryAction::None)
                    };
                    state
                        .pacing_handle
                        .update_recommended_kbps(decision.recommended_encoder_bitrate_kbps);
                    state
                        .pacing_handle
                        .set_pacing_burst_slack_x100(decision.pacing_burst_slack_x100);
                    if let Ok(mut abr) = state.latest_abr.write() {
                        *abr = decision;
                    }
                    let resp = SetRelayPolicyResponse {
                        relay_allowed: state.relay_breaker.is_single_session_relay_allowed(),
                        active_route_cost: legacy_hops_indicator(state.relay_breaker.link_class()),
                        effective_cap_kbps: cap.unwrap_or(decision.target_max_bitrate_kbps),
                    };
                    write_control_frame(send, FRAME_SET_RELAY_POLICY_RESPONSE, &resp).await?;
                }
                FRAME_P2P_RENDEZVOUS_REQUEST if (live_mask & PERM_LAUNCH) != 0 => {
                    let req = P2pRendezvousRequest::decode(raw).map_err(|e| e.to_string())?;
                    let resp =
                        crate::nat_rendezvous::handle_server_p2p_rendezvous(&state, conn, req)
                            .await;
                    write_control_frame(send, FRAME_P2P_RENDEZVOUS_RESPONSE, &resp).await?;
                }
                FRAME_SESSION_CONTROL => {
                    let notice = SessionControlNotice::decode(raw).map_err(|e| e.to_string())?;
                    match notice.kind {
                        NOTICE_UPDATE_MAX_BITRATE if notice.target_max_bitrate_kbps > 0 => {
                            if state.relay_breaker.is_single_session_relay_allowed()
                                && state.relay_breaker.is_metered_relay()
                            {
                                state
                                    .relay_breaker
                                    .set_relay_policy(true, notice.target_max_bitrate_kbps);
                            }
                            let relay_cap = state.relay_breaker.effective_bitrate_cap_kbps();
                            let decision = {
                                let mut gcc = state.gcc.lock().unwrap();
                                if state.relay_breaker.is_metered_relay() {
                                    gcc.set_relay_bitrate_cap(relay_cap);
                                }
                                gcc.set_target_max_bitrate_kbps(notice.target_max_bitrate_kbps);
                                gcc.current_decision(LossRecoveryAction::None)
                            };
                            state
                                .pacing_handle
                                .update_recommended_kbps(decision.recommended_encoder_bitrate_kbps);
                            if let Ok(mut abr) = state.latest_abr.write() {
                                *abr = decision;
                            }
                        }
                        NOTICE_DESKTOP_IDLE_STATE => {
                            let is_idle = notice.ltr_slot_id != 0;
                            state.pacing_handle.set_desktop_idle(is_idle);
                            state.gcc.lock().unwrap().notify_desktop_idle(is_idle);
                        }
                        NOTICE_PATH_MIGRATED => {
                            state.check_and_handle_remote_addr_migration(conn);
                            let cap = state.relay_breaker.effective_bitrate_cap_kbps();
                            state
                                .migration_baseline_path_responses
                                .store(conn.stats().frame_rx.path_response, Ordering::Release);
                            state.pacing_handle.enter_connection_migration(conn);
                            let decision = {
                                let mut gcc = state.gcc.lock().unwrap();
                                gcc.on_path_changed(cap);
                                gcc.enter_transient_handover_clamp(
                                    MIGRATION_UNVALIDATED_CAP_KBPS as u32,
                                );
                                gcc.set_migration_path_validated(false);
                                gcc.current_decision(LossRecoveryAction::None)
                            };
                            state
                                .pacing_handle
                                .update_recommended_kbps(decision.recommended_encoder_bitrate_kbps);
                            state
                                .pacing_handle
                                .set_pacing_burst_slack_x100(decision.pacing_burst_slack_x100);
                            if let Ok(mut abr) = state.latest_abr.write() {
                                *abr = decision;
                            }
                        }
                        NOTICE_SET_PRIVACY_CURTAIN => {
                            let requested = notice
                                .extra_payload
                                .first()
                                .copied()
                                .map_or(notice.ltr_slot_id != 0, |b| b != 0);
                            if requested
                                && !state
                                    .bootstrap
                                    .read()
                                    .unwrap()
                                    .capabilities
                                    .virtual_display_capable
                            {
                                continue;
                            }
                            // Hold the owner lock through publication so a late enable
                            // cannot land after that session's teardown dismissal.
                            let active = state.active_connection.read().unwrap();
                            if let Some(client) = active.as_ref().filter(|c| {
                                c.conn.stable_id() == conn.stable_id()
                                    && c.media_session_id.load(Ordering::Acquire) != 0
                                    && c.conn.close_reason().is_none()
                                    && c.permissions(&state) & PERM_LAUNCH != 0
                            }) {
                                if state.privacy_screen_locked.load(Ordering::Acquire) && !requested
                                {
                                    client.curtain_enabled.store(true, Ordering::Release);
                                } else {
                                    client.curtain_enabled.store(requested, Ordering::Release);
                                    state.push_privacy_curtain_event(u8::from(requested));
                                }
                            }
                        }
                        NOTICE_CLIENT_TEARDOWN => {
                            teardown_tracker.mark_graceful_teardown(&state);
                            conn.close(VarInt::from_u32(0), b"client-teardown");
                            break;
                        }
                        _ => {}
                    }
                }
                _ => break,
            }
        }
        Ok(())
    }
}
