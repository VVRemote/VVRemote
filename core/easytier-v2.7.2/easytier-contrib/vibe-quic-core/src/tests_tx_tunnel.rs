use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use quinn::{AsyncUdpSocket, udp::Transmit};

use crate::transport::{
    InProcessTunnelEndpoint, TransportLinkClass, TunnelTrafficClass, VibeHybridUdpSocket,
    encode_stateless_tunnel_ula,
};

#[derive(Default)]
struct Capture {
    segments: Mutex<Vec<(u32, u8, TunnelTrafficClass, usize, usize)>>,
    alias: Option<IpAddr>,
    lookups: AtomicUsize,
    subscriber: u64,
    closed: AtomicUsize,
}

impl InProcessTunnelEndpoint for Capture {
    fn local_peer_id(&self) -> u32 {
        1
    }
    fn try_send_datagram(&self, _: u32, _: u8, _: TunnelTrafficClass, _: Bytes) -> io::Result<()> {
        panic!("Quinn segments should be borrowed directly")
    }
    fn try_send_datagram_slice(
        &self,
        peer: u32,
        epoch: u8,
        class: TunnelTrafficClass,
        payload: &[u8],
    ) -> io::Result<()> {
        self.segments.lock().unwrap().push((
            peer,
            epoch,
            class,
            payload.as_ptr() as usize,
            payload.len(),
        ));
        Ok(())
    }
    fn poll_recv_datagram(&self, _: &mut Context<'_>) -> Poll<Option<(u32, u8, Bytes)>> {
        Poll::Pending
    }
    fn classify_peer_link(&self, _: u32) -> Option<(TransportLinkClass, Option<Duration>)> {
        None
    }
    fn reachable_peers(&self) -> Vec<u32> {
        vec![2]
    }
    fn resolve_virtual_ip(&self, ip: IpAddr) -> Option<u32> {
        self.lookups.fetch_add(1, Ordering::Relaxed);
        (ip == IpAddr::from([10, 17, 0, 2]) || self.alias == Some(ip)).then_some(2)
    }
    fn open_client_subscriber(&self) -> u64 {
        self.subscriber
    }
    fn bind_client_subscriber_peer(&self, id: u64, peer: u32) {
        assert_eq!((id, peer), (self.subscriber, 2));
    }
    fn close_client_subscriber(&self, id: u64) {
        assert_eq!(id, self.subscriber);
        self.closed.fetch_add(1, Ordering::Relaxed);
    }
    fn direct_only(&self) -> bool {
        true
    }
}

#[tokio::test]
async fn direct_route_tracks_tunnel_replacement_and_uses_one_lookup_per_rx_poll() {
    use std::future::poll_fn;
    use std::io::IoSliceMut;
    use std::task::Waker;
    use tokio::time::timeout;

    let receiver = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let dest = receiver.local_addr().unwrap();
    let initial = Arc::new(Capture {
        subscriber: 8,
        ..Default::default()
    });
    let socket = VibeHybridUdpSocket::bind_with_tunnel(
        "127.0.0.1:0".parse().unwrap(),
        2,
        Some(initial.clone()),
    )
    .unwrap();
    socket.set_client_canonical_remote(Some(dest));
    assert_eq!(socket.active_client_physical_peer(), Some(dest));
    let mut slot = [0; 1200];
    let mut meta = [quinn::udp::RecvMeta::default()];
    let mut cx = Context::from_waker(Waker::noop());
    initial.lookups.store(0, Ordering::Relaxed);
    for _ in 0..256 {
        assert!(
            socket
                .poll_recv(&mut cx, &mut [IoSliceMut::new(&mut slot)], &mut meta)
                .is_pending()
        );
    }
    assert_eq!(initial.lookups.load(Ordering::Relaxed), 256);

    let send = |destination, value: u8| {
        socket.try_send(&Transmit {
            destination,
            ecn: None,
            contents: &[value],
            segment_size: None,
            src_ip: None,
        })
    };
    let direct = async |value| {
        let mut poller = socket.clone().create_io_poller();
        loop {
            match send(dest, value) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    poll_fn(|cx| poller.as_mut().poll_writable(cx))
                        .await
                        .unwrap();
                }
                sent => break sent.unwrap(),
            }
        }
        let mut packet = [0; 16];
        assert_eq!(receiver.recv(&mut packet).await.unwrap(), 1);
        assert_eq!(packet[0], value);
    };
    timeout(Duration::from_secs(2), direct(1)).await.unwrap();
    assert!(initial.segments.lock().unwrap().is_empty());

    // A replacement route can claim the very same IP. Do not carry over
    // an earlier physical decision or reuse another tunnel's subscription.
    let overlay = Arc::new(Capture {
        alias: Some(dest.ip()),
        subscriber: 19,
        ..Default::default()
    });
    socket.attach_tunnel(Some(overlay.clone()));
    assert_eq!(initial.closed.load(Ordering::Relaxed), 1);
    assert!(socket.mesh_requires_direct());
    assert_eq!(socket.active_client_physical_peer(), None);
    send(dest, 2).unwrap();
    assert_eq!(overlay.segments.lock().unwrap().len(), 1);
    let reserved = "10.144.0.10:47999".parse().unwrap();
    assert_eq!(
        send(reserved, 3).unwrap_err().kind(),
        io::ErrorKind::AddrNotAvailable
    );
    socket.attach_tunnel(None);
    assert_eq!(overlay.closed.load(Ordering::Relaxed), 1);
    assert_eq!(socket.active_client_physical_peer(), Some(dest));
    assert_eq!(
        send(encode_stateless_tunnel_ula(2, 11), 4)
            .unwrap_err()
            .kind(),
        io::ErrorKind::AddrNotAvailable
    );
    timeout(Duration::from_secs(2), direct(5)).await.unwrap();
}

#[tokio::test]
async fn tunnel_borrows_quinn_segments_and_preserves_epoch_and_priority() {
    use TunnelTrafficClass::{LossyVideoBulk, RealtimeControlOrAudio};
    let tunnel = Arc::new(Capture::default());
    let socket = VibeHybridUdpSocket::bind_with_tunnel(
        "127.0.0.1:0".parse().unwrap(),
        1,
        Some(tunnel.clone()),
    )
    .unwrap();
    socket.set_tunnel_epoch(7);
    let ula = encode_stateless_tunnel_ula(2, 11);
    let virtual_ip: SocketAddr = "10.17.0.2:47999".parse().unwrap();
    let contents = [0x40; 11 * 1200 + 64];
    for (destination, client, epoch) in [(ula, false, 11), (virtual_ip, false, 7), (ula, true, 7)] {
        socket.set_client_canonical_remote(client.then_some(destination));
        socket
            .try_send(&Transmit {
                destination,
                ecn: None,
                contents: &contents,
                segment_size: Some(1200),
                src_ip: None,
            })
            .unwrap();
        let mut segments = tunnel.segments.lock().unwrap();
        assert_eq!(segments.len(), 12);
        for (i, chunk) in contents.chunks(1200).enumerate() {
            // New epochs prioritize the first 10 packets. The short tail and
            // all uplink segments retain their real-time priority.
            let class = if !client && i == 10 {
                LossyVideoBulk
            } else {
                RealtimeControlOrAudio
            };
            assert_eq!(
                segments[i],
                (2, epoch, class, chunk.as_ptr() as usize, chunk.len())
            );
        }
        segments.clear();
    }
}
