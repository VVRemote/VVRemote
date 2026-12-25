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
