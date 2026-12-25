//! UDP Tunnel Framing, STUN/Hole-Punch Codec & NIC-Flap-Resilient I/O Loops (`< 440` lines).
//!
//! ## Transport & DPLPMTUD Resilience Invariants
//! - **Non-Fatal `DF=1` `EMSGSIZE` Handling (`forward_from_ring_to_udp`)**: Oversized `DF=1` datagrams
//!   (such as inner QUIC DPLPMTUD probes exceeding the outer physical link MTU after EasyTier's UDP/PeerManager
//!   headers are prepended) are dropped locally on `EMSGSIZE` (`WSAEMSGSIZE 10040`) without closing the
//!   underlying `PeerConn`, allowing `quinn` to detect probe loss and step down cleanly.
//! - **Transient ICMP & NIC Flap Survival (`udp_recv_from_socket_forward_task`)**: Ignores per-datagram
//!   ICMP unreachable/reset errors immediately and applies a bounded `20 ms × 250 = 5 s` backoff window on
//!   interface-transition errors (`ENETDOWN`, `ENONET`, `EADDRNOTAVAIL`, `ENODEV`) during mobile handovers.

use std::{
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6},
    sync::Arc,
    time::Duration,
};

use anyhow::Context;
use bytes::{BufMut, BytesMut};
use futures::StreamExt;
use rand::{Rng, SeedableRng};
use tokio::net::UdpSocket;
use tracing::instrument;
use zerocopy::{AsBytes, FromBytes};

use super::configure_udp_socket_df;
use crate::tunnel::{
    TunnelError,
    common::reserve_buf,
    packet_def::{
        UDP_TUNNEL_HEADER_SIZE, UDPTunnelHeader, UdpPacketType, V4HolePunchPacket,
        V6HolePunchPacket, ZCPacket, ZCPacketType,
    },
    ring::RingStream,
};

/// Bounded `20ms` sleep interval when UDP `recv_buf_from` encounters transient NIC/address flap
/// errors (`ENETDOWN`, `ENONET`, `EADDRNOTAVAIL`, `ENODEV`, `WSAENETDOWN`, `WSAEADDRNOTAVAIL`).
pub const UDP_TRANSIENT_NIC_BACKOFF: Duration = Duration::from_millis(20);
/// Maximum consecutive `20ms` transient NIC recv retries (`250 * 20ms = 5s`) before surfacing error.
pub const MAX_TRANSIENT_NIC_RECV_RETRIES: usize = 250;

fn new_udp_packet<F>(f: F, udp_body: Option<&[u8]>) -> ZCPacket
where
    F: FnOnce(&mut UDPTunnelHeader),
{
    let mut buf = BytesMut::new();
    buf.resize(
        UDP_TUNNEL_HEADER_SIZE + udp_body.as_ref().map(|v| v.len()).unwrap_or(0),
        0,
    );
    buf[UDP_TUNNEL_HEADER_SIZE..].copy_from_slice(udp_body.unwrap());

    let mut ret = ZCPacket::new_from_buf(buf, ZCPacketType::UDP);
    let header = ret.mut_udp_tunnel_header().unwrap();
    f(header);
    ret
}

pub(super) fn new_syn_packet(conn_id: u32, magic: u64) -> ZCPacket {
    new_udp_packet(
        |header| {
            header.msg_type = UdpPacketType::Syn as u8;
            header.conn_id.set(conn_id);
            header.len.set(8);
        },
        Some(&magic.to_le_bytes()),
    )
}

pub(super) fn new_sack_packet(conn_id: u32, magic: u64) -> ZCPacket {
    new_udp_packet(
        |header| {
            header.msg_type = UdpPacketType::Sack as u8;
            header.conn_id.set(conn_id);
            header.len.set(8);
        },
        Some(&magic.to_le_bytes()),
    )
}

pub fn new_hole_punch_packet(tid: u32, buf_len: u16) -> ZCPacket {
    let mut rng = rand::rngs::StdRng::from_entropy();
    let mut buf = vec![0u8; buf_len as usize];
    rng.fill(&mut buf[..]);
    new_udp_packet(
        |header| {
            header.msg_type = UdpPacketType::HolePunch as u8;
            header.conn_id.set(tid);
            header.len.set(buf_len);
        },
        Some(&buf),
    )
}

pub fn new_v6_hole_punch_packet(dst: &SocketAddrV6) -> ZCPacket {
    let mut body = V6HolePunchPacket::default();
    body.dst_ipv6.copy_from_slice(&dst.ip().octets());
    body.dst_port.set(dst.port());
    new_udp_packet(
        |header| {
            header.msg_type = UdpPacketType::V6HolePunch as u8;
            header.conn_id.set(dst.port() as u32);
            header
                .len
                .set(std::mem::size_of::<V6HolePunchPacket>() as u16);
        },
        Some(body.as_bytes()),
    )
}

pub fn new_v4_hole_punch_packet(dst: &SocketAddrV4) -> ZCPacket {
    let mut body = V4HolePunchPacket::default();
    body.dst_ipv4.copy_from_slice(&dst.ip().octets());
    body.dst_port.set(dst.port());
    new_udp_packet(
        |header| {
            header.msg_type = UdpPacketType::V4HolePunch as u8;
            header.conn_id.set(dst.port() as u32);
            header
                .len
                .set(std::mem::size_of::<V4HolePunchPacket>() as u16);
        },
        Some(body.as_bytes()),
    )
}

pub(super) fn extract_dst_addr_from_v4_hole_punch_packet(buf: &[u8]) -> Option<SocketAddrV4> {
    let body = V4HolePunchPacket::ref_from_prefix(buf)?;
    let ip = Ipv4Addr::from(body.dst_ipv4);
    Some(SocketAddrV4::new(ip, body.dst_port.get()))
}

pub(super) fn extrace_dst_addr_from_hole_punch_packet(buf: &[u8]) -> Option<SocketAddrV6> {
    let body = V6HolePunchPacket::ref_from_prefix(buf)?;
    let ip = Ipv6Addr::from(body.dst_ipv6);
    Some(SocketAddrV6::new(ip, body.dst_port.get(), 0, 0))
}

pub(super) fn is_stun_packet(b: &[u8]) -> bool {
    b[4..8] == [0x21, 0x12, 0xA4, 0x42] && b[0] & 0xC0 == 0
}

pub async fn send_v6_hole_punch_packet(
    listener_port: u16,
    dst_addr: SocketAddrV6,
) -> Result<(), TunnelError> {
    let local_socket = UdpSocket::bind("[::1]:0").await?;
    configure_udp_socket_df(&local_socket);
    let udp_packet = new_v6_hole_punch_packet(&dst_addr);
    let remote_addr = format!("[::1]:{}", listener_port)
        .parse::<SocketAddr>()
        .unwrap();
    local_socket
        .send_to(&udp_packet.into_bytes(), remote_addr)
        .await?;
    Ok(())
}

pub async fn send_v4_hole_punch_packet(
    listener_port: u16,
    dst_addr: SocketAddrV4,
) -> Result<(), TunnelError> {
    let local_socket = UdpSocket::bind("127.0.0.1:0").await?;
    configure_udp_socket_df(&local_socket);
    let udp_packet = new_v4_hole_punch_packet(&dst_addr);
    let remote_addr = format!("127.0.0.1:{}", listener_port)
        .parse::<SocketAddr>()
        .unwrap();
    local_socket
        .send_to(&udp_packet.into_bytes(), remote_addr)
        .await?;
    Ok(())
}

pub(super) async fn respond_stun_packet(
    socket: Arc<UdpSocket>,
    addr: SocketAddr,
    req_buf: Vec<u8>,
) -> Result<(), anyhow::Error> {
    use crate::common::stun_codec_ext::*;
    use bytecodec::{DecodeExt as _, EncodeExt as _};
    use stun_codec::{
        Message, MessageClass, MessageDecoder, MessageEncoder,
        rfc5389::{attributes::XorMappedAddress, methods::BINDING},
    };

    let mut decoder = MessageDecoder::<Attribute>::new();
    let req_msg = decoder
        .decode_from_bytes(&req_buf)
        .map_err(|e| anyhow::anyhow!("stun decode error: {:?}", e))?
        .map_err(|e| anyhow::anyhow!("stun decode broken message error: {:?}", e))?;

    let tid = req_msg.transaction_id();
    if tid.as_bytes()[0..4] != [0xde, 0xad, 0xbe, 0xef] {
        anyhow::bail!("stun req tid not from easytier");
    }

    let mut resp_msg = Message::<Attribute>::new(
        MessageClass::SuccessResponse,
        BINDING,
        u32_to_tid(tid_to_u32(&tid)),
    );
    resp_msg.add_attribute(Attribute::XorMappedAddress(XorMappedAddress::new(addr)));

    let mut encoder = MessageEncoder::new();
    let rsp_buf = encoder
        .encode_into_bytes(resp_msg)
        .map_err(|e| anyhow::anyhow!("stun encode error: {:?}", e))?;

    let change_req = req_msg
        .get_attribute::<ChangeRequest>()
        .map(|r| r.ip() || r.port())
        .unwrap_or(false);

    if !change_req {
        socket
            .send_to(&rsp_buf, addr)
            .await
            .with_context(|| "send stun response error")?;
    } else {
        let socket = if addr.is_ipv4() {
            UdpSocket::bind("0.0.0.0:0").await?
        } else {
            UdpSocket::bind("[::]:0").await?
        };
        configure_udp_socket_df(&socket);
        socket.send_to(&rsp_buf, addr).await?;
    }

    tracing::debug!(?addr, ?req_msg, ?change_req, "udp respond stun packet done");
    Ok(())
}

pub(super) fn get_zcpacket_from_buf(
    buf: BytesMut,
    allow_stun: bool,
) -> Result<ZCPacket, TunnelError> {
    let dg_size = buf.len();
    if dg_size < UDP_TUNNEL_HEADER_SIZE {
        return Err(TunnelError::InvalidPacket(format!(
            "udp packet size too small: {:?}, packet: {:?}",
            dg_size, buf
        )));
    }

    if allow_stun && is_stun_packet(&buf[..UDP_TUNNEL_HEADER_SIZE]) {
        return Ok(ZCPacket::new_from_buf(buf, ZCPacketType::UDP));
    }

    let zc_packet = ZCPacket::new_from_buf(buf, ZCPacketType::UDP);
    let header = zc_packet.udp_tunnel_header().unwrap();
    let payload_len = header.len.get() as usize;
    if payload_len != dg_size - UDP_TUNNEL_HEADER_SIZE {
        return Err(TunnelError::InvalidPacket(format!(
            "udp packet payload len not match: header len: {:?}, real len: {:?}",
            payload_len, dg_size
        )));
    }

    Ok(zc_packet)
}

#[instrument]
pub(super) async fn forward_from_ring_to_udp(
    mut ring_recv: RingStream,
    socket: &Arc<UdpSocket>,
    addr: &SocketAddr,
    conn_id: u32,
) -> Option<TunnelError> {
    tracing::debug!("udp forward from ring to udp");
    loop {
        let buf = ring_recv.next().await?;
        let packet = match buf {
            Ok(v) => v,
            Err(e) => return Some(e),
        };

        let mut packet = packet.convert_type(ZCPacketType::UDP);
        let udp_payload_len = packet.udp_payload().len();
        if udp_payload_len > u16::MAX as usize {
            tracing::trace!(
                ?addr,
                conn_id,
                udp_payload_len,
                "udp dropping datagram exceeding u16 payload limit without closing PeerConn"
            );
            continue;
        }
        let header = packet.mut_udp_tunnel_header().unwrap();
        header.conn_id.set(conn_id);
        header.len.set(udp_payload_len as u16);
        header.msg_type = UdpPacketType::Data as u8;

        let buf = packet.into_bytes();
        tracing::trace!(?udp_payload_len, ?buf, "udp forward from ring to udp");
        match socket.send_to(&buf, addr).await {
            Ok(0) => return None,
            Ok(_) => {}
            Err(err) if is_datagram_emsgsize(&err) => {
                tracing::trace!(
                    ?addr,
                    conn_id,
                    frame_len = buf.len(),
                    ?err,
                    "udp dropping oversized DF=1 datagram on EMSGSIZE without tearing down PeerConn"
                );
                continue;
            }
            Err(err) => return Some(TunnelError::IOError(err)),
        }
    }
}

pub(super) async fn udp_recv_from_socket_forward_task(
    socket: &UdpSocket,
    buf: &mut BytesMut,
    allow_stun: bool,
) -> Result<(ZCPacket, SocketAddr), TunnelError> {
    let mut consecutive_nic_errs = 0usize;
    loop {
        // EasyTier #3049. One reader owns the tail. The extra byte exposes
        // truncation even on platforms that silently truncate a datagram.
        const LIMIT: usize = 8 * 1024;
        reserve_buf(buf, LIMIT + 1, 2 * (LIMIT + 1));
        let (dg_size, addr) = match socket.recv_buf_from(&mut buf.limit(LIMIT + 1)).await {
            Ok((size, _)) if size > LIMIT => {
                buf.clear();
                continue;
            }
            Ok(v) => v,
            Err(e) if is_transient_udp_recv_error(&e) => {
                tracing::trace!(?e, "ignoring transient ICMP/datagram error on UDP recv loop");
                buf.clear();
                continue;
            }
            Err(e) if is_transient_nic_udp_recv_error(&e) => {
                buf.clear();
                consecutive_nic_errs += 1;
                if consecutive_nic_errs > MAX_TRANSIENT_NIC_RECV_RETRIES {
                    tracing::error!(
                        ?e,
                        consecutive_nic_errs,
                        "udp recv exceeded transient NIC flap retry budget"
                    );
                    return Err(e.into());
                }
                tracing::debug!(
                    ?e,
                    consecutive_nic_errs,
                    "transient NIC/address error on UDP recv loop; backing off 20ms"
                );
                tokio::time::sleep(UDP_TRANSIENT_NIC_BACKOFF).await;
                continue;
            }
            Err(e) => {
                tracing::error!(?e, "udp recv from socket error");
                return Err(e.into());
            }
        };
        consecutive_nic_errs = 0;
        tracing::trace!(?addr, dg_size, "udp recv packet");

        let zc_packet = match get_zcpacket_from_buf(buf.split(), allow_stun) {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(?e, "udp get zc packet from buf error");
                continue;
            }
        };

        return Ok((zc_packet, addr));
    }
}

pub fn is_transient_udp_recv_error(err: &std::io::Error) -> bool {
    use std::io::ErrorKind;
    if matches!(
        err.kind(),
        ErrorKind::ConnectionReset
            | ErrorKind::ConnectionRefused
            | ErrorKind::WouldBlock
            | ErrorKind::Interrupted
    ) {
        return true;
    }
    match err.raw_os_error() {
        Some(10040 | 10051 | 10052 | 10054 | 10061 | 10065) => true,
        #[cfg(unix)]
        Some(code)
            if code == nix::libc::ECONNREFUSED
                || code == nix::libc::ECONNRESET
                || code == nix::libc::EHOSTUNREACH
                || code == nix::libc::ENETUNREACH
                || code == nix::libc::EMSGSIZE
                || code == nix::libc::EAGAIN
                || code == nix::libc::EINTR =>
        {
            true
        }
        _ => false,
    }
}

/// Classifies transient NIC/interface-flap UDP errors (`ENETDOWN`, `ENONET`, `EADDRNOTAVAIL`,
/// `ENODEV`, `WSAEADDRNOTAVAIL 10049`, `WSAENETDOWN 10050`) eligible for bounded `20ms` backoff.
pub fn is_transient_nic_udp_recv_error(err: &std::io::Error) -> bool {
    if matches!(err.kind(), std::io::ErrorKind::AddrNotAvailable) {
        return true;
    }
    match err.raw_os_error() {
        Some(10049 | 10050) => true,
        #[cfg(unix)]
        Some(code)
            if code == nix::libc::ENETDOWN
                || code == nix::libc::EADDRNOTAVAIL
                || code == nix::libc::ENODEV =>
        {
            true
        }
        #[cfg(any(target_os = "linux", target_os = "android"))]
        Some(code) if code == nix::libc::ENONET => true,
        _ => false,
    }
}

fn is_datagram_emsgsize(err: &std::io::Error) -> bool {
    #[cfg(unix)]
    if err.raw_os_error() == Some(nix::libc::EMSGSIZE) {
        return true;
    }
    #[cfg(windows)]
    if err.raw_os_error() == Some(10040) {
        return true;
    }
    false
}
