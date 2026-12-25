//! Round 4 Audit Specialized Unit Tests (Part A — `NET-R4-01/02`, `LTR-R4-01/02`, `PERF-R4-01`, `< 490` lines).

use std::collections::VecDeque;
use std::io::{self, IoSliceMut};
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};

use bytes::Bytes;
use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, SendDatagramError, UdpPoller};

use crate::gcc::{LossRecoveryAction, VibeGccController};
use crate::packetizer::{
    DatagramChannel, PacketizeFrameInput, REPAIR_QUIESCENT_WAKEUP_GAP,
    REPAIR_STEADY_STATE_COOLDOWN, VideoFrameReassembler, VideoPacketizer,
};
use crate::protocol::{
    TrackDecodeFeedbackBlock, TransportFeedbackPacket, VIDEO_FLAG_KEYFRAME, VIDEO_FLAG_LTR_MARK,
};
use crate::transport::VibeHybridUdpSocket;
use crate::transport_os_bundle::DualOsUdpBundle;

struct CountingWaker(AtomicUsize);
impl Wake for CountingWaker {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[derive(Debug)]
struct ScriptedPoller {
    polls: Arc<AtomicUsize>,
    mode: i32,
}

impl UdpPoller for ScriptedPoller {
    fn poll_writable(self: Pin<&mut Self>, _cx: &mut Context) -> Poll<io::Result<()>> {
        self.polls.fetch_add(1, Ordering::Relaxed);
        match self.mode {
            0 => Poll::Ready(Ok(())),
            1 => Poll::Pending,
            _ => Poll::Ready(Err(io::Error::from_raw_os_error(100))),
        }
    }
}

#[derive(Debug)]
struct ScriptedSocket {
    addr: SocketAddr,
    script: Mutex<VecDeque<Poll<io::Result<(usize, SocketAddr)>>>>,
    recv_calls: AtomicUsize,
    poller_polls: Arc<AtomicUsize>,
    poller_mode: i32,
}

impl AsyncUdpSocket for ScriptedSocket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Box::pin(ScriptedPoller {
            polls: self.poller_polls.clone(),
            mode: self.poller_mode,
        })
    }
    fn try_send(&self, _transmit: &Transmit) -> io::Result<()> {
        Ok(())
    }
    fn poll_recv(
        &self,
        _cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        self.recv_calls.fetch_add(1, Ordering::Relaxed);
        let next = self
            .script
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Poll::Pending);
        match next {
            Poll::Ready(Ok((len, src))) => {
                let n = len.min(bufs[0].len());
                bufs[0][..n].fill(0x5A);
                meta[0] = RecvMeta {
                    addr: src,
                    len: n,
                    stride: n,
                    ecn: None,
                    dst_ip: None,
                };
                Poll::Ready(Ok(1))
            }
            Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
            Poll::Pending => Poll::Pending,
        }
    }
    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.addr)
    }
}

pub(crate) struct CollapsingMtuChannel {
    pub advertised_mtu: AtomicUsize,
    pub hard_wire_limit: usize,
    pub wire: Mutex<Vec<Bytes>>,
}

impl DatagramChannel for CollapsingMtuChannel {
    fn max_datagram_size(&self) -> Option<usize> {
        Some(self.advertised_mtu.load(Ordering::Acquire))
    }
    fn send_datagram(&self, data: Bytes) -> Result<(), SendDatagramError> {
        if data.len() > self.hard_wire_limit {
            self.advertised_mtu
                .store(self.hard_wire_limit, Ordering::Release);
            return Err(SendDatagramError::TooLarge);
        }
        self.wire.lock().unwrap().push(data);
        Ok(())
    }
    fn send_uni_video_stream(
        &self,
        vvf1_frame: Bytes,
        _meta: crate::packetizer::UniVideoStreamMeta,
        _probe: Option<crate::observability::ObservabilityProbePacket>,
    ) -> Result<bool, String> {
        self.wire.lock().unwrap().push(vvf1_frame);
        Ok(true)
    }
}

#[test]
fn test_net_r4_01_02_active_socket_never_dead_10ms_backoff_self_heal_and_dual_poller_or() {
    crate::vibe_runtime().block_on(async {
        let sock = VibeHybridUdpSocket::bind_hybrid("127.0.0.1:0".parse().unwrap(), 2).unwrap();
        let mut raw = [0u8; 64];
        let mut meta = [RecvMeta::default()];
        let now = Instant::now();

        let v4_active = Arc::new(ScriptedSocket {
            addr: "127.0.0.1:46001".parse().unwrap(),
            script: Mutex::new(VecDeque::from([
                Poll::Ready(Err(io::Error::from_raw_os_error(100))),
                Poll::Ready(Err(io::Error::from_raw_os_error(99))),
                Poll::Ready(Err(io::Error::from_raw_os_error(19))),
                Poll::Ready(Err(io::Error::from_raw_os_error(100))),
                Poll::Ready(Ok((16, "127.0.0.1:9100".parse().unwrap()))),
            ])),
            recv_calls: AtomicUsize::new(0),
            poller_polls: Arc::new(AtomicUsize::new(0)),
            poller_mode: 2,
        });
        let v6_active = Arc::new(ScriptedSocket {
            addr: "[::1]:46001".parse().unwrap(),
            script: Mutex::new(VecDeque::from([Poll::Ready(Ok((
                20,
                "[::1]:9100".parse().unwrap(),
            )))])),
            recv_calls: AtomicUsize::new(0),
            poller_polls: Arc::new(AtomicUsize::new(0)),
            poller_mode: 0,
        });
        sock.install_bundle_for_test(
            DualOsUdpBundle::from_custom_sockets_for_test(
                Some((v4_active.clone(), v4_active.addr)),
                Some((v6_active.clone(), v6_active.addr)),
                v4_active.addr,
                now,
            ),
            now,
        );

        let cw = Arc::new(CountingWaker(AtomicUsize::new(0)));
        let waker = Waker::from(cw.clone());
        let mut cx = Context::from_waker(&waker);

        {
            let mut bufs = [IoSliceMut::new(&mut raw)];
            assert!(matches!(
                sock.poll_recv(&mut cx, &mut bufs, &mut meta),
                Poll::Ready(Ok(1))
            ));
        }
        assert_eq!(meta[0].len, 20);
        assert_eq!(v4_active.recv_calls.load(Ordering::Relaxed), 4);
        assert_eq!(sock.active_bundle_dead_flags(), (false, false));
        assert_eq!(sock.active_bundle_backoff_flags(), (true, false));

        {
            let mut bufs = [IoSliceMut::new(&mut raw)];
            assert!(matches!(
                sock.poll_recv(&mut cx, &mut bufs, &mut meta),
                Poll::Pending
            ));
        }
        // NET-R5-02: During active 10ms backoff window, `v4_in_backoff` skips redundant `recvmsg`!
        assert_eq!(v4_active.recv_calls.load(Ordering::Relaxed), 4);
        assert_eq!(sock.active_bundle_dead_flags(), (false, false));
        tokio::time::sleep(Duration::from_millis(16)).await;
        assert!(cw.0.load(Ordering::Relaxed) >= 1);

        {
            let mut bufs = [IoSliceMut::new(&mut raw)];
            assert!(matches!(
                sock.poll_recv(&mut cx, &mut bufs, &mut meta),
                Poll::Ready(Ok(1))
            ));
        }
        assert_eq!(meta[0].len, 16);
        assert_eq!(v4_active.recv_calls.load(Ordering::Relaxed), 5);
        assert_eq!(sock.active_bundle_backoff_flags(), (false, false));
        assert_eq!(sock.active_bundle_dead_flags(), (false, false));

        let hist_v4 = Arc::new(ScriptedSocket {
            addr: "127.0.0.1:46002".parse().unwrap(),
            script: Mutex::new(VecDeque::from([Poll::Ready(Err(
                io::Error::from_raw_os_error(100),
            ))])),
            recv_calls: AtomicUsize::new(0),
            poller_polls: Arc::new(AtomicUsize::new(0)),
            poller_mode: 2,
        });
        let hist_v6 = Arc::new(ScriptedSocket {
            addr: "[::1]:46002".parse().unwrap(),
            script: Mutex::new(VecDeque::from([Poll::Ready(Ok((
                24,
                "[::1]:9200".parse().unwrap(),
            )))])),
            recv_calls: AtomicUsize::new(0),
            poller_polls: Arc::new(AtomicUsize::new(0)),
            poller_mode: 0,
        });
        sock.install_bundle_for_test(
            DualOsUdpBundle::from_custom_sockets_for_test(
                Some((hist_v4.clone(), hist_v4.addr)),
                Some((hist_v6.clone(), hist_v6.addr)),
                hist_v4.addr,
                now,
            ),
            now,
        );
        let idle_v4: SocketAddr = "127.0.0.1:46003".parse().unwrap();
        let idle_v6: SocketAddr = "[::1]:46003".parse().unwrap();
        sock.install_bundle_for_test(
            DualOsUdpBundle::from_custom_sockets_for_test(
                Some((
                    Arc::new(ScriptedSocket {
                        addr: idle_v4,
                        script: Mutex::new(VecDeque::new()),
                        recv_calls: AtomicUsize::new(0),
                        poller_polls: Arc::new(AtomicUsize::new(0)),
                        poller_mode: 2,
                    }),
                    idle_v4,
                )),
                Some((
                    Arc::new(ScriptedSocket {
                        addr: idle_v6,
                        script: Mutex::new(VecDeque::new()),
                        recv_calls: AtomicUsize::new(0),
                        poller_polls: Arc::new(AtomicUsize::new(0)),
                        poller_mode: 0,
                    }),
                    idle_v6,
                )),
                idle_v4,
                now,
            ),
            now,
        );
        {
            let mut bufs = [IoSliceMut::new(&mut raw)];
            assert!(matches!(
                sock.poll_recv(&mut cx, &mut bufs, &mut meta),
                Poll::Ready(Ok(1))
            ));
        }
        assert_eq!(meta[0].len, 24);
        assert_eq!(sock.historical_bundle_dead_flags(0), Some((true, false)));

        for (m4, m6, expect_kind) in [
            (2, 0, "ok"),
            (0, 2, "ok"),
            (2, 1, "pending"),
            (1, 1, "pending"),
            (2, 2, "err"),
        ] {
            let p4 = Arc::new(AtomicUsize::new(0));
            let p6 = Arc::new(AtomicUsize::new(0));
            let a4: SocketAddr = "127.0.0.1:46010".parse().unwrap();
            let a6: SocketAddr = "[::1]:46010".parse().unwrap();
            sock.install_bundle_for_test(
                DualOsUdpBundle::from_custom_sockets_for_test(
                    Some((
                        Arc::new(ScriptedSocket {
                            addr: a4,
                            script: Mutex::new(VecDeque::new()),
                            recv_calls: AtomicUsize::new(0),
                            poller_polls: p4.clone(),
                            poller_mode: m4,
                        }),
                        a4,
                    )),
                    Some((
                        Arc::new(ScriptedSocket {
                            addr: a6,
                            script: Mutex::new(VecDeque::new()),
                            recv_calls: AtomicUsize::new(0),
                            poller_polls: p6.clone(),
                            poller_mode: m6,
                        }),
                        a6,
                    )),
                    a4,
                    now,
                ),
                now,
            );
            let mut poller = sock.clone().create_io_poller();
            let res = poller.as_mut().poll_writable(&mut cx);
            assert_eq!(p4.load(Ordering::Relaxed), 1);
            assert_eq!(p6.load(Ordering::Relaxed), 1);
            match expect_kind {
                "ok" => assert!(matches!(res, Poll::Ready(Ok(())))),
                "pending" => assert!(matches!(res, Poll::Pending)),
                _ => assert!(matches!(res, Poll::Ready(Err(_)))),
            }
        }
    });
}

#[test]
fn test_ltr_r4_01_02_perf_r4_01_dedup64_keyframe_reanchor_strict_slot_auth_revoke_and_pacing() {
    let ch = CollapsingMtuChannel {
        advertised_mtu: AtomicUsize::new(1200),
        hard_wire_limit: 1200,
        wire: Mutex::new(Vec::new()),
    };
    let tw = crate::packetizer::MediaSequence::new(1);
    let t0 = Instant::now();
    let mut reasm = VideoFrameReassembler::new();
    reasm.set_auto_confirm_ltr(false);

    let emit_one = |fid: u32, flags: u8, slot: u8| -> Vec<Bytes> {
        VideoPacketizer::send_frame(
            &ch,
            &tw,
            || 1_000,
            &PacketizeFrameInput {
                track_id: 0,
                media_epoch: 3,
                frame_id: fid,
                base_flags: flags,
                mark_slot: slot,
                ref_slot: 0,
                fec_pct: 0,
                min_parity_shards: 0,
                sideband_tlvs: &[],
                raw_slices: &[&[0x33; 48]],
                host_timing_probe: None,
            },
        )
        .unwrap();
        ch.wire.lock().unwrap().drain(..).collect()
    };

    for d in emit_one(500, VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_LTR_MARK, 0) {
        assert_eq!(reasm.push_wire_datagram_ordered_at(d, t0).len(), 1);
    }
    for d in emit_one(501, VIDEO_FLAG_LTR_MARK, 0) {
        assert_eq!(reasm.push_wire_datagram_ordered_at(d, t0).len(), 1);
    }
    assert!(!reasm.confirm_ltr_decoded(0, 0, 500));
    assert!(reasm.confirm_ltr_decoded(0, 0, 501));

    for d in emit_one(501, VIDEO_FLAG_KEYFRAME, 0) {
        assert!(reasm.push_wire_datagram_ordered_at(d, t0).is_empty());
    }
    for d in emit_one(496, VIDEO_FLAG_KEYFRAME, 0) {
        assert!(reasm.push_wire_datagram_ordered_at(d, t0).is_empty());
    }
    for d in emit_one(439, 0, 0) {
        assert!(reasm.push_wire_datagram_ordered_at(d, t0).is_empty());
    }
    for d in emit_one(1, 0, 0) {
        assert!(reasm.push_wire_datagram_ordered_at(d, t0).is_empty());
    }
    for d in emit_one(1, VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_LTR_MARK, 0) {
        let out = reasm.push_wire_datagram_ordered_at(d, t0);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].frame_id, 1);
    }
    assert_eq!(reasm.expected_decode_frame_id(0), Some(2));

    let mut gcc = VibeGccController::new(30_000, 3_000, 6_000, 5);
    assert_eq!(gcc.ltr_tracker.record_server_ltr_emitted(10), 0);
    assert_eq!(gcc.ltr_tracker.record_server_ltr_emitted(20), 1);
    let mk_auth_fb = |seq: u32, has_ltr: bool, slot: u8, fid: u32| TransportFeedbackPacket {
        feedback_seq: seq,
        track_id: 0,
        ltr_control_byte: TransportFeedbackPacket::pack_ltr_control_v12_auth(
            true, true, has_ltr, slot,
        ),
        last_acked_ltr_frame_id: fid,
        last_decoded_frame_id: 20,
        extra_track_blocks: vec![
            TrackDecodeFeedbackBlock {
                track_id: 0,
                ..Default::default()
            },
            TrackDecodeFeedbackBlock {
                track_id: 2,
                ltr_control_byte: TransportFeedbackPacket::pack_ltr_control_v12_auth(
                    false, true, true, 1,
                ),
                last_acked_ltr_frame_id: 99,
                last_decoded_frame_id: 99,
                avg_decode_time_us: 400,
            },
        ],
        ..Default::default()
    };
    let dec1 = gcc.on_transport_feedback(&mk_auth_fb(1, true, 1, 20), Some(2_000));
    assert!(matches!(
        dec1.recovery_action,
        LossRecoveryAction::EncodeLtrRepairPFrame {
            ltr_slot: 1,
            ltr_frame_id: 20,
            ..
        }
    ));
    let decoded_fb = TransportFeedbackPacket::decode(mk_auth_fb(2, true, 0, 10).encode()).unwrap();
    assert_eq!(decoded_fb.track_blocks().len(), 2);
    let dec2 = gcc.on_transport_feedback(&decoded_fb, Some(2_000));
    assert!(matches!(
        dec2.recovery_action,
        LossRecoveryAction::EncodeLtrRepairPFrame {
            ltr_slot: 0,
            ltr_frame_id: 10,
            ..
        }
    ));
    let _ = gcc.on_transport_feedback(&mk_auth_fb(1, true, 1, 20), Some(2_000));
    assert_eq!(gcc.ltr_tracker.acked_slot(), Some((0, 10)));
    let dec3 = gcc.on_transport_feedback(&mk_auth_fb(3, false, 0, 0), Some(2_000));
    assert_eq!(gcc.ltr_tracker.acked_slot(), None);
    assert_eq!(dec3.recovery_action, LossRecoveryAction::ColdStartIdrFallback);

    let mut next_fid = 3u32;
    for d in emit_one(next_fid, 0, 0) {
        assert!(reasm.push_wire_datagram_ordered_at(d, t0).is_empty());
    }
    let mut cur_t = t0 + Duration::from_millis(5);
    reasm.flush_expired_holds_at(cur_t);
    let fb0 = reasm.take_repair_feedback_packet_at(10, cur_t).unwrap();
    assert!(fb0.is_authoritative_ltr_state() && !fb0.has_acked_ltr());
    for &ms in &[20u64, 20, 20, 40, 80, 160, 320, 320] {
        if ms > 160 {
            let mid_t = cur_t + Duration::from_millis(160);
            next_fid += 1;
            for d in emit_one(next_fid, 0, 0) {
                let _ = reasm.push_wire_datagram_ordered_at(d, mid_t);
            }
        }
        cur_t += Duration::from_millis(ms);
        next_fid += 1;
        for d in emit_one(next_fid, 0, 0) {
            let _ = reasm.push_wire_datagram_ordered_at(d, cur_t);
        }
        assert!(reasm.take_repair_feedback_packet_at(11, cur_t).is_some());
    }
    for step in 1..=19u64 {
        let t_step = cur_t + Duration::from_millis(step * 16);
        next_fid += 1;
        for d in emit_one(next_fid, 0, 0) {
            let _ = reasm.push_wire_datagram_ordered_at(d, t_step);
        }
        assert!(reasm.take_repair_feedback_packet_at(50, t_step).is_none());
    }
    let t_steady = cur_t + REPAIR_STEADY_STATE_COOLDOWN;
    next_fid += 1;
    for d in emit_one(next_fid, 0, 0) {
        let _ = reasm.push_wire_datagram_ordered_at(d, t_steady);
    }
    assert!(reasm.take_repair_feedback_packet_at(51, t_steady).is_some());

    let t_wake = t_steady + REPAIR_QUIESCENT_WAKEUP_GAP + Duration::from_millis(10);
    next_fid += 1;
    for d in emit_one(next_fid, 0, 0) {
        let _ = reasm.push_wire_datagram_ordered_at(d, t_wake);
    }
    assert!(reasm.take_repair_feedback_packet_at(52, t_wake).is_some());
}
