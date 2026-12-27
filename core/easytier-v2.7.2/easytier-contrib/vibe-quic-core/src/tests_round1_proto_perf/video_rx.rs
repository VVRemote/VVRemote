use super::*;

mod test_alloc_counter {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    thread_local! {
        static COUNTING: Cell<bool> = const { Cell::new(false) };
        static ALLOCS: Cell<usize> = const { Cell::new(0) };
    }

    struct CountingAllocator;

    #[global_allocator]
    static GLOBAL_ALLOC: CountingAllocator = CountingAllocator;

    // The test-only allocator delegates unchanged to System. Counting never
    // allocates or panics, including during thread-local destruction.
    fn record() {
        if COUNTING.try_with(Cell::get).unwrap_or(false) {
            let _ = ALLOCS.try_with(|count| count.set(count.get().saturating_add(1)));
        }
    }

    unsafe impl GlobalAlloc for CountingAllocator {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            record();
            unsafe { System.alloc(layout) }
        }

        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            record();
            unsafe { System.alloc_zeroed(layout) }
        }

        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            record();
            unsafe { System.realloc(ptr, layout, new_size) }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    pub fn measure_allocs<R>(f: impl FnOnce() -> R) -> (R, usize) {
        ALLOCS.with(|a| a.set(0));
        COUNTING.with(|c| c.set(true));
        let res = f();
        COUNTING.with(|c| c.set(false));
        let count = ALLOCS.with(Cell::get);
        (res, count)
    }
}

#[test]
fn test_flush_expired_holds_zero_alloc_steady_state_and_scratch_reuse() {
    let mut reasm = VideoFrameReassembler::new();
    let now = Instant::now();
    let mk_single_shard = |tid: u8, fid: u32, flags: u8| -> (VideoShardHeader, Vec<u8>) {
        let mut stripe = Vec::with_capacity(5);
        stripe.extend_from_slice(&1u32.to_le_bytes());
        stripe.push(0xAA);
        (
            VideoShardHeader {
                flags: flags | VIDEO_FLAG_END_OF_FRAME,
                epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(1, 0, 0),
                track_id: tid,
                tw_seq: fid,
                send_ts_us: 0,
                frame_id: fid,
                shard_idx: 0,
                data_shards: 1,
                parity_shards: 0,
                reserved: 0,
            },
            stripe,
        )
    };

    // Deliver keyframes on two tracks so track_gates has multiple entries with hold_len == 0.
    let (h0, s0) = mk_single_shard(0, 0, VIDEO_FLAG_KEYFRAME);
    let (h1, s1) = mk_single_shard(1, 0, VIDEO_FLAG_KEYFRAME);
    assert_eq!(reasm.push_decoded_shard_ordered_at(h0, &s0, now).len(), 1);
    assert_eq!(reasm.push_decoded_shard_ordered_at(h1, &s1, now).len(), 1);
    assert_eq!(reasm.held_reorder_count(0), 0);
    assert_eq!(reasm.held_reorder_count(1), 0);

    // Steady-state flush with zero held frames must perform zero heap allocations.
    let (_, steady_allocs) = test_alloc_counter::measure_allocs(|| {
        for _ in 0..1_000 {
            reasm.flush_expired_holds_at(now);
        }
    });
    assert_eq!(
        steady_allocs, 0,
        "flush_expired_holds_at must allocate 0 times when no frames are held"
    );

    // Create an out-of-order hold on track 0 (frame 2 while expecting frame 1).
    let (h2, s2) = mk_single_shard(0, 2, 0);
    assert!(reasm.push_decoded_shard_ordered_at(h2, &s2, now).is_empty());
    assert_eq!(reasm.held_reorder_count(0), 1);

    // First flush with an active hold primes hold_flush_scratch; subsequent calls reuse it with 0 allocs.
    reasm.flush_expired_holds_at(now + Duration::from_millis(1));
    assert_eq!(reasm.held_reorder_count(0), 1);

    let (_, reuse_allocs) = test_alloc_counter::measure_allocs(|| {
        for _ in 0..100 {
            reasm.flush_expired_holds_at(now + Duration::from_millis(2));
        }
    });
    assert_eq!(
        reuse_allocs, 0,
        "flush_expired_holds_at must reuse hold_flush_scratch without reallocating"
    );

    // Expiring the hold still clears it and triggers repair.
    reasm.flush_expired_holds_at(now + Duration::from_millis(10));
    assert_eq!(reasm.held_reorder_count(0), 0);
    assert!(reasm.needs_ltr_repair(0));
}

#[test]
fn test_recent_frame_spans_fifo_eviction_and_multitrack_lookup() {
    use crate::client_rx::{RECENT_FRAME_SPANS_CAP, RecentFrameSpans};

    let mut spans = RecentFrameSpans::new();
    assert_eq!(spans.len(), 0);
    assert!(spans.get(1, 0, 0).is_none());
    assert!(spans.find_latest_by_track_and_frame(0, 0).is_none());

    // Fill all 64 slots across 2 tracks.
    for i in 0..RECENT_FRAME_SPANS_CAP as u32 {
        let track = (i % 2) as u8;
        let t = u64::from(i) * 100;
        spans.record(track, i, 1, t, t + 10);
    }
    assert_eq!(spans.len(), RECENT_FRAME_SPANS_CAP);

    // Update both the most-recently-written slot (fast path) and an older slot (index path).
    spans.record(1, 63, 1, 6290, 6350);
    let s63 = spans.get(1, 1, 63).expect("frame 63 present");
    assert_eq!(s63.first_recv_us, 6290);
    assert_eq!(s63.last_recv_us, 6350);

    spans.record(0, 10, 1, 950, 1050);
    let s10 = spans.get(1, 0, 10).expect("frame 10 present");
    assert_eq!(s10.first_recv_us, 950);
    assert_eq!(s10.last_recv_us, 1050);
    assert_eq!(spans.len(), RECENT_FRAME_SPANS_CAP);

    // Inserting a 65th frame must evict slot 0 (frame 0, track 0, epoch 1) in exact FIFO order
    // without aliasing the evicted key to the newly inserted frame.
    spans.record(0, 64, 1, 6400, 6410);
    assert_eq!(spans.len(), RECENT_FRAME_SPANS_CAP);
    assert!(
        spans.get(1, 0, 0).is_none(),
        "oldest FIFO entry must be evicted"
    );
    assert!(spans.find_latest_by_track_and_frame(0, 0).is_none());
    assert!(
        spans.get(1, 1, 1).is_some(),
        "second oldest entry must remain"
    );
    assert_eq!(spans.get(1, 0, 64).unwrap().first_recv_us, 6400);

    // Same (track_id, frame_id) in a newer epoch: find_latest_by_track_and_frame must return the newer epoch.
    spans.record(0, 10, 2, 9000, 9050);
    assert_eq!(spans.get(1, 0, 10).unwrap().first_recv_us, 950);
    assert_eq!(spans.get(2, 0, 10).unwrap().first_recv_us, 9000);
    let latest = spans
        .find_latest_by_track_and_frame(0, 10)
        .expect("latest epoch for (0, 10)");
    assert_eq!(latest.epoch, 2);
    assert_eq!(latest.first_recv_us, 9000);

    // Steady-state churn across 256 additional frames must perform zero heap allocations.
    let (_, churn_allocs) = test_alloc_counter::measure_allocs(|| {
        for i in 100u32..356u32 {
            let track = (i % 4) as u8;
            let epoch = ((i / 64) & 0x0F) as u8;
            for shard in 0u64..4 {
                let ts = u64::from(i) * 100 + shard;
                spans.record(track, i, epoch, ts, ts);
            }
        }
    });
    assert_eq!(
        churn_allocs, 0,
        "RecentFrameSpans must not allocate during steady-state churn"
    );
    assert_eq!(spans.len(), RECENT_FRAME_SPANS_CAP);

    spans.clear();
    assert_eq!(spans.len(), 0);
    assert!(spans.find_latest_by_track_and_frame(3, 355).is_none());
}

#[tokio::test]
async fn test_client_rx_wakeup_and_vvf1_stream_start_expiry_timeliness() {
    use crate::dgram_video::VideoStreamFrameHeader;

    let server_id = VibeIdentity::generate("rx-wakeup-host").unwrap();
    let client_id = VibeIdentity::generate("rx-wakeup-client").unwrap();
    let server = VibeQuicServer::bind(
        "127.0.0.1:0".parse().unwrap(),
        server_id.clone(),
        build_test_bootstrap(),
    )
    .unwrap();
    server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);

    let client =
        VibeQuicClient::connect_pinned(server.local_addr(), &client_id, server_id.ed25519_pubkey)
            .await
            .unwrap();
    let started = client
        .start_session(&StartSessionRequest {
            app_id: 1,
            width: 1920,
            height: 1080,
            fps_x100: 6_000,
            codec: CODEC_HEVC,
            enable_hdr10: false,
            target_max_bitrate_kbps: 40_000,
            min_floor_bitrate_kbps: 3_000,
            audio_channels: 2,
            request_virtual_display: false,
            virtual_display_as_secondary: false,
            adjust_physical_display: false,
            stretch_to_fit: false,
            mtu_payload_size: 1200,
            prefer_local_cursor_channel: false,
            client_media_catalog: Some(MediaCapabilityCatalog::default_desktop_host_catalog()),
            request_mic_uplink: false,
            enable_wire_observability: false,
            observability_sample_interval: 1,
            track_id: 0,
            host_dpi_scale_percent: 100,
            allow_single_session_relay: false,
            relay_max_bitrate_kbps: 10_000,
            ..Default::default()
        })
        .await
        .unwrap();

    assert!(started.accepted);

    // Part A: External reassembler mutation + rx_wakeup_notify during datagram silence
    // must wake the receive loop and emit repair feedback promptly.
    {
        let mut reasm = client.reassembler.lock().unwrap();
        let gate = reasm.track_gates.entry(0).or_default();
        gate.trigger_repair();
    }
    client.rx_wakeup_notify.notify_one();

    let mut got_wakeup_repair = false;
    let deadline = Instant::now() + Duration::from_millis(250);
    while Instant::now() < deadline {
        if !matches!(
            server.poll_abr_decision().recovery_action,
            LossRecoveryAction::None
        ) {
            got_wakeup_repair = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        got_wakeup_repair,
        "rx_wakeup_notify must refresh maybe_expiry and emit repair feedback during datagram silence"
    );

    // Part B: VVF1 uni-stream start must wake the loop (extending hold window) and stream abort
    // must wake the loop again so the held frame expires promptly instead of waiting for 80ms+.
    server
        .send_video_frame_packetized(
            0,
            0,
            VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_LTR_MARK | VIDEO_FLAG_END_OF_FRAME,
            true,
            None,
            0,
            None,
            &[],
            &[&[0x00, 0x00, 0x00, 0x01, 0x65]],
        )
        .unwrap();
    let frame0 = tokio::time::timeout(Duration::from_millis(250), async {
        loop {
            if let Some(frame) = client.pop_reassembled_video_frame() {
                break frame;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("initial keyframe did not arrive");
    assert_eq!((frame0.track_id, frame0.frame_id), (0, 0));
    assert!(
        client
            .video_stage(0, frame0.frame_id, crate::playback::DECODED, 1_000)
            .is_some()
    );
    server.state.latest_abr.write().unwrap().recovery_action = LossRecoveryAction::None;

    // Open a VVF1 uni-stream for frame 1 and send only its 24-byte header (stalled body).
    let peer = server.state.streaming_client().unwrap();
    let mut uni_send = peer.conn.open_uni().await.unwrap();
    let vvf1_hdr = VideoStreamFrameHeader {
        flags: VIDEO_FLAG_END_OF_FRAME,
        epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(u32::from(frame0.media_epoch_low4), 0, 0),
        track_id: 0,
        reserved: 0,
        frame_id: 1,
        payload_len: 1024,
        send_ts_us: 0,
    };
    let mut hdr_buf = [0u8; VideoStreamFrameHeader::WIRE_LEN];
    vvf1_hdr.write_into_slice(&mut hdr_buf);
    uni_send.write_all(&hdr_buf).await.unwrap();

    // Wait until client registers frame 1 in flights via notify_stream_frame_started.
    let flight_deadline = Instant::now() + Duration::from_millis(250);
    while Instant::now() < flight_deadline {
        let active = client
            .reassembler
            .lock()
            .unwrap()
            .track_gates
            .get(&0)
            .is_some_and(|g| !g.flights.is_empty());
        if active {
            break;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert!(
        client
            .reassembler
            .lock()
            .unwrap()
            .track_gates
            .get(&0)
            .is_some_and(|g| !g.flights.is_empty()),
        "VVF1 stream header should register an in-flight stream on the client reassembler"
    );

    // Send out-of-order P-frame 2 via datagram; it must be held while stream 1 is in flight.
    server
        .send_video_frame_packetized(
            0,
            2,
            VIDEO_FLAG_END_OF_FRAME,
            false,
            None,
            0,
            None,
            &[],
            &[&[0x41, 0x99]],
        )
        .unwrap();
    let hold_deadline = Instant::now() + Duration::from_millis(250);
    while Instant::now() < hold_deadline {
        if client.reassembler.lock().unwrap().held_reorder_count(0) == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert_eq!(client.reassembler.lock().unwrap().held_reorder_count(0), 1);

    // Wait 25ms (> 12ms base hold timeout, < 80ms in-flight uni-stream hold timeout):
    // frame 2 must remain held while stream 1 is active.
    tokio::time::sleep(Duration::from_millis(25)).await;
    assert_eq!(client.reassembler.lock().unwrap().held_reorder_count(0), 1);
    assert!(!client.reassembler.lock().unwrap().needs_ltr_repair(0));

    // Abort the stalled VVF1 stream: UniStreamInflightGuard::drop must call
    // notify_stream_frame_aborted + wakeup_notify.notify_one(), shortening the expiry
    // and triggering repair feedback promptly during datagram silence.
    let _ = uni_send.reset(quinn::VarInt::from_u32(1));
    drop(uni_send);

    let mut got_abort_repair = false;
    let abort_deadline = Instant::now() + Duration::from_millis(250);
    while Instant::now() < abort_deadline {
        if !matches!(
            server.poll_abr_decision().recovery_action,
            LossRecoveryAction::None
        ) {
            got_abort_repair = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        got_abort_repair,
        "aborting in-flight VVF1 stream must wake client_rx and trigger repair feedback promptly"
    );

    client.close();
    server.shutdown();
}

#[test]
#[ignore = "manual receive-loop microbenchmark"]
fn bench_video_rx_10000_shards_optimized() {
    use crate::client_rx::{RecentFrameSpans, record_frame_span};
    use std::sync::Mutex;

    const FRAMES: u32 = 1_000;
    const SHARDS_PER_FRAME: u8 = 10;
    const SHARD_PAYLOAD_LEN: usize = 1000;

    let mut wire_shards: Vec<Bytes> =
        Vec::with_capacity((FRAMES as usize) * (SHARDS_PER_FRAME as usize));
    let body = vec![0x5Au8; SHARD_PAYLOAD_LEN];
    for fid in 0..FRAMES {
        let flags = if fid == 0 {
            VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_END_OF_FRAME
        } else {
            VIDEO_FLAG_END_OF_FRAME
        };
        for sidx in 0..SHARDS_PER_FRAME {
            let mut stripe = Vec::with_capacity(4 + SHARD_PAYLOAD_LEN);
            if sidx == 0 {
                let total_len = (SHARDS_PER_FRAME as u32) * (SHARD_PAYLOAD_LEN as u32) - 4;
                stripe.extend_from_slice(&total_len.to_le_bytes());
                stripe.extend_from_slice(&body[..SHARD_PAYLOAD_LEN - 4]);
            } else {
                stripe.extend_from_slice(&body);
            }
            let hdr = VideoShardHeader {
                flags,
                epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(1, 0, 0),
                track_id: 0,
                tw_seq: fid * u32::from(SHARDS_PER_FRAME) + u32::from(sidx),
                send_ts_us: 0,
                frame_id: fid,
                shard_idx: sidx,
                data_shards: SHARDS_PER_FRAME,
                parity_shards: 0,
                reserved: 0,
            };
            wire_shards.push(hdr.encode_raw(&stripe));
        }
    }

    let reasm_shared = Mutex::new(VideoFrameReassembler::new());
    let spans_q = Mutex::new(RecentFrameSpans::new());
    let now = Instant::now();

    let mut reasm_locks: usize = 0;
    let mut completed_frames: usize = 0;
    let start = Instant::now();
    let (_, total_allocs) = test_alloc_counter::measure_allocs(|| {
        let mut _maybe_expiry = {
            reasm_locks += 1;
            reasm_shared.lock().unwrap().next_hold_expiry()
        };
        for (i, dgram) in wire_shards.into_iter().enumerate() {
            let recv_us = i as u64;
            if let Some((tid, fid)) = VideoShardHeader::peek_track_and_frame(&dgram) {
                record_frame_span(&spans_q, tid, fid, dgram[2] >> 4, recv_us, recv_us);
            }
            {
                reasm_locks += 1;
                let mut reasm = reasm_shared.lock().unwrap();
                let ready = reasm.push_wire_datagram_ordered_at(dgram, now);
                completed_frames += ready.len();
                _maybe_expiry = reasm.next_hold_expiry();
            }
        }
    });
    let elapsed = start.elapsed();

    let mut flush_reasm = VideoFrameReassembler::new();
    let (h0, s0) = (
        VideoShardHeader {
            flags: VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_END_OF_FRAME,
            epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(1, 0, 0),
            track_id: 0,
            tw_seq: 1,
            send_ts_us: 0,
            frame_id: 0,
            shard_idx: 0,
            data_shards: 1,
            parity_shards: 0,
            reserved: 0,
        },
        vec![1, 0, 0, 0, 0xAA],
    );
    assert_eq!(
        flush_reasm
            .push_decoded_shard_ordered_at(h0, &s0, now)
            .len(),
        1
    );
    let flush_start = Instant::now();
    let (_, flush_allocs) = test_alloc_counter::measure_allocs(|| {
        for _ in 0..9_000 {
            flush_reasm.flush_expired_holds_at(now);
        }
    });
    let flush_elapsed = flush_start.elapsed();

    eprintln!(
        "[OPTIMIZED_BENCH] shards=10000 frames={} reasm_locks={} total_allocs={} elapsed_us={} | flush_9000_allocs={} flush_9000_us={}",
        completed_frames,
        reasm_locks,
        total_allocs,
        elapsed.as_micros(),
        flush_allocs,
        flush_elapsed.as_micros(),
    );
    assert_eq!(completed_frames, FRAMES as usize);
    assert_eq!(reasm_locks, 10_001);
    assert_eq!(flush_allocs, 0);
}
