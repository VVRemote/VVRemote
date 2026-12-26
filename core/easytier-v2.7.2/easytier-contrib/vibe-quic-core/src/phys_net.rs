//! Clean-Room Physical Non-TUN Socket Primitives, Windows `SIO_UDP_CONNRESET` Suppression,
//! `0-Byte` Kernel Route-Table Preflight, Opportunistic `SO_BINDTODEVICE` + Unprivileged Physical
//! Interface Binding (`IP_UNICAST_IF` / `IPV6_UNICAST_IF` / `IP_BOUND_IF`) for both UDP and DoT TCP,
//! and Re-Exported Anti-Fake-IP Physical DNS Resolver (`< 430` lines).

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static ANDROID_ACTIVE_NET_HANDLE: AtomicU64 = AtomicU64::new(0);

/// Records Android's active physical `Network.getNetworkHandle()` (`net_handle_t`, bit 63 stripped)
/// so Rust sockets bind directly to Android `netd`'s physical network `fwmark` (`android_setsocknetwork`),
/// bypassing `tun0` VPN default-route hijacking without requiring root or `CAP_NET_RAW`.
#[inline]
pub fn set_android_active_network_handle(raw_net_handle: u64) {
    // A route refresh clears a detached Android network until the session
    // handover publishes the new handle. Existing sockets remain untouched.
    ANDROID_ACTIVE_NET_HANDLE.store(raw_net_handle, Ordering::Release);
}

#[cfg(target_os = "android")]
fn bind_raw_fd_to_android_net_handle(fd: i32) {
    let net_handle = ANDROID_ACTIVE_NET_HANDLE.load(Ordering::Acquire);
    if net_handle == 0 || fd < 0 {
        return;
    }
    unsafe {
        unsafe extern "C" {
            fn dlsym(
                handle: *mut std::ffi::c_void,
                symbol: *const std::ffi::c_char,
            ) -> *mut std::ffi::c_void;
        }
        static FN_PTR: AtomicU64 = AtomicU64::new(1);
        let mut raw_fn = FN_PTR.load(Ordering::Acquire);
        if raw_fn == 1 {
            // `RTLD_DEFAULT` is `0` on Bionic LP64 and `-1isize` (`usize::MAX`) on Bionic ILP32.
            #[cfg(target_pointer_width = "64")]
            let rtld_default = std::ptr::null_mut();
            #[cfg(target_pointer_width = "32")]
            let rtld_default = usize::MAX as *mut std::ffi::c_void;
            let sym = dlsym(rtld_default, c"android_setsocknetwork".as_ptr());
            raw_fn = sym as usize as u64;
            FN_PTR.store(raw_fn, Ordering::Release);
        }
        if raw_fn != 0 {
            type SetsocknetworkFn = unsafe extern "C" fn(u64, i32) -> i32;
            let func: SetsocknetworkFn = std::mem::transmute(raw_fn as usize);
            let _ = func(net_handle, fd);
        }
    }
}

#[inline]
pub fn bind_socket_to_android_active_network(sock: &UdpSocket) {
    #[cfg(target_os = "android")]
    {
        use std::os::fd::AsRawFd;
        bind_raw_fd_to_android_net_handle(sock.as_raw_fd());
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = sock;
    }
}

use crate::net_policy::VspSyntheticFirewallPolicy;
#[cfg(test)]
pub(crate) use crate::phys_dns::query_dns_dual_stack_on_socket;
pub use crate::phys_dns::{
    encode_rfc1035_dns_query, parse_rfc1035_dns_response, parse_rfc1035_dns_response_for_query,
     resolve_first_endpoint_addr, resolve_host_bypassing_fake_ip,
};

/// Returns `true` iff `if_name` identifies a virtual TUN/TAP/VPN/overlay interface (`tun*`, `utun*`,
/// `tap*`, `ppp*`, `pptp*`, `l2tp*`, `ipsec*`, `wg*`, `tailscale*`, `zerotier*`, `easytier*`, `vti*`),
/// maintaining 1:1 parity with Android `VibeNetworkPolicy.isTunnelOrVpnInterfaceName`.
#[inline]
pub fn is_tunnel_or_vpn_interface_name(if_name: &str) -> bool {
    let lower = if_name.trim().trim_matches('\0').to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    [
        "tun",
        "utun",
        "tap",
        "ppp",
        "pptp",
        "l2tp",
        "ipsec",
        "wg",
        "wireguard",
        "tailscale",
        "zerotier",
        "easytier",
        "clash",
        "mihomo",
        "meta tunnel",
        "sing",
        "vti",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
}

/// Encodes `if_index` for Linux / Android `setsockopt(IPPROTO_IP, IP_UNICAST_IF = 50)` and
/// `setsockopt(IPPROTO_IPV6, IPV6_UNICAST_IF = 76)`.
///
/// ## Critical Linux / Android Kernel Byte-Order Contract (`ip(7)`, `net/ipv4/ip_sockglue.c`, `net/ipv6/ipv6_sockglue.c`)
/// Unlike Win32 `IPV6_UNICAST_IF (31)` or BSD `IP_BOUND_IF`, the Linux & Android kernel parses
/// **both** `IP_UNICAST_IF (50)` and `IPV6_UNICAST_IF (76)` via `ntohl((__force __be32)val)`:
/// the `c_int` option value **MUST** be passed in **network byte order (`if_index.to_be() as i32`)**
/// for both IPv4 and IPv6! Passing host-order `1` on little-endian `aarch64`/`x86_64` fails with
/// `EADDRNOTAVAIL (Errno 99)`.
#[inline]
pub const fn encode_linux_unicast_if_optval(if_index: u32) -> i32 {
    (if_index.to_be()) as i32
}

/// Encodes `if_index` for Win32 `setsockopt(IP_UNICAST_IF = 31)` / `setsockopt(IPV6_UNICAST_IF = 31)`.
/// - **IPv4 (`IP_UNICAST_IF = 31`)**: network byte order (`if_index.to_be()`).
/// - **IPv6 (`IPV6_UNICAST_IF = 31`)**: host byte order (`if_index`).
#[inline]
pub const fn encode_win32_unicast_if_optval(if_index: u32, is_ipv6: bool) -> u32 {
    if is_ipv6 {
        if_index
    } else {
        if_index.to_be()
    }
}

/// Encodes `if_index` for Apple XNU `setsockopt(IP_BOUND_IF = 25)` / `IPV6_BOUND_IF = 125` (host byte order).
#[inline]
pub const fn encode_apple_bound_if_optval(if_index: u32) -> u32 {
    if_index
}

/// Applies Windows `WSAIoctl(SIO_UDP_CONNRESET = 0x9800_000C, FALSE)` and `SIO_UDP_NETRESET = 0x9800_000F`.
pub fn suppress_windows_udp_connreset(sock: &UdpSocket) {
    #[cfg(windows)]
    unsafe {
        use std::os::windows::io::AsRawSocket;
        unsafe extern "system" {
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
        const WIN_SIO_UDP_CONNRESET: u32 = 0x9800_000C;
        const WIN_SIO_UDP_NETRESET: u32 = 0x9800_000F;
        let raw_sock = sock.as_raw_socket() as usize;
        let disable: u32 = 0;
        for code in [WIN_SIO_UDP_CONNRESET, WIN_SIO_UDP_NETRESET] {
            let mut returned: u32 = 0;
            let _ = WSAIoctl(
                raw_sock,
                code,
                (&disable as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
                std::ptr::null_mut(),
                0,
                &mut returned,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
        }
    }
    #[cfg(not(windows))]
    {
        let _ = sock;
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn bind_raw_fd_to_physical_if_linux(fd: i32, if_index: u32, is_ipv6: bool) -> io::Result<()> {
    unsafe {
        unsafe extern "C" {
            fn if_indextoname(ifindex: u32, ifname: *mut std::ffi::c_char) -> *mut std::ffi::c_char;
            fn setsockopt(
                sockfd: i32,
                level: i32,
                optname: i32,
                optval: *const std::ffi::c_void,
                optlen: u32,
            ) -> i32;
        }
        const POSIX_SOL_SOCKET: i32 = 1;
        const LINUX_SO_BINDTODEVICE: i32 = 25;
        const POSIX_IPPROTO_IP: i32 = 0;
        const POSIX_IPPROTO_IPV6: i32 = 41;
        const LINUX_IP_UNICAST_IF: i32 = 50;
        const LINUX_IPV6_UNICAST_IF: i32 = 76;

        let mut name_buf = [0 as std::ffi::c_char; 32];
        let mut bindtodevice_ok = false;
        if !if_indextoname(if_index, name_buf.as_mut_ptr()).is_null() {
            let c_str = std::ffi::CStr::from_ptr(name_buf.as_ptr());
            if let Ok(if_name) = c_str.to_str() {
                if is_tunnel_or_vpn_interface_name(if_name) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("refusing to bind physical socket to TUN/VPN interface '{}'", if_name),
                    ));
                }
                let name_bytes = c_str.to_bytes_with_nul();
                if setsockopt(
                    fd,
                    POSIX_SOL_SOCKET,
                    LINUX_SO_BINDTODEVICE,
                    name_bytes.as_ptr().cast(),
                    name_bytes.len() as u32,
                ) == 0
                {
                    bindtodevice_ok = true;
                }
            }
        }

        let net_order_idx: i32 = encode_linux_unicast_if_optval(if_index);
        let (level, opt) = if is_ipv6 {
            (POSIX_IPPROTO_IPV6, LINUX_IPV6_UNICAST_IF)
        } else {
            (POSIX_IPPROTO_IP, LINUX_IP_UNICAST_IF)
        };
        let rc = setsockopt(
            fd,
            level,
            opt,
            (&net_order_idx as *const i32).cast(),
            std::mem::size_of::<i32>() as u32,
        );
        if rc != 0 && !bindtodevice_ok {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// Binds `sock` to a physical OS interface index (`if_index > 0`) without requiring root/`CAP_NET_RAW`.
pub fn bind_socket_to_physical_if(sock: &UdpSocket, if_index: u32, is_ipv6: bool) -> io::Result<()> {
    if if_index == 0 {
        return Ok(());
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::fd::AsRawFd;
        return bind_raw_fd_to_physical_if_linux(sock.as_raw_fd(), if_index, is_ipv6);
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    unsafe {
        use std::os::fd::AsRawFd;
        unsafe extern "C" {
            fn setsockopt(
                sockfd: i32,
                level: i32,
                optname: i32,
                optval: *const std::ffi::c_void,
                optlen: u32,
            ) -> i32;
        }
        const POSIX_IPPROTO_IP: i32 = 0;
        const POSIX_IPPROTO_IPV6: i32 = 41;
        const APPLE_IP_BOUND_IF: i32 = 25;
        const APPLE_IPV6_BOUND_IF: i32 = 125;
        let idx: u32 = encode_apple_bound_if_optval(if_index);
        let (level, opt) = if is_ipv6 {
            (POSIX_IPPROTO_IPV6, APPLE_IPV6_BOUND_IF)
        } else {
            (POSIX_IPPROTO_IP, APPLE_IP_BOUND_IF)
        };
        let rc = setsockopt(
            sock.as_raw_fd(),
            level,
            opt,
            (&idx as *const u32).cast(),
            std::mem::size_of::<u32>() as u32,
        );
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        return Ok(());
    }

    #[cfg(windows)]
    unsafe {
        use std::os::windows::io::AsRawSocket;
        unsafe extern "system" {
            fn setsockopt(s: usize, level: i32, optname: i32, optval: *const u8, optlen: i32) -> i32;
        }
        const WIN_IPPROTO_IP: i32 = 0;
        const WIN_IPPROTO_IPV6: i32 = 41;
        const WIN_UNICAST_IF: i32 = 31;
        let level = if is_ipv6 { WIN_IPPROTO_IPV6 } else { WIN_IPPROTO_IP };
        let val: u32 = encode_win32_unicast_if_optval(if_index, is_ipv6);
        let rc = setsockopt(
            sock.as_raw_socket() as usize,
            level,
            WIN_UNICAST_IF,
            (&val as *const u32).cast(),
            std::mem::size_of::<u32>() as i32,
        );
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        return Ok(());
    }

    #[allow(unreachable_code)]
    {
        let _ = is_ipv6;
        Ok(())
    }
}

/// Binds a fresh physical UDP socket for direct probing, DNS, or hole-punching.
/// Note: On Windows Winsock2, passing a vanished/non-existent `if_index` returns `WSAEINVAL (10022)`
/// (`ErrorKind::InvalidInput` with `raw_os_error() == Some(10022)`), which MUST fall back to default
/// OS routing; only our explicit software TUN/VPN rejection (`raw_os_error().is_none()`) hard-errors.
pub fn bind_physical_udp_socket(
    for_ipv6: bool,
    physical_if_index: Option<u32>,
) -> io::Result<UdpSocket> {
    let bind_addr = if for_ipv6 {
        SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0)
    } else {
        SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0)
    };
    let sock = UdpSocket::bind(bind_addr)?;
    suppress_windows_udp_connreset(&sock);
    bind_socket_to_android_active_network(&sock);
    if let Some(if_idx) = physical_if_index.filter(|&i| i > 0)
        && let Err(e) = bind_socket_to_physical_if(&sock, if_idx, for_ipv6)
        && e.kind() == io::ErrorKind::InvalidInput
        && e.raw_os_error().is_none()
    {
        return Err(e);
    }
    Ok(sock)
}

/// Connects a `TcpStream` to `target` (e.g. `TCP/853` DoT) bound to `physical_if_index` BEFORE
/// `connect` when available so SYN packets bypass virtual Fake-IP TUN routes on Linux/Android.
pub fn connect_physical_tcp_stream(
    target: SocketAddr,
    physical_if_index: Option<u32>,
    timeout: Duration,
) -> io::Result<TcpStream> {
    if VspSyntheticFirewallPolicy::is_forbidden_physical_stun_ip(target.ip()) {
        return Err(io::Error::new(
            io::ErrorKind::AddrNotAvailable,
            "synthetic/forbidden IP rejected for physical TCP stream",
        ));
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if let Some(if_idx) = physical_if_index.filter(|&i| i > 0)
        && let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_io().enable_time().build()
    {
        use std::os::fd::AsRawFd;
        let res: io::Result<TcpStream> = rt.block_on(async {
            let tsock = if target.is_ipv6() {
                tokio::net::TcpSocket::new_v6()?
            } else {
                tokio::net::TcpSocket::new_v4()?
            };
            #[cfg(target_os = "android")]
            bind_raw_fd_to_android_net_handle(tsock.as_raw_fd());
            if let Err(e) = bind_raw_fd_to_physical_if_linux(tsock.as_raw_fd(), if_idx, target.is_ipv6())
                && e.kind() == io::ErrorKind::InvalidInput
                && e.raw_os_error().is_none()
            {
                return Err(e);
            }
            let stream = tokio::time::timeout(timeout, tsock.connect(target))
                .await
                .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "physical DoT connect timeout"))??;
            stream.into_std()
        });
        if let Ok(std_tcp) = res {
            let _ = std_tcp.set_nonblocking(false);
            let _ = std_tcp.set_read_timeout(Some(timeout));
            let _ = std_tcp.set_write_timeout(Some(timeout));
            let _ = std_tcp.set_nodelay(true);
            return Ok(std_tcp);
        }
    }
    let _ = physical_if_index;
    let stream = TcpStream::connect_timeout(&target, timeout)?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let _ = stream.set_nodelay(true);
    Ok(stream)
}

/// Returns `true` iff `ip` lies inside the RFC 2544 `198.18.0.0/15` benchmark / Clash Fake-IP TUN block.
#[inline]
pub fn is_fake_ip_range(ip: IpAddr) -> bool {
    VspSyntheticFirewallPolicy::is_rfc2544_fake_ip(ip)
}

/// `0-byte` `UdpSocket::connect` kernel route-table preflight: queries the OS kernel for the egress
/// local source IP toward `target` without transmitting a single byte on the wire.
pub fn preflight_physical_route(
    target: SocketAddr,
    physical_if_index: Option<u32>,
) -> io::Result<SocketAddr> {
    if VspSyntheticFirewallPolicy::is_os_forbidden_synthetic_ip(target.ip()) {
        return Err(io::Error::new(
            io::ErrorKind::AddrNotAvailable,
            "synthetic ULA/overlay target rejected by physical route preflight",
        ));
    }
    let sock = bind_physical_udp_socket(target.is_ipv6(), physical_if_index)?;
    sock.connect(target)?;
    let local = sock.local_addr()?;
    let canon_local = VspSyntheticFirewallPolicy::canonicalize_embedded_ip(local.ip());
    let canon_target = VspSyntheticFirewallPolicy::canonicalize_embedded_ip(target.ip());
    if canon_local.is_unspecified()
        || is_fake_ip_range(canon_local)
        || VspSyntheticFirewallPolicy::is_os_forbidden_synthetic_ip(canon_local)
        || (canon_local.is_loopback() && !canon_target.is_loopback())
    {
        return Err(io::Error::new(
            io::ErrorKind::NetworkUnreachable,
            format!("route preflight selected non-physical TUN/loopback source {}", local),
        ));
    }
    Ok(local)
}
