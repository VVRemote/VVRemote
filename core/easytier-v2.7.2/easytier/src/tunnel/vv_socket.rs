//! Native socket policy for VV Remote tunnels. Keep QUIC MTU probes
//! unfragmented and allow short network handovers without tearing down peers.
use std::time::Duration;
use tokio::net::{TcpStream, UdpSocket};

/// Bounds unsent kernel TCP send-buffer bytes (`32 KiB`) so congestion backpressure propagates
/// immediately to `EasyTierRawPipe`'s user-space CoDel sojourn-time head-drop scheduler.
pub const TCP_LOW_LATENCY_NOTSENT_LOWAT_BYTES: i32 = 32 * 1024;

pub fn configure_tcp_low_latency_stream(stream: &TcpStream) {
    if let Err(e) = stream.set_nodelay(true) {
        tracing::warn!(?e, "set_nodelay fail on tcp stream");
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    unsafe {
        use std::os::fd::AsRawFd;
        // <linux/tcp.h>: TCP_NOTSENT_LOWAT = 25
        const LINUX_TCP_NOTSENT_LOWAT: nix::libc::c_int = 25;
        let lowat: nix::libc::c_int = TCP_LOW_LATENCY_NOTSENT_LOWAT_BYTES;
        let _ = nix::libc::setsockopt(
            stream.as_raw_fd(),
            nix::libc::IPPROTO_TCP,
            LINUX_TCP_NOTSENT_LOWAT,
            (&lowat as *const nix::libc::c_int).cast(),
            std::mem::size_of::<nix::libc::c_int>() as nix::libc::socklen_t,
        );
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    unsafe {
        use std::os::fd::AsRawFd;
        const APPLE_TCP_NOTSENT_LOWAT: nix::libc::c_int = 0x201;
        let lowat: nix::libc::c_int = TCP_LOW_LATENCY_NOTSENT_LOWAT_BYTES;
        let _ = nix::libc::setsockopt(
            stream.as_raw_fd(),
            nix::libc::IPPROTO_TCP,
            APPLE_TCP_NOTSENT_LOWAT,
            (&lowat as *const nix::libc::c_int).cast(),
            std::mem::size_of::<nix::libc::c_int>() as nix::libc::socklen_t,
        );
    }
}

const UDP_SOCKET_RECV_BUF_CANDIDATES: [usize; 3] = [2 * 1024 * 1024, 1024 * 1024, 512 * 1024];
const UDP_SOCKET_SEND_BUF_CANDIDATES: [usize; 2] = [1024 * 1024, 512 * 1024];

/// Expands kernel `SO_RCVBUF` (`2 MiB`) and `SO_SNDBUF` (`1 MiB`) on EasyTier UDP tunnel sockets
/// so multi-shard VSP/1 video bursts do not overflow the OS default `64 KiB` socket queue.
pub fn configure_udp_socket_buffers(socket: &UdpSocket) {
    let sock_ref = socket2::SockRef::from(socket);
    for &target in &UDP_SOCKET_RECV_BUF_CANDIDATES {
        if sock_ref.set_recv_buffer_size(target).is_ok() {
            break;
        }
    }
    for &target in &UDP_SOCKET_SEND_BUF_CANDIDATES {
        if sock_ref.set_send_buffer_size(target).is_ok() {
            break;
        }
    }
}

/// Configures `DF=1` / `PMTUDISC_PROBE` (and Windows `SIO_UDP_CONNRESET` suppression) on `socket`.
pub fn configure_udp_socket_df(socket: &UdpSocket) {
    configure_udp_socket_buffers(socket);
    let Ok(local_addr) = socket.local_addr() else {
        return;
    };

    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let fd = socket.as_raw_fd();

        #[cfg(any(target_os = "linux", target_os = "android"))]
        unsafe {
            let set_v4_df = |raw_fd: nix::libc::c_int| {
                let probe: nix::libc::c_int = nix::libc::IP_PMTUDISC_PROBE;
                let rc = nix::libc::setsockopt(
                    raw_fd,
                    nix::libc::IPPROTO_IP,
                    nix::libc::IP_MTU_DISCOVER,
                    (&probe as *const nix::libc::c_int).cast(),
                    std::mem::size_of::<nix::libc::c_int>() as nix::libc::socklen_t,
                );
                if rc != 0 {
                    let do_df: nix::libc::c_int = nix::libc::IP_PMTUDISC_DO;
                    let _ = nix::libc::setsockopt(
                        raw_fd,
                        nix::libc::IPPROTO_IP,
                        nix::libc::IP_MTU_DISCOVER,
                        (&do_df as *const nix::libc::c_int).cast(),
                        std::mem::size_of::<nix::libc::c_int>() as nix::libc::socklen_t,
                    );
                }
            };

            if local_addr.is_ipv4() {
                set_v4_df(fd);
            } else {
                const IPV6_MTU_DISCOVER_OPT: nix::libc::c_int = 23;
                const IPV6_PMTUDISC_DO_VAL: nix::libc::c_int = 2;
                const IPV6_PMTUDISC_PROBE_VAL: nix::libc::c_int = 3;
                const IPV6_DONTFRAG_OPT: nix::libc::c_int = 62;

                let probe6: nix::libc::c_int = IPV6_PMTUDISC_PROBE_VAL;
                let rc6 = nix::libc::setsockopt(
                    fd,
                    nix::libc::IPPROTO_IPV6,
                    IPV6_MTU_DISCOVER_OPT,
                    (&probe6 as *const nix::libc::c_int).cast(),
                    std::mem::size_of::<nix::libc::c_int>() as nix::libc::socklen_t,
                );
                if rc6 != 0 {
                    let do6: nix::libc::c_int = IPV6_PMTUDISC_DO_VAL;
                    let _ = nix::libc::setsockopt(
                        fd,
                        nix::libc::IPPROTO_IPV6,
                        IPV6_MTU_DISCOVER_OPT,
                        (&do6 as *const nix::libc::c_int).cast(),
                        std::mem::size_of::<nix::libc::c_int>() as nix::libc::socklen_t,
                    );
                }

                let one: nix::libc::c_int = 1;
                let _ = nix::libc::setsockopt(
                    fd,
                    nix::libc::IPPROTO_IPV6,
                    IPV6_DONTFRAG_OPT,
                    (&one as *const nix::libc::c_int).cast(),
                    std::mem::size_of::<nix::libc::c_int>() as nix::libc::socklen_t,
                );

                let mut v6only: nix::libc::c_int = 1;
                let mut optlen = std::mem::size_of::<nix::libc::c_int>() as nix::libc::socklen_t;
                let g_rc = nix::libc::getsockopt(
                    fd,
                    nix::libc::IPPROTO_IPV6,
                    nix::libc::IPV6_V6ONLY,
                    (&mut v6only as *mut nix::libc::c_int).cast(),
                    &mut optlen,
                );
                if g_rc == 0 && v6only == 0 {
                    set_v4_df(fd);
                }
            }
        }

        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        unsafe {
            let one: nix::libc::c_int = 1;
            if local_addr.is_ipv6() {
                let _ = nix::libc::setsockopt(
                    fd,
                    nix::libc::IPPROTO_IPV6,
                    nix::libc::IPV6_DONTFRAG,
                    (&one as *const nix::libc::c_int).cast(),
                    std::mem::size_of::<nix::libc::c_int>() as nix::libc::socklen_t,
                );
            }
        }
    }

    #[cfg(windows)]
    unsafe {
        use std::os::windows::io::AsRawSocket;
        unsafe extern "system" {
            fn setsockopt(
                s: usize,
                level: i32,
                optname: i32,
                optval: *const u8,
                optlen: i32,
            ) -> i32;
            fn getsockopt(
                s: usize,
                level: i32,
                optname: i32,
                optval: *mut u8,
                optlen: *mut i32,
            ) -> i32;
            fn WSAIoctl(
                s: usize,
                dwIoControlCode: u32,
                lpvInBuffer: *const u8,
                cbInBuffer: u32,
                lpvOutBuffer: *mut u8,
                cbOutBuffer: u32,
                lpcbBytesReturned: *mut u32,
                lpOverlapped: *mut u8,
                lpCompletionRoutine: *mut u8,
            ) -> i32;
        }
        const WIN_IPPROTO_IP: i32 = 0;
        const WIN_IPPROTO_IPV6: i32 = 41;
        const WIN_IP_DONTFRAGMENT: i32 = 14;
        const WIN_IPV6_DONTFRAG: i32 = 14;
        const WIN_IPV6_V6ONLY: i32 = 27;
        const WIN_SIO_UDP_CONNRESET: u32 = 0x9800_000C;
        const WIN_SIO_UDP_NETRESET: u32 = 0x9800_000F;

        let raw_sock = socket.as_raw_socket() as usize;
        let disable_icmp_reset: u32 = 0;
        for ioctl_code in [WIN_SIO_UDP_CONNRESET, WIN_SIO_UDP_NETRESET] {
            let mut bytes_returned: u32 = 0;
            let _ = WSAIoctl(
                raw_sock,
                ioctl_code,
                (&disable_icmp_reset as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
                std::ptr::null_mut(),
                0,
                &mut bytes_returned,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
        }
        let one: i32 = 1;
        if local_addr.is_ipv4() {
            let _ = setsockopt(
                raw_sock,
                WIN_IPPROTO_IP,
                WIN_IP_DONTFRAGMENT,
                (&one as *const i32).cast(),
                std::mem::size_of::<i32>() as i32,
            );
        } else {
            let _ = setsockopt(
                raw_sock,
                WIN_IPPROTO_IPV6,
                WIN_IPV6_DONTFRAG,
                (&one as *const i32).cast(),
                std::mem::size_of::<i32>() as i32,
            );
            let mut v6only: i32 = 1;
            let mut optlen: i32 = std::mem::size_of::<i32>() as i32;
            if getsockopt(
                raw_sock,
                WIN_IPPROTO_IPV6,
                WIN_IPV6_V6ONLY,
                (&mut v6only as *mut i32).cast(),
                &mut optlen,
            ) == 0
                && v6only == 0
            {
                let _ = setsockopt(
                    raw_sock,
                    WIN_IPPROTO_IP,
                    WIN_IP_DONTFRAGMENT,
                    (&one as *const i32).cast(),
                    std::mem::size_of::<i32>() as i32,
                );
            }
        }
    }
}

pub const UDP_TRANSIENT_NIC_BACKOFF: Duration = Duration::from_millis(20);
pub(crate) const MAX_TRANSIENT_NIC_RECV_RETRIES: usize = 250;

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

pub(crate) fn is_datagram_emsgsize(err: &std::io::Error) -> bool {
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
