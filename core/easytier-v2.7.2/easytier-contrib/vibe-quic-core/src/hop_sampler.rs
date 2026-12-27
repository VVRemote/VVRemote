//! Best effort, one IP hop sample per debug interval on the actual UDP socket.
//! Peek never advances the receive queue. Missing metadata is unknown, not zero.
use std::net::{SocketAddr, UdpSocket};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct HopSampler {
    sockets: [Option<UdpSocket>; 2],
    pending: AtomicBool,
    state: Mutex<State>,
}
#[derive(Default)]
struct State {
    request: Option<(SocketAddr, Instant)>,
    latest: Option<(SocketAddr, Instant, u32)>,
}

impl HopSampler {
    pub fn attach(&mut self, sock: &UdpSocket, addr: SocketAddr) {
        self.sockets[addr.is_ipv6() as usize] = sock.try_clone().ok();
    }

    pub fn sample(&self, peer: SocketAddr) -> (Option<u32>, Option<u32>) {
        let peer = SocketAddr::new(peer.ip().to_canonical(), peer.port());
        let Some(sock) = &self.sockets[peer.is_ipv6() as usize] else {
            return (None, None);
        };
        let s = socket2::SockRef::from(sock);
        let outgoing = if peer.is_ipv6() {
            s.unicast_hops_v6()
        } else {
            s.ttl_v4()
        }
        .ok()
        .filter(|n| (1..=255).contains(n));
        let mut state = self.state.lock().unwrap();
        let received = state
            .latest
            .take()
            .filter(|(src, at, _)| *src == peer && at.elapsed() < Duration::from_secs(3))
            .map(|v| v.2);
        self.disarm(&mut state);
        if os::set_recv(sock, peer.is_ipv6(), true) {
            state.request = Some((peer, Instant::now()));
            self.pending.store(true, Ordering::Release);
        }
        (outgoing, received)
    }

    fn disarm(&self, state: &mut State) {
        if let Some((peer, _)) = state.request.take() {
            self.pending.store(false, Ordering::Release);
            if let Some(sock) = &self.sockets[peer.is_ipv6() as usize] {
                os::set_recv(sock, peer.is_ipv6(), false);
            }
        }
    }
    pub fn cancel(&self) {
        let mut state = self.state.lock().unwrap();
        self.disarm(&mut state);
        state.latest = None;
    }

    #[inline]
    pub fn before_receive(&self) {
        if !self.pending.load(Ordering::Relaxed) {
            return;
        }
        let Ok(mut state) = self.state.try_lock() else {
            return;
        };
        let Some((peer, at)) = state.request else {
            return;
        };
        if at.elapsed() >= Duration::from_secs(2) {
            self.disarm(&mut state);
            return;
        }
        let Some(sock) = &self.sockets[peer.is_ipv6() as usize] else {
            return;
        };
        if let Some(ttl) = os::peek(sock, peer) {
            state.latest = Some((peer, Instant::now(), ttl));
            self.disarm(&mut state);
        }
    }
}

impl Drop for HopSampler {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(any(
    windows,
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple"
))]
fn matches(addr: socket2::SockAddr, peer: SocketAddr, ttl: u32) -> Option<u32> {
    let src = addr.as_socket()?;
    (src.ip().to_canonical() == peer.ip().to_canonical()
        && src.port() == peer.port()
        && (1..=255).contains(&ttl))
    .then_some(ttl)
}

#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
mod os {
    use super::*;
    use std::mem::{self, size_of};
    use std::os::fd::AsRawFd;
    pub fn set_recv(s: &UdpSocket, v6: bool, on: bool) -> bool {
        let (level, key) = if v6 {
            (libc::IPPROTO_IPV6, libc::IPV6_RECVHOPLIMIT)
        } else {
            (libc::IPPROTO_IP, libc::IP_RECVTTL)
        };
        let val = i32::from(on);
        // SAFETY: the socket and integer remain valid for this synchronous call.
        unsafe {
            libc::setsockopt(
                s.as_raw_fd(),
                level,
                key,
                (&val as *const i32).cast(),
                size_of::<i32>() as libc::socklen_t,
            ) == 0
        }
    }
    pub fn peek(s: &UdpSocket, peer: SocketAddr) -> Option<u32> {
        let mut first = 0u8;
        let mut iov = libc::iovec {
            iov_base: (&mut first as *mut u8).cast(),
            iov_len: 1,
        };
        let mut control = [0usize; 48];
        // SAFETY: recvmsg receives pointers to live, suitably aligned buffers.
        // Only the first byte and ancillary metadata are requested. The kernel
        // supplies the address length and we validate each cmsg before reading.
        unsafe {
            let (ttl, addr) = socket2::SockAddr::try_init(|addr, len| {
                let mut msg: libc::msghdr = mem::zeroed();
                msg.msg_name = addr.cast();
                msg.msg_namelen = *len;
                msg.msg_iov = &mut iov;
                msg.msg_iovlen = 1;
                msg.msg_control = control.as_mut_ptr().cast();
                msg.msg_controllen = mem::size_of_val(&control) as _;
                if libc::recvmsg(s.as_raw_fd(), &mut msg, libc::MSG_PEEK | libc::MSG_DONTWAIT) < 1 {
                    return Err(std::io::Error::last_os_error());
                }
                *len = msg.msg_namelen;
                if msg.msg_flags & libc::MSG_CTRUNC != 0 || first & 0x40 == 0 {
                    return Ok(0);
                }
                let mut p = libc::CMSG_FIRSTHDR(&msg);
                while !p.is_null() {
                    let header = &*p;
                    let len = header.cmsg_len as usize;
                    let remaining = (msg.msg_control as usize + msg.msg_controllen as usize)
                        .saturating_sub(p as usize);
                    if len < libc::CMSG_LEN(0) as usize || len > remaining {
                        break;
                    }
                    let kind = (header.cmsg_level, header.cmsg_type);
                    // Darwin delivers IPv4 TTL as a byte under IP_RECVTTL.
                    // Linux and Android return IP_TTL as an integer.
                    #[cfg(target_vendor = "apple")]
                    if kind.0 == libc::IPPROTO_IP
                        && matches!(kind.1, libc::IP_RECVTTL | libc::IP_TTL)
                        && len >= libc::CMSG_LEN(1) as usize
                    {
                        return Ok(u32::from(*libc::CMSG_DATA(p)));
                    }
                    if (kind == (libc::IPPROTO_IP, libc::IP_TTL)
                        || kind == (libc::IPPROTO_IPV6, libc::IPV6_HOPLIMIT))
                        && len >= libc::CMSG_LEN(4) as usize
                    {
                        return Ok(libc::CMSG_DATA(p).cast::<u32>().read_unaligned());
                    }
                    p = libc::CMSG_NXTHDR(&msg, p);
                }
                Ok(0)
            })
            .ok()?;
            matches(addr, peer, ttl)
        }
    }
}

#[cfg(windows)]
mod os {
    use super::*;
    use std::mem::{self, size_of};
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::*;
    pub fn set_recv(s: &UdpSocket, v6: bool, on: bool) -> bool {
        let (level, key) = if v6 {
            (IPPROTO_IPV6, IPV6_HOPLIMIT)
        } else {
            (IPPROTO_IP, IP_RECVTTL)
        };
        let val = i32::from(on);
        // SAFETY: WinSock copies this value during the call.
        unsafe {
            setsockopt(
                s.as_raw_socket() as SOCKET,
                level,
                key,
                (&val as *const i32).cast(),
                4,
            ) == 0
        }
    }
    fn align(n: usize) -> usize {
        n.next_multiple_of(size_of::<usize>())
    }

    pub fn peek(s: &UdpSocket, peer: SocketAddr) -> Option<u32> {
        let raw = s.as_raw_socket() as SOCKET;
        let mut read = 0u32;
        let mut recv: LPFN_WSARECVMSG = None;
        // SAFETY: obtain the provider-specific entry point on this socket,
        // then peek synchronously. All buffers remain live during WSARecvMsg.
        unsafe {
            if WSAIoctl(
                raw,
                SIO_GET_EXTENSION_FUNCTION_POINTER,
                (&WSAID_WSARECVMSG as *const windows_sys::core::GUID).cast(),
                16,
                (&mut recv as *mut LPFN_WSARECVMSG).cast(),
                size_of::<LPFN_WSARECVMSG>() as u32,
                &mut read,
                std::ptr::null_mut(),
                None,
            ) != 0
            {
                return None;
            }
            let recv = recv?;
            let mut data = [0u8; 2048];
            let mut buf = WSABUF {
                len: data.len() as u32,
                buf: data.as_mut_ptr(),
            };
            let mut control = [0usize; 48];
            let (used, addr) = socket2::SockAddr::try_init(|addr, len| {
                let mut msg: WSAMSG = mem::zeroed();
                msg.name = addr.cast();
                msg.namelen = *len as i32;
                msg.lpBuffers = &mut buf;
                msg.dwBufferCount = 1;
                msg.Control = WSABUF {
                    len: mem::size_of_val(&control) as u32,
                    buf: control.as_mut_ptr().cast(),
                };
                msg.dwFlags = MSG_PEEK as u32;
                if recv(raw, &mut msg, &mut read, std::ptr::null_mut(), None) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                *len = msg.namelen as _;
                Ok(if msg.dwFlags & MSG_CTRUNC != 0 {
                    0
                } else {
                    msg.Control.len as usize
                })
            })
            .ok()?;
            if read == 0 || data[0] & 0x40 == 0 {
                return None;
            }
            let head = align(size_of::<CMSGHDR>());
            let cap = used.min(mem::size_of_val(&control));
            let mut offset = 0;
            while offset + head <= cap {
                let ptr = control.as_ptr().cast::<u8>().add(offset);
                let cm = ptr.cast::<CMSGHDR>().read_unaligned();
                if cm.cmsg_len < head || cm.cmsg_len > cap - offset {
                    break;
                }
                if ((cm.cmsg_level == IPPROTO_IP
                    && (cm.cmsg_type == IP_TTL || cm.cmsg_type == IP_RECVTTL))
                    || (cm.cmsg_level == IPPROTO_IPV6 && cm.cmsg_type == IPV6_HOPLIMIT))
                    && cm.cmsg_len >= head + 4
                {
                    return matches(addr, peer, ptr.add(head).cast::<u32>().read_unaligned());
                }
                offset += align(cm.cmsg_len);
            }
            None
        }
    }
}

#[cfg(not(any(
    windows,
    target_os = "android",
    target_os = "linux",
    target_vendor = "apple"
)))]
mod os {
    use super::*;
    pub fn set_recv(_: &UdpSocket, _: bool, _: bool) -> bool {
        false
    }
    pub fn peek(_: &UdpSocket, _: SocketAddr) -> Option<u32> {
        None
    }
}

#[cfg(all(test, any(windows, target_os = "linux", target_vendor = "apple")))]
#[test]
fn loopback_uses_real_limits_and_never_consumes_the_packet() {
    for ip in ["127.0.0.1:0", "[::1]:0"] {
        let tx = match UdpSocket::bind(ip) {
            Ok(socket) => socket,
            Err(_) if ip.starts_with('[') => continue,
            Err(e) => panic!("IPv4 bind failed: {e}"),
        };
        let rx = UdpSocket::bind(ip).unwrap();
        if ip.starts_with('[') {
            // Some Windows configurations permit ::1 bind but discard all IPv6 UDP.
            // Test basic delivery before requesting metadata. Never skip IPv4.
            rx.set_read_timeout(Some(Duration::from_millis(150)))
                .unwrap();
            if tx.send_to(&[1], rx.local_addr().unwrap()).is_err()
                || rx.recv_from(&mut [0; 4]).is_err()
            {
                eprintln!("IPv6 loopback unavailable even without ancillary data");
                continue;
            }
            rx.set_read_timeout(None).unwrap();
        }
        rx.set_nonblocking(true).unwrap();
        let peer = tx.local_addr().unwrap();
        let local = rx.local_addr().unwrap();
        let mut tap = HopSampler::default();
        tap.attach(&rx, local);
        let sock = socket2::SockRef::from(&tx);
        if peer.is_ipv4() {
            sock.set_ttl_v4(47).unwrap();
        } else {
            sock.set_unicast_hops_v6(51).unwrap();
        }
        assert!(tap.sample(peer).0.is_some());
        let set = if peer.is_ipv4() { 47 } else { 51 };
        tx.send_to(&[0x41, 2, 3], local).unwrap();
        for _ in 0..20 {
            tap.before_receive();
            if !tap.pending.load(Ordering::Acquire) {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let incoming = tap.sample(peer).1;
        println!("loopback {ip} hop={incoming:?}");
        assert_eq!(incoming, Some(set));
        let mut buf = [0; 4];
        assert_eq!(rx.recv_from(&mut buf).unwrap().0, 3);
        assert_eq!(&buf[..3], &[0x41, 2, 3]);
        tap.cancel();
    }
}
