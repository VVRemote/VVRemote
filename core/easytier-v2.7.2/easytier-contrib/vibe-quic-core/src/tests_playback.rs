use crate::client::DEFAULT_CLIENT_REASSEMBLED_QUEUE_CAP;
use crate::protocol::VIDEO_FLAG_KEYFRAME;
use crate::reassembler::{ReassembledVideoFrame, VideoFrameReassembler};
use crate::tests_experiment_control::connect;
use crate::video_queue::QueueLimits;
use std::collections::VecDeque;
use std::sync::atomic::Ordering::{Acquire, Relaxed};
use std::time::{Duration, Instant};

fn unit(id: u32, track: u8, anchor: bool, at: Instant) -> ReassembledVideoFrame {
    ReassembledVideoFrame {
        queued_at: Some(at),
        track_id: track,
        frame_id: id,
        media_epoch_low4: 1,
        flags: if anchor { VIDEO_FLAG_KEYFRAME } else { 0 },
        mark_slot: 0,
        ref_slot: 0,
        slice_count: 1,
        sideband_tlvs: Vec::new(),
        payload: bytes::Bytes::from_static(&[0, 0, 1, 65]),
    }
}

#[test]
fn age_and_capacity_trim_at_a_decodable_boundary_only() {
    let limits = QueueLimits::default();
    let t = Instant::now();
    for hz in [24, 30, 60, 90, 120, 144, 165, 200, 240] {
        limits.rate(hz * 100);
        let ttl = limits.lifetime();
        assert!(ttl <= Duration::from_millis(45) && ttl.as_micros() <= 3_000_000 / hz as u128);
        let mut gate = VideoFrameReassembler::new_for_client_queue();
        let mut q = VecDeque::from([unit(1, 0, true, t), unit(2, 0, false, t)]);
        assert!(!limits.enforce(&mut q, &mut gate, t + ttl - Duration::from_micros(1)));
        assert_eq!(q.len(), 2);
        q.push_back(unit(55, 1, true, t + ttl));
        q.push_back(unit(3, 0, true, t + ttl));
        q.push_back(unit(4, 0, false, t + ttl));
        assert!(!limits.enforce(&mut q, &mut gate, t + ttl));
        assert_eq!(q.iter().map(|f| f.frame_id).collect::<Vec<_>>(), [55, 3, 4]);
        assert!(!gate.needs_ltr_repair(0));
        q.clear();
        for id in 0..=DEFAULT_CLIENT_REASSEMBLED_QUEUE_CAP {
            q.push_back(unit(id as u32, 0, id == 0, t));
        }
        assert!(limits.enforce(&mut q, &mut gate, t));
        assert!(q.is_empty() && gate.needs_ltr_repair(0));
        assert!(!gate.needs_ltr_repair(1));
    }
}

#[tokio::test]
async fn consumer_pauses_do_not_play_a_stale_backlog() {
    use crate::gcc::LossRecoveryAction;
    let (server, client, _, _) = connect().await;
    let bytes = [0x41; 768];
    let push = |id, key| {
        server
            .send_video_frame_packetized(
                0,
                id,
                if key { VIDEO_FLAG_KEYFRAME } else { 0 },
                false,
                None,
                0,
                None,
                &[],
                &[&bytes],
            )
            .unwrap()
    };
    for (i, pause) in [50, 100, 200].into_iter().enumerate() {
        let first = 100 + i as u32 * 200;
        push(first, true);
        tokio::time::timeout(Duration::from_millis(500), async {
            while client
                .received_reassembled_frames
                .lock()
                .unwrap()
                .is_empty()
            {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
        let started = Instant::now();
        let mut n = 1;
        while started.elapsed() < Duration::from_millis(pause) {
            push(first + n, false);
            n += 1;
            tokio::time::sleep(Duration::from_millis(7)).await;
            assert!(
                client.received_reassembled_frames.lock().unwrap().len()
                    <= DEFAULT_CLIENT_REASSEMBLED_QUEUE_CAP
            );
        }
        assert!(client.next_video(8192).unwrap().is_none());
        tokio::time::timeout(Duration::from_millis(500), async {
            while server.poll_abr_decision().recovery_action == LossRecoveryAction::None {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
        let resume = Instant::now();
        let anchor = first + 100;
        push(anchor, true);
        tokio::time::timeout(Duration::from_millis(500), async {
            loop {
                if let Some(f) = client.next_video(8192).unwrap() {
                    assert_eq!(f.frame_id, anchor);
                    assert_ne!(f.flags & VIDEO_FLAG_KEYFRAME, 0);
                    break;
                }
                // At 144 Hz a single Windows timer tick can consume most
                // of the queue lifetime. Use the consumer's readiness event
                // off the Tokio worker and retain the 500 ms test deadline.
                let ready = client.video_ready.clone();
                tokio::task::spawn_blocking(move || ready.wait(Duration::from_millis(50)))
                    .await
                    .unwrap();
            }
        })
        .await
        .unwrap();
        println!(
            "pause_ms={pause} fresh_anchor_us={}",
            resume.elapsed().as_micros()
        );
    }
    assert_eq!(client.video_limits.repairs.load(Relaxed), 3);
    assert!(client.video_limits.skipped.load(Relaxed) >= 3);
    assert_eq!(client.video_limits.fps_x100.load(Acquire), 14_400);
}

#[tokio::test]
async fn explicit_startup_repair_can_wake_a_silent_exhausted_track_without_storms() {
    use crate::reassembler::MAX_REPAIR_FEEDBACK_RETRIES;
    let (_server, client, _, _) = connect().await;
    let now = Instant::now();
    {
        let mut reasm = client.reassembler.lock().unwrap();
        let gate = reasm.track_gates.entry(0).or_default();
        gate.needs_ltr_repair = true;
        gate.repair_retry_count = MAX_REPAIR_FEEDBACK_RETRIES;
        gate.last_repair_feedback_at = Some(now);
    }
    assert!(client.request_video_repair());
    {
        let mut reasm = client.reassembler.lock().unwrap();
        assert!(reasm.take_repair_feedback_packet_at(1, now).is_none());
        reasm
            .track_gates
            .get_mut(&0)
            .unwrap()
            .last_repair_feedback_at = Some(now - Duration::from_secs(1));
    }
    assert!(client.request_video_repair());
    assert!(client.request_video_repair());
    let mut reasm = client.reassembler.lock().unwrap();
    assert!(reasm.take_repair_feedback_packet_at(2, now).is_some());
    assert!(
        reasm
            .take_repair_feedback_packet_at(3, now + Duration::from_secs(2))
            .is_none()
    );
}

#[tokio::test]
async fn stale_frame_is_rechecked_on_dequeue_after_the_producer_stops() {
    let (_, client, _, _) = connect().await;
    let now = Instant::now();
    client
        .received_reassembled_frames
        .lock()
        .unwrap()
        .push_back(unit(19, 0, true, now));
    assert_eq!(client.next_video(2).unwrap_err().bytes, 4);
    client
        .received_reassembled_frames
        .lock()
        .unwrap()
        .front_mut()
        .unwrap()
        .queued_at = Some(now - Duration::from_millis(100));
    assert!(client.next_video(16).unwrap().is_none());
    assert!(client.reassembler.lock().unwrap().needs_ltr_repair(0));
}

#[test]
fn later_stream_completion_does_not_remove_the_missing_predecessors_guard() {
    use crate::dgram_video::VideoStreamFrameHeader;
    use bytes::Bytes;
    let start = Instant::now();
    for fps in [50u32, 60, 90, 100, 120, 144] {
        let mut a = VideoFrameReassembler::new_for_client_queue();
        let header = |frame_id, flags| VideoStreamFrameHeader {
            frame_id,
            flags,
            track_id: 0,
            reserved: 0,
            epoch_and_ltr: 16,
            payload_len: 1,
            send_ts_us: 0,
        };
        let deliver = |a: &mut VideoFrameReassembler, id, flags, t| {
            a.ingest_assembled_stream_frame_at(
                header(id, flags),
                vec![],
                Bytes::from_static(&[17]),
                t,
            )
        };
        assert_eq!(deliver(&mut a, 0, VIDEO_FLAG_KEYFRAME, start).len(), 1);
        let step = Duration::from_micros(1_000_000 / u64::from(fps));
        for cycle in 0..fps * 60 {
            let t = start + step * (cycle * 2 + 1);
            let n = cycle * 2 + 1;
            a.notify_stream_frame_started(0, n, 0, 1, t).unwrap();
            a.notify_stream_frame_started(0, n + 1, 0, 1, t + step)
                .unwrap();
            assert!(deliver(&mut a, n + 1, 0, t + step).is_empty());
            let late = t + step + Duration::from_millis(13);
            a.flush_expired_holds_at(late);
            assert!(!a.needs_ltr_repair(0));
            let frames = deliver(&mut a, n, 0, late);
            assert_eq!(frames.len(), 2);
            assert_eq!((frames[0].frame_id, frames[1].frame_id), (n, n + 1));
            assert!(a.track_gates[&0].flights.is_empty());
        }
        println!(
            "rate={fps} out_of_order_pairs={} unneeded_repairs=0",
            fps * 60
        );
    }
}

#[tokio::test]
async fn four_blocked_streams_do_not_starve_a_new_keyframe() {
    let (server, client, _, _) = connect().await;
    let conn = server.state.streaming_client().unwrap();
    let mut partial = Vec::new();
    for _ in 0..4 {
        let mut send = conn.conn.open_uni().await.unwrap();
        send.write_all(b"VV").await.unwrap();
        partial.push(send);
        tokio::time::sleep(Duration::from_millis(6)).await;
    }
    let start = Instant::now();
    server
        .send_video_frame_packetized(
            0,
            80,
            VIDEO_FLAG_KEYFRAME,
            false,
            None,
            0,
            None,
            &[],
            &[&[1; 512]],
        )
        .unwrap();
    tokio::time::timeout(Duration::from_millis(250), async {
        loop {
            if let Some(frame) = client.pop_reassembled_video_frame() {
                assert_eq!(frame.frame_id, 80);
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
    println!("blocked=4 anchor_us={}", start.elapsed().as_micros());
    drop(partial);
}

#[test]
fn sparse_erasure_is_recovered_at_the_real_datagram_boundary() {
    use crate::packetizer::{DatagramChannel, MediaSequence, PacketizeFrameInput, VideoPacketizer};
    use crate::protocol::TransportFeedbackPacket;
    use bytes::Bytes;
    use std::sync::Mutex;
    struct Capture(Mutex<Vec<Bytes>>);
    impl DatagramChannel for Capture {
        fn max_datagram_size(&self) -> Option<usize> {
            Some(1144)
        }
        fn send_datagram(&self, d: Bytes) -> Result<(), quinn::SendDatagramError> {
            self.0.lock().unwrap().push(d);
            Ok(())
        }
    }
    let mut gcc = crate::gcc::VibeGccController::new(100_000, 5000, 14400, 0);
    let feedback = TransportFeedbackPacket {
        feedback_seq: 1,
        received_packets_window: 511,
        lost_packets_window: 1,
        ..Default::default()
    };
    let fec = gcc
        .on_peer_feedback(&feedback, 8_000, 100_000_000)
        .recommended_fec_pct;
    assert_eq!(fec, 1);
    let channel = Capture(Mutex::new(Vec::new()));
    let seq = MediaSequence::new(10);
    let data = vec![33; 35_836];
    let mut recovered = 0;
    for id in 1..=32 {
        for pct in [0, fec] {
            let result = VideoPacketizer::send_frame(
                &channel,
                &seq,
                || 100,
                &PacketizeFrameInput {
                    track_id: 0,
                    media_epoch: 1,
                    frame_id: id,
                    base_flags: 0,
                    mark_slot: 0,
                    ref_slot: 0,
                    fec_pct: pct,
                    min_parity_shards: 0,
                    sideband_tlvs: &[],
                    raw_slices: &[&data],
                    host_timing_probe: None,
                },
            )
            .unwrap();
            assert_eq!(
                (result.total_data_shards, result.total_parity_shards),
                (32, pct as usize)
            );
            let mut a = VideoFrameReassembler::new();
            let mut decoded = Vec::new();
            for (index, d) in channel.0.lock().unwrap().drain(..).enumerate() {
                if index != id as usize - 1 {
                    decoded.extend(a.push_wire_datagram_ordered(d));
                }
            }
            if pct == 0 {
                assert!(decoded.is_empty());
            } else {
                assert_eq!(decoded.len(), 1);
                assert_eq!(decoded[0].payload.as_ref(), data);
                recovered += 1;
            }
        }
    }
    assert_eq!(recovered, 32);
}

#[tokio::test]
async fn measured_decode_and_submission_use_only_the_same_video_probe() {
    use crate::observability::VideoE2eTimingExt;
    use crate::playback::{DECODED, SUBMITTED};
    let (server, client, _, _) = connect().await;
    client
        .set_observability_config(true, 1, true)
        .await
        .unwrap();
    let timing = VideoE2eTimingExt {
        host_capture_dur_us: 77,
        host_encode_dur_us: 1760,
        ..Default::default()
    };
    server
        .send_video_frame_packetized(
            0,
            50,
            VIDEO_FLAG_KEYFRAME,
            false,
            None,
            0,
            Some(timing),
            &[],
            &[&[8; 1200]],
        )
        .unwrap();
    let frame = tokio::time::timeout(Duration::from_millis(500), async {
        loop {
            if let Some(frame) = client.pop_reassembled_video_frame() {
                break frame;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(frame.frame_id, 50);
    assert!(client.live_delivery_diagnostic().is_none());
    assert!(client.video_stage(0, 51, DECODED, 400).is_none());
    tokio::time::sleep(Duration::from_millis(3)).await;
    assert!(client.video_stage(0, 50, DECODED, 400).unwrap() >= 1000);
    assert!(client.live_delivery_diagnostic().is_none());
    tokio::time::sleep(Duration::from_millis(3)).await;
    client.video_stage(0, 50, SUBMITTED, 0).unwrap();
    let saved = client
        .received_timing_probes
        .lock()
        .unwrap()
        .pop_front()
        .unwrap();
    let mut other = saved;
    other.0.frame_id += 1;
    other.0.timing.host_encode_dur_us = 999;
    client
        .received_timing_probes
        .lock()
        .unwrap()
        .push_back(other);
    assert!(client.live_delivery_diagnostic().is_none());
    client
        .received_timing_probes
        .lock()
        .unwrap()
        .push_back(saved);
    let (diag, x) = client.live_delivery_diagnostic().unwrap();
    assert_eq!(
        (
            diag.frame_id,
            diag.host_encode_dur_us,
            diag.client_decode_dur_us
        ),
        (50, 1760, 400)
    );
    assert!(x.present_us >= 1000 && x.samples == 1);
    assert_eq!(
        (x.p50_us, x.p95_us, x.p99_us),
        (
            diag.total_glass_to_glass_us,
            diag.total_glass_to_glass_us,
            diag.total_glass_to_glass_us
        )
    );
    assert_eq!(client.live_delivery_diagnostic().unwrap().1.samples, 1);
}

#[test]
fn decoder_pressure_is_sustained_bounded_and_recovers() {
    use crate::protocol::TransportFeedbackPacket;
    let mut pulse = crate::receiver_pressure::ReceiverPressure::default();
    let mut fb = TransportFeedbackPacket {
        decoder_pending_frames: 4,
        avg_decode_time_us: 7600,
        ltr_control_byte: TransportFeedbackPacket::pack_ltr_control_v12_auth_with_mask(
            false, true, false, 0, 0,
        ),
        ..Default::default()
    };
    let now = Instant::now();
    for i in 0..32 {
        let tick = now + Duration::from_millis(i * 100);
        pulse.observe(&fb, tick, 144.0, 100_000);
        let rate = pulse.apply(tick, 100_000);
        if i < 2 {
            assert_eq!(rate, 100_000)
        } else {
            assert!((80_000..100_000).contains(&rate))
        }
        assert!(pulse.apply(tick, 25_000) <= 25_000);
    }
    fb.decoder_pending_frames = 0;
    fb.avg_decode_time_us = 2700;
    for i in 32..48 {
        pulse.observe(&fb, now + Duration::from_millis(i * 100), 144.0, 100_000);
    }
    assert_eq!(
        pulse.apply(now + Duration::from_millis(4800), 100_000),
        100_000
    );
}

#[test]
fn delayed_reliable_reference_unlocks_more_than_eight_predictions() {
    use crate::dgram_video::VideoStreamFrameHeader;
    let t = Instant::now();
    let mut a = VideoFrameReassembler::new_for_client_queue();
    let send = |a: &mut VideoFrameReassembler, frame_id, flags, now| {
        a.ingest_assembled_stream_frame_at(
            VideoStreamFrameHeader {
                track_id: 0,
                frame_id,
                flags,
                epoch_and_ltr: 16,
                payload_len: 1,
                reserved: 0,
                send_ts_us: 1,
            },
            vec![],
            bytes::Bytes::from_static(&[1]),
            now,
        )
    };
    assert_eq!(send(&mut a, 1, VIDEO_FLAG_KEYFRAME, t).len(), 1);
    a.notify_stream_frame_started(0, 2, 0, 1, t).unwrap();
    for i in 3..=18 {
        assert!(send(&mut a, i, 0, t + Duration::from_millis(u64::from(i) * 3)).is_empty());
    }
    let ready = send(&mut a, 2, 0, t + Duration::from_millis(65));
    assert_eq!(
        ready.iter().map(|f| f.frame_id).collect::<Vec<_>>(),
        (2..=18).collect::<Vec<_>>()
    );
    assert!(!a.needs_ltr_repair(0));
    assert!(send(&mut a, 20, 0, t + Duration::from_millis(80)).is_empty());
    a.flush_expired_holds_at(t + Duration::from_millis(86));
    assert!(a.needs_ltr_repair(0));
    assert_eq!(send(&mut a, 19, 0, t + Duration::from_millis(89)).len(), 2);
    assert!(!a.needs_ltr_repair(0));
}

#[test]
fn video_window_and_clean_path_recover_after_a_transient_spike() {
    use crate::gcc::{BandwidthUsageState, VibeGccController};
    let pacing = crate::congestion::SharedGccPacingHandle::new(100_000);
    pacing.set_measured_video_kbps(100_000);
    assert!(pacing.connection_window(8000) >= 100_000);
    for fps in [50, 60, 90, 100, 120, 144] {
        let mut gcc = VibeGccController::new(100_000, 5000, fps * 100, 0);
        gcc.observe_quic_path_stats(8000, 100, 0, 0, 5_000_000);
        let dip = gcc.observe_quic_path_stats(33000, 200, 0, 1, 5_100_000);
        assert_eq!(dip.state, BandwidthUsageState::Overusing);
        let mut last = dip;
        for i in 1..=fps * 60 {
            last = gcc.observe_quic_path_stats(
                8000,
                200 + u64::from(i) * 50,
                0,
                1,
                5_100_000 + u64::from(i) * 1_000_000 / u64::from(fps),
            );
        }
        assert_eq!(last.state, BandwidthUsageState::Normal);
        assert!(!last.should_drop_pending_non_ref);
        assert!(last.recommended_encoder_bitrate_kbps > dip.recommended_encoder_bitrate_kbps);
        assert!(last.recommended_encoder_bitrate_kbps <= 100_000);
    }
}

#[test]
fn a_newer_stream_anchor_may_overtake_a_datagram_without_replaying_old_content() {
    use crate::dgram_video::{VideoShardHeader, VideoStreamFrameHeader};
    use crate::protocol::VIDEO_FLAG_END_OF_FRAME;
    use bytes::Bytes;

    let start = Instant::now();
    for order in [[1u32, 2, 3, 4], [1, 3, 2, 4], [1, 3, 4, 2]] {
        let mut gate = VideoFrameReassembler::new_for_client_queue();
        let mut delivered = Vec::new();
        for (i, id) in order.into_iter().enumerate() {
            let now = start + Duration::from_millis(i as u64);
            let ready = if id == 1 || id == 3 {
                gate.ingest_assembled_stream_frame_at(
                    VideoStreamFrameHeader {
                        flags: VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_END_OF_FRAME,
                        epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(1, 0, 0),
                        track_id: 0,
                        reserved: 0,
                        frame_id: id,
                        payload_len: 1,
                        send_ts_us: 0,
                    },
                    vec![],
                    Bytes::from(vec![id as u8]),
                    now,
                )
            } else {
                gate.push_decoded_shard_ordered_at(
                    VideoShardHeader {
                        flags: VIDEO_FLAG_END_OF_FRAME,
                        epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(1, 0, 0),
                        track_id: 0,
                        tw_seq: id / 2,
                        send_ts_us: 0,
                        frame_id: id,
                        shard_idx: 0,
                        data_shards: 1,
                        parity_shards: 0,
                        reserved: 0,
                    },
                    &[1, 0, 0, 0, id as u8],
                    now,
                )
            };
            for frame in ready {
                assert_eq!(frame.payload.as_ref(), &[frame.frame_id as u8]);
                gate.notify_frame_enqueued(&frame);
                delivered.push(frame.frame_id);
            }
        }
        let expected = if order[1] == 2 {
            vec![1, 2, 3, 4]
        } else {
            vec![1, 3, 4]
        };
        assert_eq!(delivered, expected, "input order {order:?}");
        gate.flush_expired_holds_at(start + Duration::from_millis(300));
        assert!(!gate.needs_ltr_repair(0), "unexpected repair for {order:?}");
    }
}

#[test]
fn recovered_batch_on_non_empty_queue_sizes_burst_with_queued_depth() {
    use crate::reassembler::MAX_REORDER_HOLD_FRAMES;

    let cap = DEFAULT_CLIENT_REASSEMBLED_QUEUE_CAP;
    let t = Instant::now();

    // Full queue (cap frames) + small recovered batch (2 frames) = cap + 2.
    let limits = QueueLimits::default();
    let mut gate = VideoFrameReassembler::new_for_client_queue();
    let mut q: VecDeque<_> = (1..=cap as u32).map(|id| unit(id, 0, id == 1, t)).collect();
    limits.note_release(0, &q, 2);
    for id in (cap as u32 + 1)..=(cap as u32 + 2) {
        q.push_back(unit(id, 0, false, t));
    }
    assert!(!limits.enforce(&mut q, &mut gate, t));
    assert_eq!(q.len(), cap + 2);
    assert!(!gate.needs_ltr_repair(0));
    assert_eq!(limits.skipped.load(Relaxed), 0);

    // Full queue (cap frames) + maximum reorder recovery batch (33 frames) = 42 frames.
    let limits = QueueLimits::default();
    let mut gate = VideoFrameReassembler::new_for_client_queue();
    let mut q: VecDeque<_> = (1..=cap as u32).map(|id| unit(id, 0, id == 1, t)).collect();
    let max_batch = MAX_REORDER_HOLD_FRAMES + 1;
    limits.note_release(0, &q, max_batch);
    for id in (cap as u32 + 1)..=(cap + max_batch) as u32 {
        q.push_back(unit(id, 0, false, t));
    }
    assert!(!limits.enforce(&mut q, &mut gate, t));
    assert_eq!(q.len(), cap + max_batch);
    assert!(!gate.needs_ltr_repair(0));
    assert_eq!(limits.skipped.load(Relaxed), 0);

    // Single-frame arrival onto a full queue with burst == 0 still evicts and repairs.
    let limits = QueueLimits::default();
    let mut gate = VideoFrameReassembler::new_for_client_queue();
    let mut q: VecDeque<_> = (1..=cap as u32).map(|id| unit(id, 0, id == 1, t)).collect();
    limits.note_release(0, &q, 1);
    q.push_back(unit(cap as u32 + 1, 0, false, t));
    assert!(limits.enforce(&mut q, &mut gate, t));
    assert!(q.is_empty());
    assert!(gate.needs_ltr_repair(0));

    // Stale queued frames older than lifetime() are still evicted even when a
    // recovered P-frame batch arrives, keeping playback latency bounded.
    let limits = QueueLimits::default();
    let ttl = limits.lifetime();
    let mut gate = VideoFrameReassembler::new_for_client_queue();
    let mut q: VecDeque<_> = (1..=cap as u32).map(|id| unit(id, 0, id == 1, t)).collect();
    limits.note_release(0, &q, 4);
    for id in (cap as u32 + 1)..=(cap as u32 + 4) {
        q.push_back(unit(id, 0, false, t + ttl));
    }
    assert!(limits.enforce(&mut q, &mut gate, t + ttl));
    assert!(q.is_empty());
    assert!(gate.needs_ltr_repair(0));
}

#[test]
fn post_trim_fresh_idr_anchor_with_trailing_p_frames_survives() {
    let cap = DEFAULT_CLIENT_REASSEMBLED_QUEUE_CAP;
    let limits = QueueLimits::default();
    let ttl = limits.lifetime();
    let t = Instant::now();
    let mut gate = VideoFrameReassembler::new_for_client_queue();

    // 2 stale frames + 1 fresh IDR + (cap + 2) trailing fresh P-frames (12 frames from IDR).
    let mut q = VecDeque::from([unit(1, 0, true, t), unit(2, 0, false, t)]);
    q.push_back(unit(10, 0, true, t + ttl));
    for offset in 1..=(cap as u32 + 2) {
        q.push_back(unit(10 + offset, 0, false, t + ttl));
    }

    assert!(!limits.enforce(&mut q, &mut gate, t + ttl));
    assert_eq!(q.len(), cap + 3);
    assert_eq!(q.front().unwrap().frame_id, 10);
    assert_ne!(q.front().unwrap().flags & VIDEO_FLAG_KEYFRAME, 0);
    assert!(!gate.needs_ltr_repair(0));
    assert_eq!(limits.skipped.load(Relaxed), 2);
    assert_eq!(limits.repairs.load(Relaxed), 0);

    // Custom lower cap does not allow post-trim burst expansion.
    let custom = QueueLimits::default();
    custom.cap.store(3, Relaxed);
    let mut gate = VideoFrameReassembler::new_for_client_queue();
    let mut q = VecDeque::from([
        unit(1, 0, true, t),
        unit(10, 0, true, t + ttl),
        unit(11, 0, false, t + ttl),
        unit(12, 0, false, t + ttl),
        unit(13, 0, false, t + ttl),
    ]);
    assert!(custom.enforce(&mut q, &mut gate, t + ttl));
    assert!(q.is_empty());
    assert!(gate.needs_ltr_repair(0));
}

#[test]
fn multi_track_queue_uses_per_track_depth_without_evicting_healthy_track() {
    let cap = DEFAULT_CLIENT_REASSEMBLED_QUEUE_CAP;
    let limits = QueueLimits::default();
    let ttl = limits.lifetime();
    let t = Instant::now();
    let mut gate = VideoFrameReassembler::new_for_client_queue();

    // Track 0 has 6 fresh frames (<= cap), Track 1 has 5 fresh frames (<= cap).
    // Combined depth (11) exceeds cap (9), but neither track is stale.
    let mut q = VecDeque::new();
    for id in 1..=6u32 {
        q.push_back(unit(id, 0, id == 1, t));
    }
    for id in 101..=105u32 {
        q.push_back(unit(id, 1, id == 101, t));
    }
    assert!(!limits.enforce(&mut q, &mut gate, t));
    assert_eq!(q.len(), 11);
    assert!(!gate.needs_ltr_repair(0));
    assert!(!gate.needs_ltr_repair(1));

    // Overflow Track 1 to cap + 1 frames while Track 0 remains healthy at index 0.
    // Only Track 1 should be evicted and request repair; Track 0 stays intact.
    for id in 106..=(100 + cap as u32 + 1) {
        q.push_back(unit(id, 1, false, t));
    }
    assert!(limits.enforce(&mut q, &mut gate, t));
    assert_eq!(
        q.iter()
            .map(|f| (f.track_id, f.frame_id))
            .collect::<Vec<_>>(),
        (1..=6u32).map(|id| (0, id)).collect::<Vec<_>>()
    );
    assert!(!gate.needs_ltr_repair(0));
    assert!(gate.needs_ltr_repair(1));

    // Track 1 behind healthy Track 0 trims stale prefix to a fresh IDR with > cap
    // trailing P-frames without touching Track 0 or triggering repair.
    let limits = QueueLimits::default();
    let mut gate = VideoFrameReassembler::new_for_client_queue();
    let mut q = VecDeque::from([
        unit(1, 0, true, t + ttl),
        unit(2, 0, false, t + ttl),
        unit(200, 1, true, t),
        unit(201, 1, false, t),
        unit(210, 1, true, t + ttl),
    ]);
    for offset in 1..=(cap as u32 + 1) {
        q.push_back(unit(210 + offset, 1, false, t + ttl));
    }
    assert!(!limits.enforce(&mut q, &mut gate, t + ttl));
    assert_eq!(
        q.iter()
            .filter(|f| f.track_id == 0)
            .map(|f| f.frame_id)
            .collect::<Vec<_>>(),
        vec![1, 2]
    );
    let track1_ids: Vec<u32> = q
        .iter()
        .filter(|f| f.track_id == 1)
        .map(|f| f.frame_id)
        .collect();
    assert_eq!(
        track1_ids,
        (210..=(210 + cap as u32 + 1)).collect::<Vec<_>>()
    );
    assert!(!gate.needs_ltr_repair(0));
    assert!(!gate.needs_ltr_repair(1));
}

#[test]
fn burst_credit_is_track_local_but_compressed_memory_is_shared() {
    let cap = DEFAULT_CLIENT_REASSEMBLED_QUEUE_CAP as u32;
    let limits = QueueLimits::default();
    let now = Instant::now();
    let mut gate = VideoFrameReassembler::new_for_client_queue();
    let mut q = VecDeque::new();
    limits.note_release(0, &q, (cap + 2) as usize);
    q.extend((1..=cap + 2).map(|id| unit(id, 0, id == 1, now)));
    q.extend((1..=cap + 1).map(|id| unit(id, 1, id == 1, now)));
    assert!(limits.enforce(&mut q, &mut gate, now));
    assert_eq!(q.len(), (cap + 2) as usize);
    assert!(q.iter().all(|f| f.track_id == 0));
    assert!(!gate.needs_ltr_repair(0));
    assert!(gate.needs_ltr_repair(1));

    let limits = QueueLimits::default();
    let mut gate = VideoFrameReassembler::new_for_client_queue();
    q.clear();
    let large = bytes::Bytes::from(vec![
        0;
        crate::dgram_video::MAX_STREAM_VIDEO_FRAME_BYTES
            as usize
    ]);
    for track in [0, 1] {
        limits.note_release(track, &q, 17);
        for id in 1..=17 {
            let mut frame = unit(id, track, id == 1, now);
            frame.payload = large.clone();
            q.push_back(frame);
        }
    }
    assert!(limits.enforce(&mut q, &mut gate, now));
    assert_eq!(q.len(), 17);
    assert!(q.iter().all(|f| f.track_id == 0));
    assert!(!gate.needs_ltr_repair(0));
    assert!(gate.needs_ltr_repair(1));
}
