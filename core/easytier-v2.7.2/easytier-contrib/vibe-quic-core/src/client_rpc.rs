//! Client RPC, unified `PersistentUniChannel` extension streams (`vsp.ime.v1`, `vsp.clipboard.v1`,
//! `vsp.touch.v1`, 4-lane `vsp.file.v1` pool), live host privacy curtain (`NOTICE_SET_PRIVACY_CURTAIN = 7`),
//! graceful client teardown (`NOTICE_CLIENT_TEARDOWN`), 3-slot `RollingKeyEdgeRing` input sender,
//! `LTR-R5-01` lock-serialized `send_transport_feedback`, and monotonic `u32` uplink mic `tw_seq`.

use std::sync::atomic::Ordering;

use prost::Message;
use quinn::VarInt;

use crate::audio_duplex::AudioUplinkMicHeader;
use crate::channels::{
    CHANNEL_PRESENCE, ClipboardMessage, FileTransferMessage, ImeTextMessage,
    MAX_IME_FRAME_UTF8_BYTES, TouchPenContactFrame, split_utf8_codepoint_chunks,
    write_channel_open_header,
};
use crate::client::VibeQuicClient;
use crate::crypto_pair::hex_encode;
use crate::observability::{E2eFrameDiagnostic, SetObservabilityConfig, SetObservabilityResponse};
use crate::protocol::{
    FRAME_BOOTSTRAP_REQUEST, FRAME_BOOTSTRAP_RESPONSE, FRAME_INPUT_KEY_SYNC,
    FRAME_PRESENCE_PUSH_EVENT, FRAME_RECONFIGURE_SESSION_REQUEST,
    FRAME_RECONFIGURE_SESSION_RESPONSE, FRAME_SESSION_CONTROL, FRAME_SET_OBSERVABILITY_CONFIG,
    FRAME_SET_OBSERVABILITY_RESPONSE, FRAME_SET_RELAY_POLICY, FRAME_SET_RELAY_POLICY_RESPONSE,
    FRAME_START_SESSION_REQUEST, FRAME_START_SESSION_RESPONSE, GetHostBootstrapRequest,
    GetHostBootstrapResponse, HostPresencePushEvent, InputSnapshotPacket, KeyStateSyncMessage,
    NOTICE_CLIENT_TEARDOWN, NOTICE_SET_PRIVACY_CURTAIN, NOTICE_UPDATE_MAX_BITRATE,
    ReconfigureSessionRequest, ReconfigureSessionResponse, SessionControlNotice,
    SetRelayPolicyMessage, SetRelayPolicyResponse, StartSessionRequest, StartSessionResponse,
    TransportFeedbackPacket, read_control_frame_raw, write_control_frame,
};
use crate::seq_arith::seq_ge_u32;

impl VibeQuicClient {
    /// A read-only, presence-authorized lookup, safe while another controller is connected.
    pub async fn query_status(
        address: std::net::SocketAddr,
        id: &crate::crypto_pair::VibeIdentity,
        peer: [u8; 32],
        route: crate::controller_route::ControllerRoute,
    ) -> Result<GetHostBootstrapResponse, String> {
        let bind = if address.is_ipv6() {
            "[::]:0"
        } else {
            "0.0.0.0:0"
        };
        let socket = crate::transport::VibeHybridUdpSocket::bind_hybrid(bind.parse().unwrap(), 2)
            .map_err(|e| e.to_string())?;
        socket.set_client_canonical_remote(Some(address));
        let (_endpoint, conn, _, _) = Self::pinned_transport(
            socket,
            address,
            id,
            peer,
            crate::congestion::KeepAliveTier::ForegroundPresence,
            route,
            crate::protocol::ALPN_VIBE_STATUS,
        )
        .await?;
        let (mut tx, mut rx) = conn.open_bi().await.map_err(|e| e.to_string())?;
        let req = GetHostBootstrapRequest {
            protocol_version: 1,
            cached_applist_etag: String::new(),
        };
        write_control_frame(&mut tx, FRAME_BOOTSTRAP_REQUEST, &req).await?;
        let _ = tx.finish();
        let (kind, raw) = read_control_frame_raw(&mut rx).await?;
        conn.close(VarInt::from_u32(0), b"status-received");
        if kind != FRAME_BOOTSTRAP_RESPONSE {
            return Err("expected bootstrap response".into());
        }
        GetHostBootstrapResponse::decode(raw).map_err(|e| e.to_string())
    }

    async fn send_control_rpc<Req: prost::Message, Resp: prost::Message + Default>(
        &self,
        req_type: u8,
        expected_resp_type: u8,
        req: &Req,
    ) -> Result<Resp, String> {
        let mut guard = self.persistent_ctrl_bi.lock().await;
        if let Some((ref mut send, ref mut recv)) = *guard
            && write_control_frame(send, req_type, req).await.is_ok()
            && let Ok((ft, raw)) = read_control_frame_raw(recv).await
        {
            if ft != expected_resp_type {
                return Err(format!("unexpected frame type {}", ft));
            }
            return Resp::decode(raw).map_err(|e| e.to_string());
        }
        let (mut send, mut recv) = self.connection.open_bi().await.map_err(|e| e.to_string())?;
        write_control_frame(&mut send, req_type, req).await?;
        let (ft, raw) = read_control_frame_raw(&mut recv).await?;
        *guard = Some((send, recv));
        if ft != expected_resp_type {
            return Err(format!("unexpected frame type {}", ft));
        }
        Resp::decode(raw).map_err(|e| e.to_string())
    }

    pub async fn fetch_bootstrap(
        &self,
        cached_applist_etag: &str,
    ) -> Result<GetHostBootstrapResponse, String> {
        let req = GetHostBootstrapRequest {
            cached_applist_etag: cached_applist_etag.to_string(),
            protocol_version: 1,
        };
        let resp: GetHostBootstrapResponse = self
            .send_control_rpc(FRAME_BOOTSTRAP_REQUEST, FRAME_BOOTSTRAP_RESPONSE, &req)
            .await?;
        self.privacy.bootstrap(resp.privacy_screen_active);
        self.host_virtual_display_capable.store(
            resp.capabilities
                .as_ref()
                .is_some_and(|c| c.virtual_display_capable),
            Ordering::Release,
        );
        Ok(resp)
    }

    pub async fn subscribe_presence(&self) -> Result<HostPresencePushEvent, String> {
        let (mut send, mut recv) = self.connection.open_bi().await.map_err(|e| e.to_string())?;
        write_channel_open_header(&mut send, CHANNEL_PRESENCE, 0).await?;
        let _ = send.finish();

        let (ft, raw) = read_control_frame_raw(&mut recv).await?;
        if ft != FRAME_PRESENCE_PUSH_EVENT {
            return Err("expected initial HostPresencePushEvent".to_string());
        }
        let initial = HostPresencePushEvent::decode(raw).map_err(|e| e.to_string())?;
        self.received_presence_events
            .lock()
            .unwrap()
            .push_back(initial.clone());

        let pq = self.received_presence_events.clone();
        tokio::spawn(async move {
            while let Ok((ft, raw)) = read_control_frame_raw(&mut recv).await {
                if ft == FRAME_PRESENCE_PUSH_EVENT
                    && let Ok(ev) = HostPresencePushEvent::decode(raw)
                {
                    let mut g = pq.lock().unwrap();
                    if g.len() >= 64 {
                        g.pop_front();
                    }
                    g.push_back(ev);
                }
            }
        });
        Ok(initial)
    }

    pub async fn start_session(
        &self,
        req: &StartSessionRequest,
    ) -> Result<StartSessionResponse, String> {
        let mut experiments = self.experiments.lock().await;
        self.microphone.begin(0);
        self.pointer.clear();
        // The proxy exit can look like a direct LAN endpoint to the host.
        // Never negotiate direct desktop updates for this route.
        let prepare = !self.via_socks5
            && req.app_id != 0
            && self.is_currently_overlay_routed()
            && self
                .hybrid_socket
                .needs_physical_upgrade(self.tunnel_server_peer_id());
        use crate::performance_options as opt;
        let catalog = req.client_media_catalog.as_ref();
        let saved = opt::requested(catalog);
        let formats = if req.app_id != 0 && !req.enable_hdr10 {
            opt::offered(catalog)
        } else {
            0
        };
        let request = opt::controller_requests(saved, formats);
        let mut adjusted;
        let clear_relay =
            req.allow_single_session_relay && self.hybrid_socket.mesh_requires_direct();
        let req = if clear_relay
            || self.via_socks5
            || prepare
            || request != saved
            || catalog.is_some_and(|c| {
                c.extensions
                    .iter()
                    .any(|e| e.namespace_uri == crate::nat_rendezvous::warm::URI)
            }) {
            adjusted = req.clone();
            if clear_relay {
                adjusted.allow_single_session_relay = false;
            }
            if let Some(catalog) = adjusted.client_media_catalog.as_mut() {
                catalog.extensions.retain(|e| {
                    e.namespace_uri != crate::nat_rendezvous::warm::URI
                        && (!self.via_socks5 || e.namespace_uri != crate::desktop_patch::URI)
                });
                if request != saved {
                    catalog
                        .extensions
                        .retain(|e| e.namespace_uri != opt::REQUESTS);
                    catalog.extensions.push(opt::requests(request as u8));
                }
                if prepare {
                    catalog.extensions.push(crate::nat_rendezvous::warm::hint());
                }
            }
            &adjusted
        } else {
            req
        };
        if req.target_max_bitrate_kbps > 0 {
            self.pacing_handle
                .update_recommended_kbps(req.target_max_bitrate_kbps);
        }
        let resp: StartSessionResponse = self
            .send_control_rpc(
                FRAME_START_SESSION_REQUEST,
                FRAME_START_SESSION_RESPONSE,
                req,
            )
            .await?;
        let peer = crate::performance_options::offered(req.client_media_catalog.as_ref());
        let requested = crate::performance_options::requested(req.client_media_catalog.as_ref());
        if resp
            .experiment_capabilities
            .is_some_and(|mask| mask > 255 || resp.performance_flags & !mask != 0)
            || resp.performance_flags & !((crate::performance_options::LOCAL | peer) & requested)
                != 0
        {
            return Err("unadvertised video option".into());
        }
        if resp.performance_flags & crate::performance_options::CENTER != 0
            && (!crate::performance_options::center_allowed(peer, peer, req)
                || resp.desktop_patches
                || resp.performance_flags & crate::performance_options::PATCH_MODES != 0)
        {
            return Err("incompatible fixed-center desktop options".into());
        }
        if let Some(window) = &self.hybrid_socket.media_window {
            window.select(
                resp.accepted && req.app_id != 0 && !self.via_socks5,
                resp.desktop_patches
                    && resp.performance_flags & crate::performance_options::MOVES != 0,
            );
        }
        experiments.begin(req, &resp);
        if resp.accepted {
            self.configure_video_queue(req.fps_x100);
        }
        let session = if resp.accepted && req.app_id != 0 {
            resp.session_id
        } else {
            0
        };
        self.ime_writes.begin(session);
        self.network_debug.begin(session);
        self.timing
            .enable(resp.accepted && req.enable_wire_observability);
        self.performance_plan.store(
            if resp.accepted {
                let plan = crate::performance_options::plan(
                    resp.performance_flags,
                    resp.negotiated_codec,
                    req.width,
                    req.height,
                );
                crate::performance_options::with_capabilities(plan, resp.experiment_capabilities)
            } else {
                0
            },
            std::sync::atomic::Ordering::Release,
        );
        self.privacy
            .begin(session, resp.accepted && resp.privacy_screen_active);
        self.microphone.begin(
            if req.request_mic_uplink
                && resp
                    .negotiated_audio
                    .as_ref()
                    .is_some_and(|a| a.uplink_mic_active)
            {
                session
            } else {
                0
            },
        );
        self.tw_arrival_tracker.lock().unwrap().reset_media_stats();
        self.desktop_patches.start_with_flags(
            if resp.accepted
                && resp.desktop_patches
                && req.client_media_catalog.as_ref().is_some_and(|catalog| {
                    catalog
                        .extensions
                        .iter()
                        .any(|e| e.namespace_uri == crate::desktop_patch::URI && e.version == 1)
                })
            {
                resp.session_id
            } else {
                0
            },
            resp.performance_flags,
        );
        if resp.accepted && resp.negotiated_initial_bitrate_kbps > 0 {
            self.pacing_handle
                .update_recommended_kbps(resp.negotiated_initial_bitrate_kbps);
        }
        self.relay_consent_pending.store(
            resp.accepted && req.app_id != 0 && !req.allow_single_session_relay,
            Ordering::Release,
        );
        self.dual_path_race
            .configure_stream(resp.accepted && req.app_id != 0 && resp.p2p_rendezvous);
        if resp.accepted && req.app_id != 0 && resp.p2p_rendezvous {
            self.spawn_overlay_physical_breakout_if_needed();
        }
        Ok(resp)
    }

    pub async fn reconfigure_session(
        &self,
        req: &ReconfigureSessionRequest,
    ) -> Result<ReconfigureSessionResponse, String> {
        let _guard = self.experiments.lock().await;
        let resp: ReconfigureSessionResponse = self
            .send_control_rpc(
                FRAME_RECONFIGURE_SESSION_REQUEST,
                FRAME_RECONFIGURE_SESSION_RESPONSE,
                req,
            )
            .await?;
        if resp.applied {
            self.configure_video_queue(resp.active_fps_x100);
            let old = self
                .performance_plan
                .load(std::sync::atomic::Ordering::Acquire);
            let updated = crate::performance_options::plan(
                old as u32,
                resp.active_codec,
                resp.active_width,
                resp.active_height,
            );
            self.performance_plan.store(
                updated | (old & !crate::performance_options::MEDIA_BITS),
                std::sync::atomic::Ordering::Release,
            );
        }
        Ok(resp)
    }

    pub async fn set_cursor_mode(&self, local: bool) -> Result<(), String> {
        use crate::protocol::{CursorRenderMode, FRAME_CURSOR_MODE, FRAME_CURSOR_MODE_RESPONSE};
        let op = CursorRenderMode {
            local,
            applied: false,
        };
        let reply: CursorRenderMode = self
            .send_control_rpc(FRAME_CURSOR_MODE, FRAME_CURSOR_MODE_RESPONSE, &op)
            .await?;
        if reply.applied && reply.local == local {
            Ok(())
        } else {
            Err("no active video session".into())
        }
    }

    /// Toggles persistent host Privacy Screen mode (forced Exclusive virtual display + locked privacy curtain).
    pub async fn set_privacy_screen_mode(
        &self,
        enabled: bool,
        restore_curtain: bool,
    ) -> Result<(), String> {
        use crate::protocol::{
            FRAME_PRIVACY_SCREEN_MODE, FRAME_PRIVACY_SCREEN_MODE_RESPONSE, PrivacyScreenMode,
        };
        let session = self.privacy.session();
        if session == 0 || !self.host_virtual_display_capable.load(Ordering::Acquire) {
            return Err("no active privacy-capable session".into());
        }
        let op = PrivacyScreenMode {
            enabled,
            restore_curtain,
            applied: false,
            session,
            revision: 0,
        };
        // A stalled persistent RPC must not postpone a user's recovery action.
        // Cancelling this one-shot stream cannot leave a stale reply for the next RPC.
        let reply = tokio::time::timeout(std::time::Duration::from_millis(2500), async {
            let (mut tx, mut rx) = self.connection.open_bi().await.map_err(|e| e.to_string())?;
            write_control_frame(&mut tx, FRAME_PRIVACY_SCREEN_MODE, &op).await?;
            let _ = tx.finish();
            let (kind, raw) = read_control_frame_raw(&mut rx).await?;
            if kind != FRAME_PRIVACY_SCREEN_MODE_RESPONSE {
                return Err("unexpected privacy reply".to_owned());
            }
            PrivacyScreenMode::decode(raw).map_err(|e| e.to_string())
        })
        .await
        .map_err(|_| "privacy change timed out".to_owned())??;
        if reply.applied
            && reply.enabled == enabled
            && reply.restore_curtain == restore_curtain
            && (reply.session == session || reply.session == 0)
            && self.privacy.acknowledge(session, reply.revision, enabled)
        {
            Ok(())
        } else {
            Err("no active video session".into())
        }
    }

    /// Sets live audio output routing (`0` = controller only, `1` = host only, `2` = both).
    pub async fn set_audio_output_mode(&self, mode: u32) -> Result<u32, String> {
        use crate::protocol::{
            AUDIO_OUTPUT_BOTH, AudioOutputModeMessage, FRAME_AUDIO_OUTPUT_MODE,
            FRAME_AUDIO_OUTPUT_MODE_RESPONSE,
        };
        if mode > AUDIO_OUTPUT_BOTH {
            return Err("invalid audio output mode".into());
        }
        let op = AudioOutputModeMessage {
            mode,
            applied: false,
            effective_mode: 0,
        };
        let reply: AudioOutputModeMessage = self
            .send_control_rpc(
                FRAME_AUDIO_OUTPUT_MODE,
                FRAME_AUDIO_OUTPUT_MODE_RESPONSE,
                &op,
            )
            .await?;
        if reply.applied && reply.effective_mode == mode {
            Ok(reply.effective_mode)
        } else {
            Err("host rejected audio output mode".into())
        }
    }

    pub async fn set_observability_config(
        &self,
        enable_wire_timestamps: bool,
        sample_interval_frames: u32,
        reset_skew_estimator: bool,
    ) -> Result<SetObservabilityResponse, String> {
        if reset_skew_estimator {
            self.e2e_analyzer.lock().unwrap().reset();
            self.received_timing_probes.lock().unwrap().clear();
            self.recent_frame_spans.lock().unwrap().clear();
        }
        let req = SetObservabilityConfig {
            enable_wire_timestamps,
            sample_interval_frames,
            reset_skew_estimator,
        };
        let response: SetObservabilityResponse = self
            .send_control_rpc(
                FRAME_SET_OBSERVABILITY_CONFIG,
                FRAME_SET_OBSERVABILITY_RESPONSE,
                &req,
            )
            .await?;
        self.timing.enable(response.wire_timestamps_active);
        Ok(response)
    }

    pub async fn set_relay_policy(
        &self,
        allow_single_session_relay: bool,
        relay_max_bitrate_kbps: u32,
    ) -> Result<SetRelayPolicyResponse, String> {
        if allow_single_session_relay && self.hybrid_socket.mesh_requires_direct() {
            return Err("mesh requires a direct connection".into());
        }
        let req = SetRelayPolicyMessage {
            allow_single_session_relay,
            relay_max_bitrate_kbps,
        };
        let reply: SetRelayPolicyResponse = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            self.send_control_rpc(
                FRAME_SET_RELAY_POLICY,
                FRAME_SET_RELAY_POLICY_RESPONSE,
                &req,
            ),
        )
        .await
        .map_err(|_| "relay policy acknowledgment timed out".to_string())??;
        self.relay_consent_pending
            .store(!reply.relay_allowed, Ordering::Release);
        Ok(reply)
    }

    /// Toggles Windows host `WDA_EXCLUDEFROMCAPTURE` privacy curtain live mid-session (`NOTICE_SET_PRIVACY_CURTAIN = 7`).
    pub async fn set_host_privacy_curtain(&self, enabled: bool) -> Result<(), String> {
        if enabled && !self.host_virtual_display_capable.load(Ordering::Acquire) {
            return Err(crate::protocol::PRIVACY_UNAVAILABLE.into());
        }
        let flag = u8::from(enabled);
        let notice = SessionControlNotice {
            kind: NOTICE_SET_PRIVACY_CURTAIN,
            target_max_bitrate_kbps: 0,
            ltr_slot_id: u32::from(flag),
            corrupted_frame_id: 0,
            extra_payload: vec![flag],
        };
        self.send_control_one_way(FRAME_SESSION_CONTROL, &notice)
            .await
    }

    /// Bypass a pending RPC. The peer closes this connection after releasing ownership
    /// and posting the privacy dismissal. Bound this for native and Rust callers alike.
    pub async fn send_graceful_teardown(&self) -> Result<(), String> {
        self.pointer.clear();
        tokio::time::timeout(
            std::time::Duration::from_millis(100),
            self.request_teardown(),
        )
        .await
        .map_err(|_| "timed out waiting for the host to disconnect".to_string())?
    }

    async fn request_teardown(&self) -> Result<(), String> {
        let notice = SessionControlNotice {
            kind: NOTICE_CLIENT_TEARDOWN,
            target_max_bitrate_kbps: 0,
            ltr_slot_id: 0,
            corrupted_frame_id: 0,
            extra_payload: Vec::new(),
        };
        let (mut send, _recv) = self.connection.open_bi().await.map_err(|e| e.to_string())?;
        let _ = send.set_priority(i32::MAX);
        write_control_frame(&mut send, FRAME_SESSION_CONTROL, &notice).await?;
        let _ = send.finish();
        let _ = self.connection.closed().await;
        Ok(())
    }

    pub async fn are_interactive_streams_preopened(&self) -> bool {
        self.persistent_ctrl_bi.lock().await.is_some()
            && self.persistent_ime_uni.is_open().await
            && self.persistent_clipboard_uni.is_open().await
    }

    pub async fn active_file_pool_lanes_count(&self) -> usize {
        let mut active = 0usize;
        for lane in &self.file_transfer_pool {
            if lane.is_open().await {
                active += 1;
            }
        }
        active
    }

    pub(crate) async fn send_control_one_way<M: prost::Message>(
        &self,
        frame_type: u8,
        msg: &M,
    ) -> Result<(), String> {
        let mut guard = self.persistent_ctrl_bi.lock().await;
        if let Some((ref mut send, _)) = *guard
            && write_control_frame(send, frame_type, msg).await.is_ok()
        {
            return Ok(());
        }
        let (mut send, recv) = self.connection.open_bi().await.map_err(|e| e.to_string())?;
        write_control_frame(&mut send, frame_type, msg).await?;
        *guard = Some((send, recv));
        Ok(())
    }

    pub async fn send_key_state_sync(&self, msg: &KeyStateSyncMessage) -> Result<(), String> {
        self.flush_pointer();
        if msg.all_keys_up {
            self.keyboard.release_all();
        }
        if msg.all_keys_up
            && let Ok(mut rings) = self.key_edge_rings.lock()
            && let Some(ring) = rings.get_mut(&(msg.track_id as u8))
        {
            ring.clear();
        }
        let mut clean = msg.clone();
        clean.pressed_vk_codes = clean
            .pressed_vk_codes
            .into_iter()
            .filter_map(|vk| {
                let norm =
                    crate::dgram_input::InputEdgeEvent::normalize_vk_code((vk & 0xFFFF) as u16);
                (norm != 0).then_some(u32::from(norm))
            })
            .collect();
        self.send_control_one_way(FRAME_INPUT_KEY_SYNC, &clean)
            .await
    }

    pub async fn send_ime_utf8(&self, msg: &ImeTextMessage) -> Result<(), String> {
        if msg.text_utf8.len() <= MAX_IME_FRAME_UTF8_BYTES {
            return self.persistent_ime_uni.send(&self.connection, msg).await;
        }
        for chunk in split_utf8_codepoint_chunks(&msg.text_utf8, MAX_IME_FRAME_UTF8_BYTES) {
            let sub = ImeTextMessage {
                action: msg.action,
                text_utf8: chunk.to_string(),
                cursor_char_offset: msg.cursor_char_offset,
                delete_before_chars: msg.delete_before_chars,
                track_id: msg.track_id,
            };
            self.persistent_ime_uni.send(&self.connection, &sub).await?;
        }
        Ok(())
    }

    pub async fn send_touch_pen_frame(&self, frame: &TouchPenContactFrame) -> Result<(), String> {
        frame.validate()?;
        self.timing.on_input(
            true,
            frame.track_id as u8,
            frame.frame_seq,
            self.now_mono_us(),
        );
        self.persistent_touch_uni
            .send(&self.connection, frame)
            .await
    }

    pub async fn send_clipboard(&self, msg: &ClipboardMessage) -> Result<(), String> {
        self.persistent_clipboard_uni
            .send(&self.connection, msg)
            .await
    }

    pub async fn send_file_transfer_msg(&self, msg: &FileTransferMessage) -> Result<(), String> {
        if msg.chunk_bytes.len() >= 4096 && !self.pacing_handle.is_desktop_idle() {
            for _ in 0..4 {
                if !self.pacing_handle.is_video_uni_cwnd_elevated() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(4)).await;
            }
        }
        self.pacing_handle
            .notify_bulk_stream_activity(msg.chunk_bytes.len());
        let lane_idx = (msg.transfer_id as usize) % Self::FILE_TRANSFER_POOL_LANES;
        self.file_transfer_pool[lane_idx]
            .send(&self.connection, msg)
            .await
    }

    pub async fn update_target_max_bitrate(&self, new_max_kbps: u32) -> Result<(), String> {
        if new_max_kbps > 0 {
            self.pacing_handle.update_recommended_kbps(new_max_kbps);
        }
        let notice = SessionControlNotice {
            kind: NOTICE_UPDATE_MAX_BITRATE,
            target_max_bitrate_kbps: new_max_kbps,
            ltr_slot_id: 0,
            corrupted_frame_id: 0,
            extra_payload: Vec::new(),
        };
        self.send_control_one_way(FRAME_SESSION_CONTROL, &notice)
            .await
    }

    pub fn send_input_snapshot(&self, pkt: &InputSnapshotPacket) -> Result<(), String> {
        let mut stamped = *pkt;
        {
            let mut rings = self.key_edge_rings.lock().unwrap();
            let ring = rings.entry(stamped.track_id).or_default();
            ring.record_and_stamp(&mut stamped);
        }
        self.send_pointer_snapshot(&stamped)
    }

    #[inline]
    pub fn next_uplink_tw_seq(&self) -> u32 {
        self.uplink_tw_seq.fetch_add(1, Ordering::Relaxed)
    }

    pub fn send_uplink_mic_frame(
        &self,
        hdr: &AudioUplinkMicHeader,
        opus_payload: &[u8],
    ) -> Result<(), String> {
        if !self.microphone.active() {
            return Err("microphone uplink not negotiated".into());
        }
        let mut wire_hdr = *hdr;
        if wire_hdr.tw_seq == 0 {
            wire_hdr.tw_seq = self.next_uplink_tw_seq();
        }
        self.connection
            .send_datagram(wire_hdr.encode(opus_payload))
            .map_err(|e| format!("send_uplink_mic_frame failed: {}", e))
    }

    /// `LTR-R5-01`: Serializes `feedback_seq_counter` advancement & bounded datagram enqueue under
    /// `self.reassembler` so manual GCC feedback and authoritative LTR feedback share one causal timeline.
    pub fn send_transport_feedback(&self, fb: &TransportFeedbackPacket) -> Result<(), String> {
        let _serial = self.reassembler.lock().unwrap();
        loop {
            let cur = self.feedback_seq_counter.load(Ordering::Acquire);
            let next = fb.feedback_seq.wrapping_add(1);
            if !seq_ge_u32(fb.feedback_seq, cur) {
                break;
            }
            if self
                .feedback_seq_counter
                .compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                break;
            }
        }
        let max_dgram = self
            .connection
            .max_datagram_size()
            .unwrap_or(TransportFeedbackPacket::MAX_SAFE_FEEDBACK_BYTES);
        self.connection
            .send_datagram(fb.encode_bounded(max_dgram))
            .map_err(|e| format!("send_transport_feedback failed: {}", e))
    }

    /// Explicit sample API for a caller with per-frame external measurements.
    /// Live playback uses live_delivery_diagnostic after output submission.
    pub fn analyze_timed_video_shard(
        &self,
        track_id: u8,
        frame_id: u32,
        client_decode_queue_us: u32,
        client_decode_dur_us: u32,
        target_frame_budget_us: u32,
    ) -> Option<E2eFrameDiagnostic> {
        let span = self
            .recent_frame_spans
            .lock()
            .ok()?
            .find_latest_by_track_and_frame(track_id, frame_id)?;
        let (probe, _) = self
            .received_timing_probes
            .lock()
            .ok()?
            .iter()
            .rev()
            .find(|(p, _)| {
                p.track_id == track_id && p.frame_id == frame_id && p.epoch() == span.epoch
            })
            .copied()?;
        let mut analyzer = self.e2e_analyzer.lock().ok()?;
        analyzer.update_rtt_hint_us(self.connection.rtt().as_micros() as u32);
        Some(analyzer.analyze_frame(
            frame_id,
            probe.server_eof_send_ts_us,
            span.first_recv_us,
            span.last_recv_us,
            probe.timing,
            client_decode_queue_us,
            client_decode_dur_us,
            target_frame_budget_us,
        ))
    }

    pub fn now_mono_us(&self) -> u64 {
        self.boot_mono.elapsed().as_micros() as u64
    }

    pub fn pinned_ed25519_hex(&self) -> String {
        hex_encode(&self.pinned_server_ed25519)
    }

    pub fn close(&self) {
        self.pointer.clear();
        self.connection.close(VarInt::from_u32(0), b"client-close");
        self.video_ready.notify();
        self.audio_ready.notify();
        self.endpoint.close(VarInt::from_u32(0), b"client-close");
    }
}
