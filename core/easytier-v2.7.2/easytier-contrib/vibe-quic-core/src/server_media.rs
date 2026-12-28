//! Server Media Emission (`0x01` Dual-Track Video, `0x02` Post-Pacer Unified-`tw_seq` Spatial Audio,
//! `0x06` Bounded Video Aux Shards, & Per-Track LTR Slot Allocation, `< 390` lines).

use std::sync::atomic::Ordering;

use crate::audio_duplex::{
    AlignedUplinkMicPacket, SpatialAudioObject, encode_audio_frame_with_spatial,
};
use crate::gcc::{LossRecoveryAction, LtrSlotTracker};
use crate::media_caps::{MAX_VIDEO_AUX_UNCOMPRESSED_BYTES, VideoAuxShardHeader, VideoSidebandTlv};
use crate::observability::VideoE2eTimingExt;
use crate::packetizer::{PacketizeFrameInput, PacketizeFrameStats, VideoPacketizer};
use crate::protocol::{
    AudioFrameHeader, DGRAM_VIDEO_AUX_SHARD, FRAME_SESSION_CONTROL, NOTICE_RELAY_CIRCUIT_TRIPPED,
    SessionControlNotice, VIDEO_FLAG_KEYFRAME, VIDEO_FLAG_LTR_MARK, VIDEO_FLAG_LTR_REPAIR,
    write_control_frame,
};
use crate::relay_gate::{MediaGateVerdict, legacy_hops_indicator};
use crate::server::{TrackDecoderSyncState, VibeQuicServer};
use crate::server_uni_video::ServerQuicVideoChannel;

impl ServerQuicVideoChannel<'_> {
    // The caller holds the connection owner lock. For reliable frames it
    // also holds the queue lock, so a writer failure always wins over this
    // admission. No feedback or queue lock spans packetization or FEC.
    pub(crate) fn admitted(&self, track_id: u8, frame_id: u32, flags: u8) {
        let marked = flags & VIDEO_FLAG_LTR_MARK != 0;
        let anchor = flags & (VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_LTR_REPAIR) != 0;
        let current = || {
            self.session_id != 0
                && self.session_id == self.client.media_session_id.load(Ordering::Acquire)
                && self.epoch == self.state.media_epoch.load(Ordering::Acquire)
        };
        if track_id == 0 {
            if marked {
                let mut gcc = self.state.gcc.lock().unwrap();
                if !current() {
                    return;
                }
                gcc.ltr_tracker.record_admitted_slot(frame_id, self.mark_slot);
                let next = gcc.ltr_tracker.choose_next_writable_slot();
                drop(gcc);
                let mut abr = self.state.latest_abr.write().unwrap();
                if current() {
                    abr.next_ltr_mark_slot = next;
                }
            }
            if anchor && current() {
                self.state.primary_anchor_admitted(self.client, frame_id);
            }
        } else if current() {
            let entry = self.state.track_states.entry(track_id).or_insert_with(|| {
                std::sync::Mutex::new(TrackDecoderSyncState::new(self.active_slots))
            });
            let mut ts = entry.lock().unwrap();
            if !current() {
                return;
            }
            ts.ltr_tracker.set_active_slots(self.active_slots);
            if marked {
                ts.ltr_tracker.record_admitted_slot(frame_id, self.mark_slot);
            }
            if anchor {
                ts.pending_repair_requested = false;
                ts.latest_recovery_action = LossRecoveryAction::None;
            }
        }
    }
}

impl VibeQuicServer {
    #[inline]
    pub fn is_wire_observability_enabled(&self) -> bool {
        self.state.wire_observability_enabled.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn wire_observability_stride(&self) -> u32 {
        if self.is_wire_observability_enabled() {
            self.state
                .observability_sample_interval
                .load(Ordering::Relaxed)
                .max(1)
        } else {
            0
        }
    }

    #[inline]
    pub fn uni_video_preempt_reset_count(&self) -> u32 {
        self.state.uni_video_preempt_resets.load(Ordering::Relaxed)
    }

    pub fn set_observability_config(
        &self,
        enable_wire_timestamps: bool,
        sample_interval_frames: u32,
    ) {
        if let Some(client) = self.state.streaming_client() {
            self.state.network_debug.set(client.media_session_id.load(Ordering::Acquire), enable_wire_timestamps);
        }
        let interval = sample_interval_frames.max(1);
        self.state
            .observability_sample_interval
            .store(interval, Ordering::Release);
        self.state
            .wire_observability_enabled
            .store(enable_wire_timestamps, Ordering::Release);
    }

    fn check_media_gate_or_trip(
        &self,
        conn: &quinn::Connection,
        frame_id: u32,
    ) -> Result<(), String> {
        match self.state.relay_breaker.evaluate_media_send() {
            MediaGateVerdict::AllowedDirectOrP2p => Ok(()),
            MediaGateVerdict::AllowedRelayCapped { max_bitrate_kbps } => {
                self.state
                    .gcc
                    .lock()
                    .unwrap()
                    .set_relay_bitrate_cap(Some(max_bitrate_kbps));
                Ok(())
            }
            MediaGateVerdict::BlockedRelayCircuitTripped { emit_client_notice } => {
                let hops = legacy_hops_indicator(self.state.relay_breaker.link_class());
                if emit_client_notice {
                    let c_notice = conn.clone();
                    let fut = async move {
                        if let Ok((mut send, _recv)) = c_notice.open_bi().await {
                            let notice = SessionControlNotice {
                                kind: NOTICE_RELAY_CIRCUIT_TRIPPED,
                                target_max_bitrate_kbps: 0,
                                ltr_slot_id: hops,
                                corrupted_frame_id: frame_id,
                                extra_payload: Vec::new(),
                            };
                            let _ =
                                write_control_frame(&mut send, FRAME_SESSION_CONTROL, &notice)
                                    .await;
                            let _ = send.finish();
                        }
                    };
                    if let Ok(h) = tokio::runtime::Handle::try_current() {
                        h.spawn(fut);
                    } else {
                        crate::vibe_runtime().spawn(fut);
                    }
                }
                Err("relay_circuit_breaker_tripped: video blocked on unauthorized MeteredRelay".into())
            }
        }
    }

    fn plan_track_ltr_slots(
        &self,
        track_id: u8,
        frame_id: u32,
        base_flags: &mut u8,
        mark_as_ltr: bool,
        explicit_mark_slot: Option<u8>,
        explicit_ref_slot: Option<u8>,
    ) -> Result<(u8, u8, u8), &'static str> {
        let want_ltr = mark_as_ltr || (*base_flags & VIDEO_FLAG_LTR_MARK) != 0;
        // A mark is optional metadata. A directed repair depends on an
        // agreed reference buffer and cannot be relabelled as a normal P frame.
        *base_flags &= !VIDEO_FLAG_LTR_MARK;
        let is_repair = (*base_flags & VIDEO_FLAG_LTR_REPAIR) != 0;
        let gcc = self.state.gcc.lock().unwrap();
        let active_slots = gcc.ltr_tracker.active_slots();
        if is_repair {
            if active_slots == 0 {
                return Err("LTR repair requires a negotiated slot");
            }
            if let Some(slot) = explicit_ref_slot
                && slot >= active_slots
            {
                return Err("LTR repair slot exceeds active negotiated slots");
            }
        }

        if active_slots == 0 {
            return Ok((0, 0, 0));
        }
        let valid_explicit_mark = explicit_mark_slot.filter(|&slot| slot < active_slots);
        let mark_allowed =
            want_ltr && (explicit_mark_slot.is_none() || valid_explicit_mark.is_some());
        if mark_allowed {
            *base_flags |= VIDEO_FLAG_LTR_MARK;
        }
        let plan = |tracker: &LtrSlotTracker| {
            let r_slot = explicit_ref_slot
                .or_else(|| tracker.acked_slot().map(|(s, _)| s))
                .unwrap_or(0);
            let m_slot = if mark_allowed {
                valid_explicit_mark.unwrap_or_else(|| tracker.planned_slot(frame_id))
            } else {
                0
            };
            (m_slot, r_slot, active_slots)
        };
        if track_id == 0 {
            return Ok(plan(&gcc.ltr_tracker));
        }
        drop(gcc);
        if let Some(entry) = self.state.track_states.get(&track_id) {
            let ts = entry.lock().unwrap();
            if ts.ltr_tracker.active_slots() == active_slots {
                return Ok(plan(&ts.ltr_tracker));
            }
        }
        Ok((
            if mark_allowed { valid_explicit_mark.unwrap_or(0) } else { 0 },
            explicit_ref_slot.unwrap_or(0),
            active_slots,
        ))
    }

    pub fn set_encoder_ltr_slots(&self, max_ltr_slots: u8) {
        let clamped = max_ltr_slots.min(crate::ltr_tracker::MAX_LTR_SLOTS as u8);
        {
            let mut boot = self.state.bootstrap.write().unwrap();
            boot.capabilities.ltr_frame_repair_capable = clamped > 0;
            if let Some(catalog) = boot.capabilities.media_catalog.as_mut() {
                catalog.max_ltr_slots = u32::from(clamped);
            }
        }
        let next_writable = {
            let mut gcc = self.state.gcc.lock().unwrap();
            gcc.ltr_tracker.set_active_slots(clamped);
            gcc.ltr_tracker.choose_next_writable_slot()
        };
        for entry in self.state.track_states.iter() {
            entry.value().lock().unwrap().ltr_tracker.set_active_slots(clamped);
        }
        if let Ok(mut abr) = self.state.latest_abr.write() {
            abr.next_ltr_mark_slot = next_writable;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn send_video_frame_packetized(
        &self,
        track_id: u8,
        frame_id: u32,
        base_flags: u8,
        mark_as_ltr: bool,
        explicit_ref_slot: Option<u8>,
        min_parity_shards: usize,
        host_timing: Option<VideoE2eTimingExt>,
        sideband_tlvs: &[VideoSidebandTlv],
        raw_slices: &[&[u8]],
    ) -> Result<(u8, PacketizeFrameStats), String> {
        self.send_video_frame_packetized_with_fec(
            track_id,
            frame_id,
            base_flags,
            mark_as_ltr,
            explicit_ref_slot,
            None,
            min_parity_shards,
            host_timing,
            sideband_tlvs,
            raw_slices,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn send_video_frame_packetized_with_fec(
        &self,
        track_id: u8,
        frame_id: u32,
        base_flags: u8,
        mark_as_ltr: bool,
        explicit_ref_slot: Option<u8>,
        fec_pct_override: Option<u8>,
        min_parity_shards: usize,
        host_timing: Option<VideoE2eTimingExt>,
        sideband_tlvs: &[VideoSidebandTlv],
        raw_slices: &[&[u8]],
    ) -> Result<(u8, PacketizeFrameStats), String> {
        self.send_video_frame_packetized_with_ltr(
            track_id,
            frame_id,
            base_flags,
            mark_as_ltr,
            None,
            explicit_ref_slot,
            fec_pct_override,
            min_parity_shards,
            host_timing,
            sideband_tlvs,
            raw_slices,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn send_video_frame_packetized_with_ltr(
        &self,
        track_id: u8,
        frame_id: u32,
        mut base_flags: u8,
        mark_as_ltr: bool,
        explicit_mark_slot: Option<u8>,
        explicit_ref_slot: Option<u8>,
        fec_pct_override: Option<u8>,
        min_parity_shards: usize,
        host_timing: Option<VideoE2eTimingExt>,
        sideband_tlvs: &[VideoSidebandTlv],
        raw_slices: &[&[u8]],
    ) -> Result<(u8, PacketizeFrameStats), String> {
        let client = self.state.streaming_client().ok_or("no authorized media session")?;
        let session_id = client.media_session_id.load(Ordering::Acquire);
        let epoch = self.state.media_epoch.load(Ordering::Acquire);
        let _ = self.state.sync_migration_path_validation(&client.conn);
        self.check_media_gate_or_trip(&client.conn, frame_id)?;

        let submission = (mark_as_ltr || base_flags & VIDEO_FLAG_LTR_MARK != 0)
            .then(|| client.ltr_submission.lock().unwrap());
        let (mark_slot, ref_slot, active_slots) = self.plan_track_ltr_slots(
            track_id,
            frame_id,
            &mut base_flags,
            mark_as_ltr,
            explicit_mark_slot,
            explicit_ref_slot,
        )?;

        let (fec_pct, min_parity_shards) = self.state.video_fec(
            track_id == 0 && base_flags & VIDEO_FLAG_KEYFRAME == 0,
            fec_pct_override, min_parity_shards, raw_slices,
        );
        let probe_opt = if self.is_wire_observability_enabled() {
            let interval = self
                .state
                .observability_sample_interval
                .load(Ordering::Relaxed)
                .max(1);
            if (frame_id % interval) == 0 {
                host_timing
            } else {
                None
            }
        } else {
            None
        };

        if let Some(timing)=probe_opt && track_id==0 {
            self.state.network_debug.note_timing(frame_id,timing);
        }
        let boot = self.state.boot_mono;
        let input = probe_opt.map_or_else(Default::default, |timing| {
            let captured = (boot.elapsed().as_micros() as u64).saturating_sub(timing.total_host_us());
            client.input_timing.before_capture(track_id, captured)
        });
        let transport = ServerQuicVideoChannel {
            input,
            client: &client,
            state: &self.state,
            session_id,
            epoch,
            mark_slot,
            active_slots,
        };
        let stats = VideoPacketizer::send_frame(
            &transport,
            &client.media_sequence,
            || boot.elapsed().as_micros() as u64,
            &PacketizeFrameInput {
                track_id,
                media_epoch: epoch,
                frame_id,
                base_flags,
                mark_slot,
                ref_slot,
                fec_pct,
                min_parity_shards,
                sideband_tlvs,
                raw_slices,
                host_timing_probe: probe_opt,
            },
        )?;
        if !stats.used_uni_stream && stats.total_wire_bytes != 0
            && (track_id != 0 || base_flags & (VIDEO_FLAG_LTR_MARK | VIDEO_FLAG_LTR_REPAIR) != 0)
        {
            let owner = self.state.active_connection.read().unwrap();
            if owner.as_ref().is_some_and(|c| std::sync::Arc::ptr_eq(c, &client)) {
                transport.admitted(track_id, frame_id, base_flags);
            }
        }
        drop(submission);
        if !stats.used_uni_stream {
            // Include this train before sampling, even at a cadence below
            // the activity meter's 150 ms expiry.
            self.state.pacing_handle.record_video_bytes_sent(stats.total_wire_bytes);
            if track_id == 0 && stats.total_wire_bytes > 0 {
                self.state.sample_video_path(&client.conn, Some(&client));
            }
            if track_id == 0 && stats.total_wire_bytes > 0 && self.is_wire_observability_enabled() {
                self.state.network_debug.note_datagram();
            }
            if stats.total_wire_bytes > 16 * 1024 {
                self.state
                    .pacing_handle
                    .arm_video_uni_serialization_lease(stats.total_wire_bytes);
            }
        }
        Ok((mark_slot, stats))
    }

    pub fn send_video_aux_shard(
        &self,
        aux_kind: u8,
        frame_id: u32,
        aux_idx: u16,
        aux_total: u16,
        uncompressed_len: u32,
        payload: &[u8],
    ) -> Result<(), String> {
        let client = self.state.streaming_client().ok_or("no authorized media session")?;
        let epoch_low = (self.state.media_epoch.load(Ordering::Relaxed) & 0x00FF) as u8;
        let hdr = VideoAuxShardHeader {
            aux_kind,
            track_id: 0,
            epoch_low8: epoch_low,
            frame_id,
            aux_idx,
            aux_total,
            uncompressed_len,
        };
        if !hdr.is_valid_bounds() || payload.len() > MAX_VIDEO_AUX_UNCOMPRESSED_BYTES as usize {
            return Err("invalid VideoAuxShardHeader bounds (aux_idx/aux_total/uncompressed_len)".into());
        }
        client.conn.send_datagram(hdr.encode(DGRAM_VIDEO_AUX_SHARD, payload))
            .map_err(|e| format!("send_video_aux_shard failed: {}", e))
    }

    pub fn send_audio_frame(&self, channels_mask: u16, opus_bytes: &[u8]) -> Result<(), String> {
        self.send_audio_frame_spatial(channels_mask, 1024, 5_000, 1, &[], opus_bytes)
            .map(|_| ())
    }

    pub fn send_audio_frame_spatial(
        &self,
        channels_mask: u16,
        rms_energy_q15: u16,
        frame_duration_us: u32,
        bed_layout_id: u8,
        spatial_objects: &[SpatialAudioObject],
        opus_bytes: &[u8],
    ) -> Result<u32, String> {
        let client = self.state.streaming_client().ok_or("no authorized media session")?;
        if self.state.relay_breaker.waiting_for_consent()
            || client.audio_mode.load(Ordering::Acquire) == crate::protocol::AUDIO_OUTPUT_HOST {
            return Ok(0);
        }
        if self.state.performance_options.load(Ordering::Acquire) & crate::desktop_media::DESKTOP != 0 {
            let negotiated = self.state.active_downlink_frame_us.load(Ordering::Acquire);
            if negotiated == 0 || frame_duration_us != negotiated || channels_mask != 3
                || !spatial_objects.is_empty()
            {
                return Ok(0);
            }
        }
        let seq = self.state.downlink_audio_seq.fetch_add(1, Ordering::Relaxed);
        let hdr = AudioFrameHeader { flags: 0, channels_mask, tw_seq: 0, send_ts_us: 0 };
        let mut wire = encode_audio_frame_with_spatial(hdr, bed_layout_id, spatial_objects, opus_bytes)
            .try_into_mut().map_err(|_| "shared audio datagram")?;
        let (tw_seq, send_ts_us) = client.media_sequence.enqueue(|tw_seq| {
            let send_ts_us = self.state.boot_mono.elapsed().as_micros() as u64;
            wire[4..8].copy_from_slice(&tw_seq.to_le_bytes());
            wire[8..16].copy_from_slice(&send_ts_us.to_le_bytes());
            client.conn.send_datagram(wire.freeze()).map(|()| (tw_seq, send_ts_us))
        }).map_err(|e| format!("send_audio_frame_spatial failed: {e}"))?;
        self.state.aec_aligner.lock().unwrap().record_downlink_frame_with_tw_seq(
            seq, tw_seq, send_ts_us, rms_energy_q15, frame_duration_us,
        );
        Ok(seq)
    }

    pub fn pop_latest_uplink_mic(&self) -> Option<AlignedUplinkMicPacket> {
        self.state.mic_queue(None)?.pop_front()
    }

    pub fn track_decoder_sync_snapshot(
        &self,
        track_id: u8,
    ) -> Option<(Option<(u8, u32)>, bool, u32)> {
        if track_id == 0 {
            let acked = self.state.gcc.lock().unwrap().ltr_tracker.acked_slot();
            let has_dec = self.state.client_has_decoded_frame.load(Ordering::Acquire);
            let last_dec = self
                .state
                .client_last_decoded_frame_id
                .load(Ordering::Acquire);
            if !has_dec && acked.is_none() {
                return None;
            }
            return Some((acked, has_dec, last_dec));
        }
        let entry = self.state.track_states.get(&track_id)?;
        let ts = entry.lock().unwrap();
        Some((
            ts.ltr_tracker.acked_slot(),
            ts.has_decoded_frame,
            ts.last_decoded_frame_id,
        ))
    }
}
