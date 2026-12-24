//! Cross-Platform UDP Don't-Fragment (`DF=1`) & DPLPMTUD Probe Socket Configurator (`< 205` lines).
//!
//! ## DPLPMTUD & Path-MTU Blackhole Prevention
//! - Enables `IP_PMTUDISC_PROBE` (falling back to `IP_PMTUDISC_DO`) on Linux/Android IPv4 sockets,
//!   `IPV6_MTU_DISCOVER = PROBE/DO` + `IPV6_DONTFRAG = 1` on IPv6 sockets (plus IPv4 `DF=1` on dual-stack
//!   `IPV6_V6ONLY == 0` fds), and `IP_DONTFRAGMENT` / `IPV6_DONTFRAG` + `SIO_UDP_CONNRESET = 0` on Windows.
//! - Ensures intermediate routers drop oversized `> PMTU` probes cleanly instead of silently IP-fragmenting
//!   `1200..=1452 B` QUIC/VSP datagrams, allowing `quinn` DPLPMTUD (`VspMtuPolicy`) to converge accurately
//!   while `socket_io::forward_from_ring_to_udp` treats local `EMSGSIZE` on probes as non-fatal packet drops.

use tokio::net::UdpSocket;

/// Configures `DF=1` / `PMTUDISC_PROBE` (and Windows `SIO_UDP_CONNRESET` suppression) on `socket`.
pub fn configure_udp_socket_df(socket: &UdpSocket) {
    super::configure_udp_socket_buffers(socket);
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
            fn setsockopt(s: usize, level: i32, optname: i32, optval: *const u8, optlen: i32)
                -> i32;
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
