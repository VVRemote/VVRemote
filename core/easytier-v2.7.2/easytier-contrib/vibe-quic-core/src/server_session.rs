//! Server-side Session Launch, 3-Tier Live Reconfigure (queuing 40B `VibeCReconfigureEvent`
//! notifications for Vibepollo C++ runtime), & `PersistentUniChannel` Cursor Streaming (`< 370` lines).

use std::sync::atomic::Ordering;

use quinn::Connection;

use crate::crypto_pair::DeviceGrant;
use crate::ffi_types::VibeCReconfigureEvent;
use crate::gcc::{LossRecoveryAction, VibeGccController};
use crate::media_caps::{CHROMA_420, CODEC_H264, MediaCapabilityCatalog, negotiate_media_capabilities};
use crate::net_policy::VspMtuPolicy;
use crate::protocol::{
    HostPresencePushEvent, PERM_MIC_UPLINK, RECONFIG_TIER_ADAPTIVE_CSD_IDR,
    RECONFIG_TIER_PARAM_ONLY_PFRAME, RECONFIG_TIER_SURFACE_CODEC_REINIT,
    ReconfigureSessionRequest, ReconfigureSessionResponse, StartSessionRequest,
    StartSessionResponse,
};
use crate::server::{VibeQuicServer, VibeServerState};

impl VibeQuicServer {
    pub(crate) fn process_start_session(
        state: &VibeServerState,
        conn: &Connection,
        grant: DeviceGrant,
        mut req: StartSessionRequest,
    ) -> StartSessionResponse {
        let host = state.performance_options.load(Ordering::Acquire);
        let policy = crate::performance_options::requested_policy(
            host,
            crate::performance_options::requested(req.client_media_catalog.as_ref()),
        );
        let chosen=crate::performance_options::choose_codec(policy,&req);
        let mut host_cat = {
            let bootstrap = state.bootstrap.read().unwrap();
            let caps = &bootstrap.capabilities;
            if chosen.is_none() && (caps.video_codecs_mask == 1 << (CODEC_H264 - 1) || policy >> 16 != 0) {
                if req.client_media_catalog.as_ref().is_some_and(|cat| {
                    !cat.video_profiles.is_empty() && !cat.video_profiles.iter().any(|p| {
                        p.codec == CODEC_H264 && p.bit_depth == 8 && p.chroma_subsampling == CHROMA_420
                    })
                }) {
                    return StartSessionResponse {
                        error_message: "host requires H.264 8-bit 4:2:0".into(),
                        ..Default::default()
                    };
                }
                req.codec = CODEC_H264;
            } else if chosen.is_none()
                && caps.video_codecs_mask != 0
                && req.client_media_catalog.as_ref().is_some_and(|cat| {
                    !cat.video_profiles.is_empty()
                        && !cat.video_profiles.iter().any(|p| {
                            (1..=31).contains(&p.codec)
                                && (caps.video_codecs_mask & (1u32 << (p.codec - 1))) != 0
                        })
                })
            {
                return StartSessionResponse {
                    error_message: "no compatible video codec between host and client".into(),
                    ..Default::default()
                };
            }
            if chosen.is_none() && caps.video_codecs_mask != 0 {
                let req_supported = (1..=31).contains(&req.codec)
                    && (caps.video_codecs_mask & (1u32 << (req.codec - 1))) != 0;
                if !req_supported {
                    req.codec = if (caps.video_codecs_mask & (1 << (crate::media_caps::CODEC_HEVC - 1))) != 0
                        && req.codec > crate::media_caps::CODEC_HEVC
                    {
                        crate::media_caps::CODEC_HEVC
                    } else if (caps.video_codecs_mask & (1 << (CODEC_H264 - 1))) != 0 {
                        CODEC_H264
                    } else {
                        caps.video_codecs_mask.trailing_zeros() + 1
                    };
                }
            }
            req.enable_hdr10 &= caps.hdr10_capable;
            caps.media_catalog
                .clone()
                .unwrap_or_else(|| MediaCapabilityCatalog::from_host_capabilities_fallback(caps))
        };
        if let Some(codec)=chosen.or_else(|| (policy >> 16 != 0).then_some(CODEC_H264)) {
            req.codec=codec;
            req.enable_hdr10=false;
            host_cat.video_profiles=vec![crate::performance_options::profile(codec)];
        }
        let max_dgram = conn
            .max_datagram_size()
            .map_or(VspMtuPolicy::SERVER_INITIAL_MAX_DGRAM_FALLBACK_BYTES, |n| {
                n as u32
            });
        state.media_epoch.store(1, Ordering::Release);
        state.track_states.clear();
        state.client_has_decoded_frame.store(false, Ordering::Release);
        state.client_last_decoded_frame_id.store(0, Ordering::Release);
        state
            .observability_sample_interval
            .store(req.observability_sample_interval.max(1), Ordering::Release);
        state
            .wire_observability_enabled
            .store(req.enable_wire_observability, Ordering::Release);
        state.relay_breaker.set_relay_policy(
            req.allow_single_session_relay && !state.hybrid_socket.mesh_requires_direct(),
            req.relay_max_bitrate_kbps,
        );

        let mic_allowed = req.request_mic_uplink && (grant.permissions_mask & PERM_MIC_UPLINK) != 0;
        let (neg_video, neg_audio) = negotiate_media_capabilities(
            &host_cat,
            req.client_media_catalog.as_ref(),
            req.width,
            req.height,
            req.fps_x100,
            req.codec,
            req.enable_hdr10,
            mic_allowed,
        );

        state.active_codec.store(neg_video.codec, Ordering::Release);
        state
            .active_bit_depth
            .store(neg_video.bit_depth, Ordering::Release);
        state
            .active_chroma
            .store(neg_video.chroma_subsampling, Ordering::Release);
        if req.host_dpi_scale_percent >= 100 {
            state.active_dpi_scale.store(
                req.host_dpi_scale_percent.clamp(100, 400),
                Ordering::Release,
            );
        }
        let eff_dpi = state.active_dpi_scale.load(Ordering::Acquire);

        let relay_cap = state.relay_breaker.effective_bitrate_cap_kbps();
        let decision = {
            let mut gcc = state.gcc.lock().unwrap();
            *gcc = VibeGccController::new(
                req.target_max_bitrate_kbps,
                req.min_floor_bitrate_kbps,
                req.fps_x100,
                0,
            );
            gcc.ltr_tracker
                .set_active_slots(neg_video.active_ltr_slots as u8);
            gcc.set_relay_bitrate_cap(relay_cap);
            gcc.current_decision(LossRecoveryAction::None)
        };
        state
            .pacing_handle
            .update_recommended_kbps(decision.recommended_encoder_bitrate_kbps);
        if let Ok(mut abr) = state.latest_abr.write() {
            *abr = decision;
        }
        if let Ok(mut b) = state.bootstrap.write() {
            b.running_app_id = req.app_id;
            b.active_width = req.width;
            b.active_height = req.height;
            b.active_fps_x100 = req.fps_x100;
        }
        {
            let mut rq = state.recent_reconfigures.lock().unwrap();
            if rq.len() >= 16 {
                rq.pop_front();
            }
            rq.push_back(VibeCReconfigureEvent {
                width: req.width,
                height: req.height,
                fps_x100: req.fps_x100,
                target_max_bitrate_kbps: req.target_max_bitrate_kbps,
                min_floor_bitrate_kbps: req.min_floor_bitrate_kbps,
                codec: neg_video.codec,
                bit_depth: neg_video.bit_depth,
                chroma_subsampling: neg_video.chroma_subsampling,
                host_dpi_scale_percent: eff_dpi,
                track_id: 0,
                enable_hdr10: u8::from(req.enable_hdr10),
                refresh_tier: RECONFIG_TIER_SURFACE_CODEC_REINIT as u8,
                reserved: 0,
            });
        }
        let _ = state.presence_tx.send(HostPresencePushEvent {
            sequence: state.presence_seq.fetch_add(1, Ordering::Relaxed),
            event_kind: 2,
            running_app_id: req.app_id,
            running_app_title: "Active Session".to_string(),
            active_width: req.width,
            active_height: req.height,
            active_fps_x100: req.fps_x100,
            applist_etag: state.bootstrap.read().unwrap().applist_etag.clone(),
        });
        let peer = crate::performance_options::offered(req.client_media_catalog.as_ref());
        let center = crate::performance_options::center_allowed(policy,peer,&req);
        let desktop_patches = !center && req.app_id != 0 && !req.enable_hdr10 &&
            crate::server_patch::negotiate(state, conn, req.client_media_catalog.as_ref(), policy & peer);
        let mut performance_flags = crate::performance_options::negotiate(policy, peer, desktop_patches);
        if chosen.is_some() { performance_flags |= crate::performance_options::CODEC; }
        if center { performance_flags |= crate::performance_options::CENTER; }
        let req_pscreen = req.client_media_catalog.as_ref().is_some_and(|cat| {
            cat.extensions.iter().any(|e| {
                e.namespace_uri == crate::protocol::PRIVACY_OPTIONS_EXT_URI
                    && e.version == 1
                    && e.payload.first().is_some_and(|&b| (b & 0x02) != 0)
            })
        });
        let privacy_screen_active =
            req_pscreen || state.privacy_screen_locked.load(Ordering::Acquire);
        StartSessionResponse {
            accepted: true,
            session_id: (state.boot_mono.elapsed().as_nanos() as u64) | 1,
            media_epoch: 1,
            negotiated_codec: neg_video.codec,
            negotiated_initial_bitrate_kbps: decision.recommended_encoder_bitrate_kbps,
            negotiated_initial_fec_pct: decision.recommended_fec_pct as u32,
            max_datagram_bytes: max_dgram,
            error_message: String::new(),
            negotiated_video: Some(neg_video),
            negotiated_audio: Some(neg_audio),
            wire_observability_active: req.enable_wire_observability,
            desktop_patches,
            performance_flags,
            experiment_capabilities: crate::performance_options::capabilities(host),
            privacy_screen_active,
            p2p_rendezvous: req.app_id != 0 && state.hybrid_socket.tunnel_endpoint()
                .is_some_and(|pipe| pipe.allows_physical_breakout()),
        }
    }

    pub(crate) fn process_reconfigure_session(
        state: &VibeServerState,
        mut req: ReconfigureSessionRequest,
    ) -> ReconfigureSessionResponse {
        let plan=state.streaming_client().map_or(0,|c|c.performance_plan.load(Ordering::Acquire));
        if plan & u64::from(crate::performance_options::CENTER) != 0 &&
            ((req.width != 0 && !(320..=8192).contains(&req.width)) ||
             (req.height != 0 && !(240..=8192).contains(&req.height)) ||
             (req.width | req.height) & 1 != 0) {
            return ReconfigureSessionResponse { applied: false, ..Default::default() };
        }
        if plan & u64::from(crate::performance_options::CODEC) != 0 ||
            (plan != 0 && state.performance_options.load(Ordering::Acquire) >> 16 != 0) {
            req.codec = ((plan>>8)&255) as u32;
            req.enable_hdr10 = false;
            req.bit_depth = 8;
            req.chroma_subsampling = CHROMA_420;
        } else {
            let (mask, hdr10_ok) = {
                let b = state.bootstrap.read().unwrap();
                (b.capabilities.video_codecs_mask, b.capabilities.hdr10_capable)
            };
            if mask == 1 << (CODEC_H264 - 1) {
                req.codec = CODEC_H264;
                req.enable_hdr10 = false;
                req.bit_depth = 8;
                req.chroma_subsampling = CHROMA_420;
            } else {
                if !hdr10_ok {
                    req.enable_hdr10 = false;
                    req.bit_depth = 8;
                }
                if req.codec > 0 && mask != 0 {
                    let supported = (1..=31).contains(&req.codec) && (mask & (1u32 << (req.codec - 1))) != 0;
                    if !supported {
                        req.codec = 0;
                    }
                }
            }
        }
        let prev_codec = state.active_codec.load(Ordering::Acquire);
        let prev_depth = state.active_bit_depth.load(Ordering::Acquire);
        let prev_chroma = state.active_chroma.load(Ordering::Acquire);

        let new_codec = if req.codec > 0 { req.codec } else { prev_codec };
        let new_depth = if req.bit_depth >= 8 {
            req.bit_depth
        } else if req.enable_hdr10 {
            10
        } else {
            8
        };
        let new_chroma = if req.chroma_subsampling > 0 {
            req.chroma_subsampling
        } else {
            prev_chroma
        };
        let new_dpi = if req.host_dpi_scale_percent >= 100 {
            let clamped = req.host_dpi_scale_percent.clamp(100, 400);
            state.active_dpi_scale.store(clamped, Ordering::Release);
            clamped
        } else {
            state.active_dpi_scale.load(Ordering::Acquire)
        };

        state.active_codec.store(new_codec, Ordering::Release);
        state.active_bit_depth.store(new_depth, Ordering::Release);
        state.active_chroma.store(new_chroma, Ordering::Release);

        let (geometry_changed, new_w, new_h, new_fps) = {
            let mut b = state.bootstrap.write().unwrap();
            let w = if req.width > 0 {
                req.width
            } else {
                b.active_width
            };
            let h = if req.height > 0 {
                req.height
            } else {
                b.active_height
            };
            let fps = if req.fps_x100 > 0 {
                req.fps_x100
            } else {
                b.active_fps_x100
            };
            let changed = w != b.active_width || h != b.active_height;
            b.active_width = w;
            b.active_height = h;
            b.active_fps_x100 = fps;
            (changed, w, h, fps)
        };

        if let Some(c) = state.streaming_client() {
            let updated = crate::performance_options::plan(plan as u32, new_codec, new_w, new_h);
            c.performance_plan.store(updated | (plan & !crate::performance_options::MEDIA_BITS),
                Ordering::Release);
        }
        let surface_format_changed =
            new_codec != prev_codec || new_depth != prev_depth || new_chroma != prev_chroma;
        let refresh_tier = if surface_format_changed {
            RECONFIG_TIER_SURFACE_CODEC_REINIT
        } else if geometry_changed {
            RECONFIG_TIER_ADAPTIVE_CSD_IDR
        } else {
            RECONFIG_TIER_PARAM_ONLY_PFRAME
        };
        let bump_epoch = refresh_tier >= RECONFIG_TIER_ADAPTIVE_CSD_IDR;
        let new_epoch = if bump_epoch {
            if req.track_id == 0 {
                state.client_has_decoded_frame.store(false, Ordering::Release);
                state.client_last_decoded_frame_id.store(0, Ordering::Release);
                state.track_states.clear();
            } else {
                state.track_states.remove(&(req.track_id as u8));
            }
            state.media_epoch.fetch_add(1, Ordering::AcqRel) + 1
        } else {
            state.media_epoch.load(Ordering::Acquire)
        };
        if req.target_max_bitrate_kbps > 0
            && state.relay_breaker.is_single_session_relay_allowed()
            && state.relay_breaker.is_metered_relay()
        {
            state
                .relay_breaker
                .set_relay_policy(true, req.target_max_bitrate_kbps);
        }
        let relay_cap = state.relay_breaker.effective_bitrate_cap_kbps();
        let decision = {
            let mut gcc = state.gcc.lock().unwrap();
            if state.relay_breaker.is_metered_relay() {
                gcc.set_relay_bitrate_cap(relay_cap);
            }
            gcc.reconfigure_live(
                new_fps,
                req.target_max_bitrate_kbps,
                req.min_floor_bitrate_kbps,
                bump_epoch && req.track_id == 0,
            );
            gcc.current_decision(LossRecoveryAction::None)
        };
        state
            .pacing_handle
            .update_recommended_kbps(decision.recommended_encoder_bitrate_kbps);
        if let Ok(mut abr) = state.latest_abr.write() {
            *abr = decision;
        }
        {
            let mut rq = state.recent_reconfigures.lock().unwrap();
            if rq.len() >= 16 {
                rq.pop_front();
            }
            rq.push_back(VibeCReconfigureEvent {
                width: new_w,
                height: new_h,
                fps_x100: new_fps,
                target_max_bitrate_kbps: req.target_max_bitrate_kbps,
                min_floor_bitrate_kbps: req.min_floor_bitrate_kbps,
                codec: new_codec,
                bit_depth: new_depth,
                chroma_subsampling: new_chroma,
                host_dpi_scale_percent: new_dpi,
                track_id: (req.track_id & 0xFF) as u8,
                enable_hdr10: u8::from(req.enable_hdr10),
                refresh_tier: refresh_tier as u8,
                reserved: 0,
            });
        }
        let _ = state.presence_tx.send(HostPresencePushEvent {
            sequence: state.presence_seq.fetch_add(1, Ordering::Relaxed),
            event_kind: 4,
            running_app_id: state.bootstrap.read().unwrap().running_app_id,
            running_app_title: "Reconfigured".to_string(),
            active_width: new_w,
            active_height: new_h,
            active_fps_x100: new_fps,
            applist_etag: state.bootstrap.read().unwrap().applist_etag.clone(),
        });
        ReconfigureSessionResponse {
            applied: true,
            new_media_epoch: new_epoch,
            encoder_rebuilt_cleanly: bump_epoch,
            active_width: new_w,
            active_height: new_h,
            active_fps_x100: new_fps,
            negotiated_bitrate_kbps: decision.recommended_encoder_bitrate_kbps,
            inline_codec_csd: if bump_epoch {
                vec![
                    0x00,
                    0x00,
                    0x00,
                    0x01,
                    (new_codec & 0xFF) as u8,
                    (new_depth & 0xFF) as u8,
                ]
            } else {
                Vec::new()
            },
            error_message: String::new(),
            refresh_tier,
            active_codec: new_codec,
            active_bit_depth: new_depth,
            active_chroma: new_chroma,
            active_dpi_scale_percent: new_dpi,
        }
    }

    pub async fn push_cursor_shape(
        &self,
        msg: &crate::channels::CursorShapeMessage,
    ) -> Result<(), String> {
        let client = self.state.streaming_client().ok_or("no authorized media session")?;
        let deduped = client
            .cursor_lru
            .lock()
            .unwrap()
            .deduplicate_outgoing(msg.clone());
        client.cursor.send(&client.conn, &deduped).await
    }

    pub async fn push_clipboard_utf8(&self, utf8_text: &str) -> Result<(), String> {
        use sha2::{Digest, Sha256};
        let client = self.state.streaming_client().ok_or("no authorized media session")?;
        if client.permissions(&self.state) & crate::protocol::PERM_CLIPBOARD == 0 {
            return Err("clipboard permission required".into());
        }
        let bytes = utf8_text.as_bytes().to_vec();
        let sha256 = Sha256::digest(&bytes).to_vec();
        let sequence = self
            .state
            .presence_seq
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        let msg = crate::channels::ClipboardMessage {
            sequence,
            action: 1,
            mime_type: "text/plain;charset=utf-8".to_string(),
            total_bytes: bytes.len() as u64,
            sha256,
            chunk_offset: 0,
            data: bytes,
        };
        client.clipboard.send(&client.conn, &msg).await
    }

    pub fn kick_active_client(&self) -> bool {
        self.disconnect_host_session(false)
    }

    pub fn notify_host_updating(&self) -> bool {
        self.disconnect_host_session(true)
    }

    fn disconnect_host_session(&self, updating: bool) -> bool {
        let mut active = self.state.active_connection.write().unwrap();
        if updating {
            // Keep a reconnect from attaching to the outgoing process. If an
            // install is aborted, the current daemon can accept sessions again.
            let now = self.state.boot_mono.elapsed().as_micros() as u64;
            self.state.updating_until_us.store(now + 3_000_000, Ordering::Release);
        }
        if let Some(client) = active.take() {
            self.state
                .last_disconnect_was_graceful
                .store(true, Ordering::Release);
            self.state.relay_breaker.reset_session_authorization();
            if let Some((pid, _)) = crate::transport::decode_stateless_tunnel_ula(client.conn.remote_address()) {
                self.state.hybrid_socket.release_peer_lock(pid);
            }
            if let Ok(rg) = self.state.last_observed_remote_addr.read()
                && let Some(last_rem) = *rg
                && let Some((pid, _)) = crate::transport::decode_stateless_tunnel_ula(last_rem)
            {
                self.state.hybrid_socket.release_peer_lock(pid);
            }
            self.state.push_privacy_curtain_event(0);
            if updating {
                client.conn.close(
                    quinn::VarInt::from_u32(crate::protocol::QUIC_CLOSE_HOST_UPDATING),
                    b"host-updating",
                );
            } else {
                client.conn.close(
                    quinn::VarInt::from_u32(crate::protocol::QUIC_CLOSE_HOST_DISCONNECTED),
                    b"host-kicked-session",
                );
            }
            return true;
        }
        false
    }

    pub fn sync_bootstrap_apps_and_meta(
        &self,
        host_name: &str,
        mut apps: Vec<crate::protocol::AppSummary>,
        running_app_id: u32,
    ) {
        if let Ok(mut b) = self.state.bootstrap.write() {
            if !host_name.trim().is_empty() {
                b.host_name = host_name.trim().to_string();
            }
            let hdr10_capable = b.capabilities.hdr10_capable;
            for app in &mut apps {
                app.hdr_supported &= hdr10_capable;
            }
            // An explicit empty catalog means the last published app was deleted.
            b.apps = apps;
            b.running_app_id = running_app_id;
            b.running_app_title = b
                .apps
                .iter()
                .find(|a| a.app_id == running_app_id)
                .map(|a| a.title.clone())
                .unwrap_or_default();
            let next_etag = self
                .state
                .presence_seq
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            b.applist_etag = format!("etag-{next_etag}");
        }
    }

    pub fn notify_privilege_desktop_blocked(
        &self,
        block_kind: u8,
        helper_broker_active: bool,
        desktop_label: &str,
    ) -> Result<(), String> {
        use crate::protocol::{
            FRAME_SESSION_CONTROL, NOTICE_PRIVILEGE_DESKTOP_BLOCKED,
            PrivilegeDesktopBlockedPayload, SessionControlNotice, write_control_frame,
        };
        let conn_opt = self.state.active_connection.read().unwrap().clone();
        let Some(client) = conn_opt else {
            return Err("no active QUIC client connection".to_string());
        };
        let conn = client.conn.clone();
        let payload = serde_json::to_vec(&PrivilegeDesktopBlockedPayload {
            block_kind,
            helper_broker_active,
            desktop_label: desktop_label.to_string(),
        })
        .unwrap_or_default();
        let fut = async move {
            if let Ok((mut send, _recv)) = conn.open_bi().await {
                let notice = SessionControlNotice {
                    kind: NOTICE_PRIVILEGE_DESKTOP_BLOCKED,
                    target_max_bitrate_kbps: 0,
                    ltr_slot_id: u32::from(block_kind),
                    corrupted_frame_id: u32::from(helper_broker_active),
                    extra_payload: payload,
                };
                let _ = write_control_frame(&mut send, FRAME_SESSION_CONTROL, &notice).await;
                let _ = send.finish();
            }
        };
        if let Ok(h) = tokio::runtime::Handle::try_current() {
            h.spawn(fut);
        } else {
            crate::vibe_runtime().spawn(fut);
        }
        Ok(())
    }
}
