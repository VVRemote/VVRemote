//! A SOCKS5 UDP association for one pinned QUIC peer (RFC 1928, sections 6 and 7).
//! The proxy sees the destination address and encrypted datagrams, never a QUIC key.
use std::io::{self, IoSliceMut};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, UdpPoller};
use tokio::io::{AsyncReadExt, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpStream, UdpSocket};

use crate::transport_ula::unmap_v4_socket_addr;

const MAX_PACKET: usize = 2048;
const ASSOC_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Debug)]
struct Association {
    channel: TcpStream,
    socket: UdpSocket,
}

fn invalid(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

fn header(peer: SocketAddr) -> Vec<u8> {
    let mut buf = vec![0, 0, 0]; // RSV, FRAG. UDP fragmentation is not supported.
    match peer.ip() {
        IpAddr::V4(ip) => {
            buf.push(1);
            buf.extend_from_slice(&ip.octets());
        }
        IpAddr::V6(ip) => {
            buf.push(4);
            buf.extend_from_slice(&ip.octets());
        }
    }
    buf.extend_from_slice(&peer.port().to_be_bytes());
    buf
}

impl Association {
    async fn open(proxy: SocketAddr) -> io::Result<Self> {
        tokio::time::timeout(ASSOC_TIMEOUT, Self::negotiate(proxy))
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "SOCKS5 UDP 代理协商超时"))?
    }

    async fn negotiate(proxy: SocketAddr) -> io::Result<Self> {
        let mut channel = TcpStream::connect(proxy).await?;
        channel.set_nodelay(true)?;
        channel.write_all(&[5, 1, 0]).await?;
        let mut method = [0u8; 2];
        channel.read_exact(&mut method).await?;
        if method != [5, 0] {
            return Err(invalid("请使用支持免认证 UDP 转发的 SOCKS5 代理"));
        }
        // The relay observes the NAT-mapped UDP address itself. A client cannot
        // assume the local socket address is the source visible at the proxy.
        let mut request = header(SocketAddr::new(
            if proxy.is_ipv6() {
                Ipv6Addr::UNSPECIFIED.into()
            } else {
                Ipv4Addr::UNSPECIFIED.into()
            },
            0,
        ));
        request[..3].copy_from_slice(&[5, 3, 0]);
        channel.write_all(&request).await?;
        let mut prefix = [0u8; 4];
        channel.read_exact(&mut prefix).await?;
        if prefix[..3] != [5, 0, 0] {
            return Err(invalid(
                "SOCKS5 服务器拒绝 UDP ASSOCIATE，请检查 UDP 转发设置",
            ));
        }
        let ip: IpAddr = match prefix[3] {
            1 => IpAddr::V4(Ipv4Addr::from(channel.read_u32().await?)),
            4 => IpAddr::V6(Ipv6Addr::from(channel.read_u128().await?)),
            3 => {
                let len = channel.read_u8().await? as usize;
                let mut name = vec![0; len];
                channel.read_exact(&mut name).await?;
                let host =
                    std::str::from_utf8(&name).map_err(|_| invalid("无效的 UDP 中继地址"))?;
                tokio::net::lookup_host((host, 0))
                    .await?
                    .find(|addr| addr.is_ipv4() == proxy.is_ipv4())
                    .ok_or_else(|| invalid("无法解析 UDP 中继地址"))?
                    .ip()
            }
            _ => return Err(invalid("SOCKS5 服务器返回的地址类型无效")),
        };
        let port = channel.read_u16().await?;
        let relay = SocketAddr::new(if ip.is_unspecified() { proxy.ip() } else { ip }, port);
        if port == 0
            || relay.ip().is_multicast()
            || relay.ip() == Ipv4Addr::BROADCAST
            || (relay.ip().is_loopback() && !proxy.ip().is_loopback())
            || crate::net_policy::VspSyntheticFirewallPolicy::is_os_forbidden_synthetic_ip(
                relay.ip(),
            )
        {
            return Err(invalid("SOCKS5 服务器返回的 UDP 中继地址不可用"));
        }
        let socket = UdpSocket::bind(if relay.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        })
        .await?;
        // Accept responses only from the negotiated endpoint.
        socket.connect(relay).await?;
        Ok(Self { channel, socket })
    }
}

pub(crate) async fn check(proxy: SocketAddr) -> io::Result<()> {
    Association::open(proxy).await.map(drop)
}

#[derive(Debug)]
pub(crate) struct Socks5Udp {
    association: Association,
    peer: SocketAddr,
    prefix: Vec<u8>,
}

impl Socks5Udp {
    pub(crate) async fn connect(proxy: SocketAddr, peer: SocketAddr) -> io::Result<Arc<Self>> {
        let peer = unmap_v4_socket_addr(peer);
        Ok(Arc::new(Self {
            association: Association::open(proxy).await?,
            peer,
            prefix: header(peer),
        }))
    }
}

#[derive(Debug)]
struct Writable(Arc<Socks5Udp>);

impl UdpPoller for Writable {
    fn poll_writable(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.0.association.socket.poll_send_ready(cx)
    }
}

impl AsyncUdpSocket for Socks5Udp {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Box::pin(Writable(self))
    }

    fn try_send(&self, tx: &Transmit<'_>) -> io::Result<()> {
        if unmap_v4_socket_addr(tx.destination) != self.peer {
            return Err(invalid("SOCKS5 关联的目标发生变化，请重新连接"));
        }
        let offset = self.prefix.len();
        let length = offset + tx.contents.len();
        if length > MAX_PACKET || tx.segment_size.is_some_and(|n| n < tx.contents.len()) {
            return Err(invalid("SOCKS5 UDP 数据包超长"));
        }
        let mut bytes = [0u8; MAX_PACKET];
        bytes[..offset].copy_from_slice(&self.prefix);
        bytes[offset..length].copy_from_slice(tx.contents);
        self.association
            .socket
            .try_send(&bytes[..length])
            .map(|_| ())
    }

    fn poll_recv(
        &self,
        cx: &mut Context<'_>,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        let (Some(out), Some(info)) = (bufs.first_mut(), meta.first_mut()) else {
            return Poll::Ready(Ok(0));
        };
        // The association ends with its TCP control connection. Never retry a
        // failed proxy via an unrequested direct connection.
        if self
            .association
            .channel
            .poll_peek(cx, &mut ReadBuf::new(&mut [0u8; 1]))
            .is_ready()
        {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "SOCKS5 会话已结束",
            )));
        }
        let mut packet = [0u8; MAX_PACKET];
        for _ in 0..16 {
            let mut read = ReadBuf::new(&mut packet);
            ready!(self.association.socket.poll_recv(cx, &mut read))?;
            // Check RSV, FRAG, address family, remote IP and port together.
            let Some(payload) = read.filled().strip_prefix(self.prefix.as_slice()) else {
                continue;
            };
            let len = payload.len();
            if len == 0 || len > out.len() {
                continue;
            }
            out[..len].copy_from_slice(payload);
            *info = RecvMeta {
                addr: self.peer,
                len,
                stride: len,
                ecn: None,
                dst_ip: None,
            };
            return Poll::Ready(Ok(1));
        }
        cx.waker().wake_by_ref();
        Poll::Pending
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        let addr = self.association.socket.local_addr()?;
        if addr.is_ipv4() == self.peer.is_ipv4() {
            Ok(addr)
        } else {
            // QUIC runs in the target's address family. The outer association
            // may use IPv4 even when the target is IPv6 (or vice versa).
            let ip = if self.peer.is_ipv4() {
                Ipv4Addr::UNSPECIFIED.into()
            } else {
                Ipv6Addr::UNSPECIFIED.into()
            };
            Ok(SocketAddr::new(ip, addr.port()))
        }
    }

    fn may_fragment(&self) -> bool {
        true
    }
}
