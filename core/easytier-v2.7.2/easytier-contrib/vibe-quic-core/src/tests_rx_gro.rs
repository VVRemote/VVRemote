//! Verify the receive buffer contract between Quinn and VV Remote's socket.
use std::io::{self, IoSliceMut};
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::time::Instant;

use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, UdpPoller};

use crate::transport::VibeHybridUdpSocket;
use crate::transport_os_bundle::DualOsUdpBundle;

#[derive(Debug)]
struct CoalescingRx {
    addr: SocketAddr,
    segments: usize,
    stride: usize,
}

impl AsyncUdpSocket for CoalescingRx {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        unreachable!()
    }

    fn try_send(&self, _: &Transmit<'_>) -> io::Result<()> {
        unreachable!()
    }

    fn max_receive_segments(&self) -> usize {
        self.segments
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.addr)
    }

    fn poll_recv(
        &self,
        _: &mut Context<'_>,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        if self.segments == 1 {
            return Poll::Pending;
        }
        // Model recvmsg: anything beyond the supplied iovec is lost.
        let len = (self.segments * self.stride).min(bufs[0].len());
        for (i, chunk) in bufs[0][..len].chunks_mut(self.stride).enumerate() {
            chunk.fill(0x40 + i as u8);
        }
        meta[0] = RecvMeta {
            len,
            stride: self.stride,
            addr: self.addr,
            ..Default::default()
        };
        Poll::Ready(Ok(1))
    }
}

#[test]
fn gro_receive_keeps_all_datagrams_on_either_ip_family() {
    for (v4, v6, stride) in [(16, 1, 1184), (1, 16, 1380), (64, 1, 960)] {
        let sock = VibeHybridUdpSocket::bind_hybrid("127.0.0.1:0".parse().unwrap(), 2).unwrap();
        let addr4 = "127.0.0.1:45501".parse().unwrap();
        let addr6 = "[::1]:45502".parse().unwrap();
        let a = Arc::new(CoalescingRx {
            addr: addr4,
            segments: v4,
            stride,
        });
        let b = Arc::new(CoalescingRx {
            addr: addr6,
            segments: v6,
            stride,
        });
        let now = Instant::now();
        let bundle = DualOsUdpBundle::from_custom_sockets_for_test(
            Some((a, addr4)),
            Some((b, addr6)),
            addr4,
            now,
        );
        sock.install_bundle_for_test(bundle, now);
        // Quinn allocates this once for each receive slot at endpoint creation.
        let mut slot = vec![0; 1452 * sock.max_receive_segments()];
        let mut meta = [RecvMeta::default()];
        let mut cx = Context::from_waker(Waker::noop());
        let polled = sock.poll_recv(&mut cx, &mut [IoSliceMut::new(&mut slot)], &mut meta);
        assert!(matches!(polled, Poll::Ready(Ok(1))));
        assert_eq!(meta[0].len, v4.max(v6) * stride);
        assert_eq!(meta[0].stride, stride);
        for (i, packet) in slot[..meta[0].len].chunks(meta[0].stride).enumerate() {
            assert!(packet.iter().all(|&b| b == 0x40 + i as u8));
        }
    }
}

#[derive(Debug)]
struct CustomGroBatchRx {
    addr: SocketAddr,
    payload: Vec<u8>,
    stride: usize,
    sent: std::sync::Mutex<Vec<Vec<u8>>>,
}

impl AsyncUdpSocket for CustomGroBatchRx {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        unreachable!()
    }

    fn try_send(&self, tx: &Transmit<'_>) -> io::Result<()> {
        self.sent.lock().unwrap().push(tx.contents.to_vec());
        Ok(())
    }

    fn max_receive_segments(&self) -> usize {
        8
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.addr)
    }

    fn poll_recv(
        &self,
        _: &mut Context<'_>,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        let len = self.payload.len().min(bufs[0].len());
        bufs[0][..len].copy_from_slice(&self.payload[..len]);
        meta[0] = RecvMeta {
            len,
            stride: self.stride,
            addr: self.addr,
            ..Default::default()
        };
        Poll::Ready(Ok(1))
    }
}

#[test]
fn gro_receive_demuxes_coalesced_stun_without_dropping_or_corrupting_quic_segments() {
    let mut stun_req = [0u8; crate::net_policy::VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
    let stun_len = crate::stun_mux::encode_vsp_zero_amp_stun_request_stack(
        &[0x11; 12],
        crate::stun_mux::PrflxProbePayload {
            punch_token: 0,
            role: 0,
            flags: 1,
            wave_seq: 0,
        },
        &mut stun_req,
    );
    assert_eq!(stun_len, 76);

    // Case 1: [1200B QUIC (0x41), 1200B QUIC (0x42), 76B VSP VP01 STUN] with stride = 1200.
    let addr4: SocketAddr = "127.0.0.1:45511".parse().unwrap();
    let mut batch1 = vec![0x41u8; 1200];
    batch1.extend_from_slice(&[0x42u8; 1200]);
    batch1.extend_from_slice(&stun_req[..stun_len]);
    let rx1 = Arc::new(CustomGroBatchRx {
        addr: addr4,
        payload: batch1,
        stride: 1200,
        sent: Default::default(),
    });
    let sock1 = VibeHybridUdpSocket::bind_hybrid("127.0.0.1:0".parse().unwrap(), 2).unwrap();
    let now = Instant::now();
    sock1.install_bundle_for_test(
        DualOsUdpBundle::from_custom_sockets_for_test(Some((rx1.clone(), addr4)), None, addr4, now),
        now,
    );
    let mut slot = vec![0u8; 1452 * 8];
    let mut meta = [RecvMeta::default()];
    let mut cx = Context::from_waker(Waker::noop());
    assert!(matches!(
        sock1.poll_recv(&mut cx, &mut [IoSliceMut::new(&mut slot)], &mut meta),
        Poll::Ready(Ok(1))
    ));
    assert_eq!(meta[0].len, 2400);
    assert_eq!(meta[0].stride, 1200);
    assert!(slot[..1200].iter().all(|&b| b == 0x41));
    assert!(slot[1200..2400].iter().all(|&b| b == 0x42));
    assert_eq!(
        rx1.sent.lock().unwrap().len(),
        1,
        "trailing coalesced VP01 STUN must be answered"
    );

    // Case 2: [76B VSP VP01 STUN, 76B QUIC (0x55)] with stride = 76.
    let mut batch2 = stun_req[..stun_len].to_vec();
    batch2.extend_from_slice(&[0x55u8; 76]);
    let rx2 = Arc::new(CustomGroBatchRx {
        addr: addr4,
        payload: batch2,
        stride: 76,
        sent: Default::default(),
    });
    let sock2 = VibeHybridUdpSocket::bind_hybrid("127.0.0.1:0".parse().unwrap(), 2).unwrap();
    sock2.install_bundle_for_test(
        DualOsUdpBundle::from_custom_sockets_for_test(Some((rx2.clone(), addr4)), None, addr4, now),
        now,
    );
    assert!(matches!(
        sock2.poll_recv(&mut cx, &mut [IoSliceMut::new(&mut slot)], &mut meta),
        Poll::Ready(Ok(1))
    ));
    assert_eq!(meta[0].len, 76);
    assert_eq!(meta[0].stride, 76);
    assert!(
        slot[..76].iter().all(|&b| b == 0x55),
        "trailing QUIC datagram must not be dropped"
    );
    assert_eq!(rx2.sent.lock().unwrap().len(), 1);

    // Case 3: Bare 20B scanner STUN without VP01 is still demuxed cleanly without answering (0.0x amp).
    let mut bare_stun = [0u8; 48];
    let bare_len =
        crate::stun_mux::encode_stun_binding_request_stack(&[0x22; 12], None, &mut bare_stun);
    assert_eq!(bare_len, 20);
    let mut batch3 = bare_stun[..bare_len].to_vec();
    batch3.extend_from_slice(&[0x66u8; 20]);
    let rx3 = Arc::new(CustomGroBatchRx {
        addr: addr4,
        payload: batch3,
        stride: 20,
        sent: Default::default(),
    });
    let sock3 = VibeHybridUdpSocket::bind_hybrid("127.0.0.1:0".parse().unwrap(), 2).unwrap();
    sock3.install_bundle_for_test(
        DualOsUdpBundle::from_custom_sockets_for_test(Some((rx3.clone(), addr4)), None, addr4, now),
        now,
    );
    assert!(matches!(
        sock3.poll_recv(&mut cx, &mut [IoSliceMut::new(&mut slot)], &mut meta),
        Poll::Ready(Ok(1))
    ));
    assert_eq!(meta[0].len, 20);
    assert_eq!(meta[0].stride, 20);
    assert!(slot[..20].iter().all(|&b| b == 0x66));
    assert_eq!(
        rx3.sent.lock().unwrap().len(),
        0,
        "bare 20B scanner STUN must remain silent"
    );
}
