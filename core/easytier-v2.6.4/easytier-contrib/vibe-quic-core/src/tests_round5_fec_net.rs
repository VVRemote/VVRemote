//! Round 5 (5/5) Final Deep Audit Unit Tests (Part B — `NET-R5-01/02`, `FEC-R5-01`, `LTR-R5-02`, `< 360` lines).

use std::io::{self, IoSliceMut};
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::time::Instant;

use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, UdpPoller};

use crate::packetizer::VideoFrameReassembler;
use crate::protocol::{
    VIDEO_FLAG_END_OF_FRAME, VIDEO_FLAG_KEYFRAME, VIDEO_FLAG_PARITY_SHARD, VideoShardHeader,
};
use crate::transport::{BLOCKED_TX_IPV4, BLOCKED_TX_IPV6, BLOCKED_TX_NONE, VibeHybridUdpSocket};
use crate::transport_os_bundle::DualOsUdpBundle;

struct NoopWaker;
impl Wake for NoopWaker {
    fn wake(self: Arc<Self>) {}
}

#[derive(Debug)]
struct DynamicPoller {
    mode: Arc<AtomicI32>,
    polls: Arc<AtomicUsize>,
}

impl UdpPoller for DynamicPoller {
    fn poll_writable(self: Pin<&mut Self>, _cx: &mut Context) -> Poll<io::Result<()>> {
        self.polls.fetch_add(1, Ordering::Relaxed);
        match self.mode.load(Ordering::Acquire) {
            0 => Poll::Ready(Ok(())),
            1 => Poll::Pending,
            _ => Poll::Ready(Err(io::Error::from_raw_os_error(100))),
        }
    }
}

#[derive(Debug)]
struct TxBlockableSocket {
    addr: SocketAddr,
    would_block_tx: AtomicI32,
    poller_mode: Arc<AtomicI32>,
    poller_polls: Arc<AtomicUsize>,
}

impl AsyncUdpSocket for TxBlockableSocket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Box::pin(DynamicPoller {
            mode: self.poller_mode.clone(),
            polls: self.poller_polls.clone(),
        })
    }
    fn try_send(&self, _transmit: &Transmit) -> io::Result<()> {
        if self.would_block_tx.load(Ordering::Acquire) != 0 {
            Err(io::Error::new(io::ErrorKind::WouldBlock, "tx full"))
        } else {
            Ok(())
        }
    }
    fn poll_recv(
        &self,
        _cx: &mut Context,
        _bufs: &mut [IoSliceMut<'_>],
        _meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        Poll::Pending
    }
    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.addr)
    }
}

#[test]
fn test_net_r5_01_blocked_tx_family_no_false_writable_spin_and_fallback() {
    crate::vibe_runtime().block_on(async {
        let sock = VibeHybridUdpSocket::bind_hybrid("127.0.0.1:0".parse().unwrap(), 2).unwrap();
        let m4 = Arc::new(AtomicI32::new(0));
        let m6 = Arc::new(AtomicI32::new(1));
        let p4 = Arc::new(AtomicUsize::new(0));
        let p6 = Arc::new(AtomicUsize::new(0));
        let s4 = Arc::new(TxBlockableSocket {
            addr: "127.0.0.1:47001".parse().unwrap(),
            would_block_tx: AtomicI32::new(0),
            poller_mode: m4.clone(),
            poller_polls: p4.clone(),
        });
        let s6 = Arc::new(TxBlockableSocket {
            addr: "[::1]:47001".parse().unwrap(),
            would_block_tx: AtomicI32::new(1),
            poller_mode: m6.clone(),
            poller_polls: p6.clone(),
        });
        let now = Instant::now();
        sock.install_bundle_for_test(
            DualOsUdpBundle::from_custom_sockets_for_test(
                Some((s4.clone(), s4.addr)),
                Some((s6.clone(), s6.addr)),
                s4.addr,
                now,
            ),
            now,
        );
        let waker = Waker::from(Arc::new(NoopWaker));
        let mut cx = Context::from_waker(&waker);
        let mut poller = sock.clone().create_io_poller();

        let err = sock
            .try_send(&Transmit {
                destination: "[2001:db8::9]:9000".parse().unwrap(),
                ecn: None,
                contents: &[0x11; 32],
                segment_size: None,
                src_ip: None,
            })
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::WouldBlock);
        assert_eq!(sock.active_blocked_tx_family(), BLOCKED_TX_IPV6);

        assert!(matches!(poller.as_mut().poll_writable(&mut cx), Poll::Pending));
        m6.store(0, Ordering::Release);
        assert!(matches!(
            poller.as_mut().poll_writable(&mut cx),
            Poll::Ready(Ok(()))
        ));
        assert_eq!(sock.active_blocked_tx_family(), BLOCKED_TX_NONE);

        s4.would_block_tx.store(1, Ordering::Release);
        m4.store(1, Ordering::Release);
        m6.store(0, Ordering::Release);
        assert_eq!(
            sock.try_send(&Transmit {
                destination: "198.51.100.9:9000".parse().unwrap(),
                ecn: None,
                contents: &[0x22; 32],
                segment_size: None,
                src_ip: None,
            })
            .unwrap_err()
            .kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(sock.active_blocked_tx_family(), BLOCKED_TX_IPV4);
        assert!(matches!(poller.as_mut().poll_writable(&mut cx), Poll::Pending));
        m4.store(2, Ordering::Release);
        assert!(matches!(
            poller.as_mut().poll_writable(&mut cx),
            Poll::Ready(Ok(()))
        ));
        assert_eq!(sock.active_blocked_tx_family(), BLOCKED_TX_NONE);
    });
}

#[test]
fn test_ltr_r5_02_bounded_64frame_dedup_and_early_soft_reset_keyframe_reanchor() {
    let t0 = Instant::now();
    let mut reasm_early = VideoFrameReassembler::new();
    let mk_small = |fid: u32, flags: u8| -> VideoShardHeader {
        VideoShardHeader {
            flags: flags | VIDEO_FLAG_END_OF_FRAME,
            epoch_and_ltr: VideoShardHeader::pack_epoch_ltr(1, 0, 0),
            track_id: 0,
            tw_seq: fid,
            send_ts_us: 500,
            frame_id: fid,
            shard_idx: 0,
            data_shards: 1,
            parity_shards: 0,
            reserved: 0,
        }
    };
    let small_env = [4u8, 0, 0, 0, 1, 2, 3, 4];
    for fid in 1..=20u32 {
        let fl = if fid == 1 { VIDEO_FLAG_KEYFRAME } else { 0 };
        assert_eq!(
            reasm_early
                .push_decoded_shard_ordered_at(mk_small(fid, fl), &small_env, t0)
                .len(),
            1
        );
    }
    assert_eq!(reasm_early.expected_decode_frame_id(0), Some(21));
    assert!(
        reasm_early
            .push_decoded_shard_ordered_at(
                mk_small(5, VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_PARITY_SHARD),
                &small_env,
                t0,
            )
            .is_empty()
    );
    assert!(
        reasm_early
            .push_decoded_shard_ordered_at(mk_small(18, VIDEO_FLAG_KEYFRAME), &small_env, t0)
            .is_empty()
    );
    let reanchored = reasm_early.push_decoded_shard_ordered_at(
        mk_small(1, VIDEO_FLAG_KEYFRAME),
        &small_env,
        t0,
    );
    assert_eq!(reanchored.len(), 1);
    assert_eq!(reasm_early.expected_decode_frame_id(0), Some(2));
}
