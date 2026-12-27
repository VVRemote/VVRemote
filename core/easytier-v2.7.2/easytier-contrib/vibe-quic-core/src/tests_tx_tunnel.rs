use std::io;
use std::net::{IpAddr, SocketAddr};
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
        (ip == IpAddr::from([10, 17, 0, 2])).then_some(2)
    }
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
