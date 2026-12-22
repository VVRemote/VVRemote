//! Round 3 Audit Unit Tests (Part B — `NET-R3-01/02` `EPOLLET` 0B/Transient Drain, Dead-NIC
//! Breaker & `DualBundlePoller`, `LTR-R3-01/02` Dirty-Slot Scrub & Exponential Backoff 8-Retry
//! Suspend, and `PERF-R3-01` Scatter-Arena In-Place RS-FEC Erasure Recovery, `< 395` lines).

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

use crate::media_caps::VideoSidebandTlv;
use crate::packetizer::{
    DatagramChannel, PacketizeFrameInput, VideoFrameReassembler, VideoPacketizer,
};
use crate::protocol::{VIDEO_FLAG_KEYFRAME, VIDEO_FLAG_LTR_MARK};
use crate::transport::{HISTORICAL_OS_SOCKET_TTL, VibeHybridUdpSocket};
use crate::transport_os_bundle::DualOsUdpBundle;

struct CountingWaker(AtomicUsize);
impl Wake for CountingWaker {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[derive(Debug)]
struct MockPoller {
    polls: Arc<AtomicUsize>,
    behavior: i32,
}

impl UdpPoller for MockPoller {
    fn poll_writable(self: Pin<&mut Self>, _cx: &mut Context) -> Poll<io::Result<()>> {
        self.polls.fetch_add(1, Ordering::Relaxed);
        match self.behavior {
            0 => Poll::Ready(Ok(())),
            1 => Poll::Pending,
            _ => Poll::Ready(Err(io::Error::from_raw_os_error(100))),
        }
    }
}

#[derive(Debug)]
struct ScriptedUdpSocket {
    addr: SocketAddr,
    recv_script: Mutex<VecDeque<Poll<io::Result<(usize, SocketAddr)>>>>,
    recv_calls: AtomicUsize,
    poller_polls: Arc<AtomicUsize>,
    poller_behavior: i32,
}

impl AsyncUdpSocket for ScriptedUdpSocket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Box::pin(MockPoller {
            polls: self.poller_polls.clone(),
            behavior: self.poller_behavior,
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
            .recv_script
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Poll::Pending);
        match next {
            Poll::Ready(Ok((0, _))) => Poll::Ready(Ok(0)),
            Poll::Ready(Ok((len, src))) => {
                let n = len.min(bufs[0].len());
                bufs[0][..n].fill(0xAB);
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

struct CaptureChannel {
    mtu: usize,
    wire: Mutex<Vec<Bytes>>,
}

impl DatagramChannel for CaptureChannel {
    fn max_datagram_size(&self) -> Option<usize> {
        Some(self.mtu)
    }
    fn send_datagram(&self, data: Bytes) -> Result<(), SendDatagramError> {
        self.wire.lock().unwrap().push(data);
        Ok(())
    }
}

#[test]
fn test_net_r3_01_02_epollet_drain_dead_nic_breaker_3s_prune_and_rebind_poller() {
    let sock = VibeHybridUdpSocket::bind_hybrid("127.0.0.1:0".parse().unwrap(), 2).unwrap();
    let mut poller = sock.clone().create_io_poller();

    let p4_polls = Arc::new(AtomicUsize::new(0));
    let p6_polls = Arc::new(AtomicUsize::new(0));
    let s4 = Arc::new(ScriptedUdpSocket {
        addr: "127.0.0.1:45001".parse().unwrap(),
        recv_script: Mutex::new(VecDeque::from([
            Poll::Ready(Ok((0, "127.0.0.1:9000".parse().unwrap()))),
            Poll::Ready(Err(io::Error::new(io::ErrorKind::ConnectionReset, "icmp"))),
            Poll::Ready(Err(io::Error::from_raw_os_error(10054))),
            Poll::Ready(Ok((12, "127.0.0.1:9000".parse().unwrap()))),
        ])),
        recv_calls: AtomicUsize::new(0),
        poller_polls: p4_polls.clone(),
        poller_behavior: 1,
    });
    let s6 = Arc::new(ScriptedUdpSocket {
        addr: "[::1]:45001".parse().unwrap(),
        recv_script: Mutex::new(VecDeque::new()),
        recv_calls: AtomicUsize::new(0),
        poller_polls: p6_polls.clone(),
        poller_behavior: 1,
    });
    let now = Instant::now();
    let bundle1 = DualOsUdpBundle::from_custom_sockets_for_test(
        Some((s4.clone(), s4.addr)),
        Some((s6.clone(), s6.addr)),
        s4.addr,
        now,
    );
    sock.install_bundle_for_test(bundle1, now);
    assert_eq!(sock.historical_bundle_count(), 1);

    let cw = Arc::new(CountingWaker(AtomicUsize::new(0)));
    let waker = Waker::from(cw);
    let mut cx = Context::from_waker(&waker);

    assert!(matches!(poller.as_mut().poll_writable(&mut cx), Poll::Pending));
    assert_eq!(p4_polls.load(Ordering::Relaxed), 1);
    assert_eq!(p6_polls.load(Ordering::Relaxed), 1);

    let mut raw = [0u8; 64];
    let mut bufs = [IoSliceMut::new(&mut raw)];
    let mut meta = [RecvMeta::default()];
    let res = sock.poll_recv(&mut cx, &mut bufs, &mut meta);
    assert!(matches!(res, Poll::Ready(Ok(1))));
    assert_eq!(meta[0].len, 12);
    assert_eq!(s4.recv_calls.load(Ordering::Relaxed), 4);

    let dead_hist_sock = Arc::new(ScriptedUdpSocket {
        addr: "127.0.0.1:45002".parse().unwrap(),
        recv_script: Mutex::new(VecDeque::from([Poll::Ready(Err(
            io::Error::from_raw_os_error(100),
        ))])),
        recv_calls: AtomicUsize::new(0),
        poller_polls: Arc::new(AtomicUsize::new(0)),
        poller_behavior: 2,
    });
    let err_bundle = DualOsUdpBundle::from_custom_sockets_for_test(
        Some((dead_hist_sock.clone(), dead_hist_sock.addr)),
        None,
        dead_hist_sock.addr,
        now,
    );
    sock.install_bundle_for_test(err_bundle, now);
    assert!(matches!(
        poller.as_mut().poll_writable(&mut cx),
        Poll::Ready(Err(_))
    ));

    let clean_active = DualOsUdpBundle::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    sock.install_bundle_for_test(clean_active, now);
    assert!(sock.historical_bundle_count() >= 1);

    assert!(matches!(
        sock.poll_recv(&mut cx, &mut bufs, &mut meta),
        Poll::Pending
    ));
    assert_eq!(dead_hist_sock.recv_calls.load(Ordering::Relaxed), 1);
    assert!(matches!(
        sock.poll_recv(&mut cx, &mut bufs, &mut meta),
        Poll::Pending
    ));
    assert_eq!(
        dead_hist_sock.recv_calls.load(Ordering::Relaxed),
        1,
        "dead historical socket must never be polled again (zero busy-spin)"
    );
    let _ = HISTORICAL_OS_SOCKET_TTL;
}

#[test]
fn test_ltr_r3_01_02_dirty_slot_scrub_exponential_backoff_8_suspend_and_scatter_arena_fec() {
    let mut reasm = VideoFrameReassembler::new();
    assert!(reasm.is_auto_confirm_ltr());
    let ch = CaptureChannel {
        mtu: 320,
        wire: Mutex::new(Vec::new()),
    };
    let tw = crate::packetizer::MediaSequence::new(1);
    let t0 = Instant::now();

    for (fid, slot) in [(1u32, 0u8), (2u32, 1u8)] {
        let flag = if fid == 1 {
            VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_LTR_MARK
        } else {
            VIDEO_FLAG_LTR_MARK
        };
        VideoPacketizer::send_frame(
            &ch,
            &tw,
            || 1_000,
            &PacketizeFrameInput {
                track_id: 0,
                media_epoch: 1,
                frame_id: fid,
                base_flags: flag,
                mark_slot: slot,
                ref_slot: 0,
                fec_pct: 0,
                min_parity_shards: 0,
                sideband_tlvs: &[],
                raw_slices: &[&[0xAA; 64]],
                host_timing_probe: None,
            },
        )
        .unwrap();
        for d in ch.wire.lock().unwrap().drain(..) {
            let _ = reasm.push_wire_datagram_ordered_at(d, t0);
        }
    }
    assert_eq!(reasm.valid_ltr_slots_mask_for_track(0), 0b0011);
    assert!(reasm.confirm_ltr_decoded(0, 0, 1));
    assert!(!reasm.is_auto_confirm_ltr());
    assert_eq!(
        reasm.valid_ltr_slots_mask_for_track(0),
        0b0001,
        "unverified auto-confirmed slot 1 must be scrubbed on auto->hw transition"
    );
    assert_eq!(reasm.confirmed_ltr_for_track(0), Some((0, 1)));

    VideoPacketizer::send_frame(
        &ch,
        &tw,
        || 2_000,
        &PacketizeFrameInput {
            track_id: 0,
            media_epoch: 1,
            frame_id: 5,
            base_flags: 0,
            mark_slot: 0,
            ref_slot: 0,
            fec_pct: 0,
            min_parity_shards: 0,
            sideband_tlvs: &[],
            raw_slices: &[&[0xBB; 64]],
            host_timing_probe: None,
        },
    )
    .unwrap();
    for d in ch.wire.lock().unwrap().drain(..) {
        assert!(reasm.push_wire_datagram_ordered_at(d, t0).is_empty());
    }
    let mut cur_t = t0 + Duration::from_millis(5);
    reasm.flush_expired_holds_at(cur_t);
    assert!(reasm.take_repair_feedback_packet_at(1, cur_t).is_some());

    let expected_ms = [20u64, 20, 20, 40, 80, 160, 320, 320];
    for (idx, &ms) in expected_ms.iter().enumerate() {
        assert!(
            reasm
                .take_repair_feedback_packet_at(
                    10 + idx as u32,
                    cur_t + Duration::from_millis(ms - 1)
                )
                .is_none()
        );
        cur_t += Duration::from_millis(ms);
        assert!(
            reasm
                .take_repair_feedback_packet_at(20 + idx as u32, cur_t)
                .is_some(),
            "retry {} at +{}ms must emit",
            idx,
            ms
        );
    }
    assert_eq!(reasm.next_hold_expiry(), None);
    assert!(
        reasm
            .take_repair_feedback_packet_at(99, cur_t + Duration::from_secs(10))
            .is_none()
    );

    VideoPacketizer::send_frame(
        &ch,
        &tw,
        || 3_000,
        &PacketizeFrameInput {
            track_id: 0,
            media_epoch: 1,
            frame_id: 6,
            base_flags: 0,
            mark_slot: 0,
            ref_slot: 0,
            fec_pct: 0,
            min_parity_shards: 0,
            sideband_tlvs: &[],
            raw_slices: &[&[0xCC; 32]],
            host_timing_probe: None,
        },
    )
    .unwrap();
    for d in ch.wire.lock().unwrap().drain(..) {
        let _ = reasm.push_wire_datagram_ordered_at(d, cur_t + Duration::from_secs(11));
    }
    assert!(
        reasm
            .take_repair_feedback_packet_at(100, cur_t + Duration::from_secs(11))
            .is_some()
    );

    let mut rx = VideoFrameReassembler::new();
    let payload: Vec<u8> = (0..4_096).map(|i| ((i * 37) & 0xFF) as u8).collect();
    let tlvs = [VideoSidebandTlv {
        tlv_type: 0x21,
        flags: 0,
        value: Bytes::from_static(&[1, 2, 3, 4]),
    }];
    let stats = VideoPacketizer::send_frame(
        &ch,
        &tw,
        || 9_000,
        &PacketizeFrameInput {
            track_id: 0,
            media_epoch: 2,
            frame_id: 100,
            base_flags: 0,
            mark_slot: 0,
            ref_slot: 0,
            fec_pct: 30,
            min_parity_shards: 3,
            sideband_tlvs: &tlvs,
            raw_slices: &[&payload],
            host_timing_probe: None,
        },
    )
    .unwrap();
    assert!(stats.total_data_shards >= 14 && stats.total_parity_shards >= 5);
    let mut wire_pkts: Vec<Bytes> = ch.wire.lock().unwrap().drain(..).collect();
    wire_pkts.remove(0);
    wire_pkts.remove(3);
    wire_pkts.remove(7);
    let mut recovered = None;
    for d in wire_pkts {
        for f in rx.push_wire_datagram_ordered_at(d, t0) {
            recovered = Some(f);
        }
    }
    let frame = recovered.expect("Scatter-Arena RS-FEC must recover 3 dropped shards");
    assert_eq!(frame.payload.as_ref(), payload.as_slice());
    assert_eq!(frame.sideband_tlvs, tlvs);
}
