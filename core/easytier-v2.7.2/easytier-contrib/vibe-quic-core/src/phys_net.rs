//! Clean-Room Physical Non-TUN Socket Primitives, Windows `SIO_UDP_CONNRESET` Suppression,
//! `0-Byte` Kernel Route-Table Preflight, Opportunistic `SO_BINDTODEVICE` + Unprivileged Physical
//! Interface Binding (`IP_UNICAST_IF` / `IPV6_UNICAST_IF` / `IP_BOUND_IF`) for both UDP and DoT TCP,
//! and Re-Exported Anti-Fake-IP Physical DNS Resolver.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::time::Duration;

static ANDROID_ACTIVE_NET_HANDLE: AtomicU64 = AtomicU64::new(0);
pub const STAGE_ALLOW_OVERLAY_ENV: &str = "VVREMOTE_ALLOW_OVERLAY_ADAPTERS";
// 0 = unset (fall back to STAGE_ALLOW_OVERLAY_ENV), 1 = false, 2 = true.
static ALLOW_OVERLAY_ADAPTERS: AtomicU8 = AtomicU8::new(0);

/// Sets the process-local opt-in flag allowing user-managed third-party overlay
/// adapters for direct binding only. Discovery and pairing policies stay unchanged.
#[inline]
pub fn set_allow_overlay_adapters(allow: bool) {
    ALLOW_OVERLAY_ADAPTERS.store(if allow { 2 } else { 1 }, Ordering::Release);
}

/// Returns `true` iff third-party overlay adapter routing has been explicitly
/// opted into in this process (or propagated via `STAGE_ALLOW_OVERLAY_ENV`).
#[inline]
pub fn allow_overlay_adapters() -> bool {
    match ALLOW_OVERLAY_ADAPTERS.load(Ordering::Acquire) {
        2 => true,
        1 => false,
        _ => {
            #[cfg(not(target_os = "android"))]
            if let Ok(val) = std::env::var(STAGE_ALLOW_OVERLAY_ENV) {
                let v = val.trim();
                return v == "1" || v.eq_ignore_ascii_case("true");
            }
            false
        }
    }
}

/// Records the Android Network handle used for new streaming sockets.
/// Pairing uses its own per-request selection.
#[inline]
pub fn set_android_active_network_handle(raw_net_handle: u64) {
    // A route refresh clears a detached Android network until the session
    // handover publishes the new handle. Existing sockets remain untouched.
    ANDROID_ACTIVE_NET_HANDLE.store(raw_net_handle, Ordering::Release);
}

#[inline]
pub fn current_android_active_network_handle() -> u64 {
    ANDROID_ACTIVE_NET_HANDLE.load(Ordering::Acquire)
}

#[inline]
pub fn clear_android_active_network_handle_if_eq(expected: u64) {
    let _ = ANDROID_ACTIVE_NET_HANDLE.compare_exchange(
        expected,
        0,
        Ordering::AcqRel,
        Ordering::Acquire,
    );
}

#[cfg(target_os = "android")]
type SetSocketNetwork = unsafe extern "C" fn(u64, libc::c_int) -> libc::c_int;

#[cfg(target_os = "android")]
fn android_socket_binder() -> Option<SetSocketNetwork> {
    static BIND: std::sync::OnceLock<Option<SetSocketNetwork>> = std::sync::OnceLock::new();
    *BIND.get_or_init(|| {
        // libandroid is not necessarily in a JNI library's global lookup scope.
        // Resolve the API 23 function at runtime to keep API 21/22 loadable.
        unsafe {
            let lib = libc::dlopen(c"libandroid.so".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
            if lib.is_null() {
                return None;
            }
            let sym = libc::dlsym(lib, c"android_setsocknetwork".as_ptr());
            if sym.is_null() {
                libc::dlclose(lib);
                return None;
            }
            // Keep this one library reference alive for the cached NDK function pointer.
            Some(std::mem::transmute::<*mut libc::c_void, SetSocketNetwork>(
                sym,
            ))
        }
    })
}

#[cfg(target_os = "android")]
fn bind_raw_fd_to_android_net_handle(fd: i32, net_handle: u64) -> io::Result<()> {
    if net_handle == 0 {
        return Ok(());
    }
    let bind = android_socket_binder().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "Android network binding unavailable",
        )
    })?;
    if unsafe { bind(net_handle, fd) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Select a network for one socket. A zero handle uses Android's current
/// system routing and never inherits an earlier streaming handover.
pub(crate) fn bind_pairing_socket(sock: &UdpSocket, network: u64) -> io::Result<()> {
    #[cfg(target_os = "android")]
    {
        use std::os::fd::AsRawFd;
        bind_raw_fd_to_android_net_handle(sock.as_raw_fd(), network)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (sock, network);
        Ok(())
    }
}

#[inline]
pub fn bind_socket_to_android_active_network(sock: &UdpSocket) {
    #[cfg(target_os = "android")]
    {
        use std::os::fd::AsRawFd;
        let _ = bind_raw_fd_to_android_net_handle(
            sock.as_raw_fd(),
            current_android_active_network_handle(),
        );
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

/// Returns `true` iff `if_name` identifies a user-managed third-party overlay interface
/// (`tailscale*`, `zerotier*`, `zt*`, `wg*`, `wireguard*`) that may be
/// bound when overlay adapters are explicitly opted in.
#[inline]
pub fn is_overlay_interface_name(if_name: &str) -> bool {
    let lower = if_name.trim().trim_matches('\0').to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    ["tailscale", "zerotier", "zt", "wg", "wireguard"]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

/// Returns `true` iff `if_name` identifies an always-blocked proxy TUN, container bridge,
/// EasyTier virtual adapter, or system peer-only interface (`clash*`, `mihomo*`, `sing*`,
/// `docker*`, `br-*`, `veth*`, `easytier*`, etc.) that must never be selected for direct binding.
#[inline]
pub fn is_blocked_virtual_interface_name(if_name: &str) -> bool {
    let lower = if_name.trim().trim_matches('\0').to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    if lower == "bridge0" {
        return true;
    }
    [
        "tun",
        "utun",
        "tap",
        "ppp",
        "pptp",
        "l2tp",
        "ipsec",
        "gif",
        "stf",
        "easytier",
        "clash",
        "mihomo",
        "meta tunnel",
        "sing",
        "vti",
        "docker",
        "br-",
        "veth",
        "virbr",
        "vboxnet",
        "vmnet",
        "vmenet",
        "awdl",
        "llw",
        "anpi",
        "dummy",
        "epdg",
        "rmnet_ims",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
}

/// Returns `true` iff `if_name` identifies any virtual TUN/TAP/VPN/overlay interface
/// (either an opt-in third-party overlay or an always-blocked proxy/container/EasyTier interface).
#[inline]
pub fn is_tunnel_or_vpn_interface_name(if_name: &str) -> bool {
    is_overlay_interface_name(if_name) || is_blocked_virtual_interface_name(if_name)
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
    if is_ipv6 { if_index } else { if_index.to_be() }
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

#[cfg(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    target_os = "ios"
))]
fn bind_direct_fd(fd: i32, if_index: u32, is_ipv6: bool, allow_overlay: bool) -> io::Result<()> {
    let mut buf = [0 as libc::c_char; libc::IF_NAMESIZE];
    // SAFETY: if_indextoname writes a NUL-terminated name in IF_NAMESIZE bytes
    // on success. The name never outlives the buffer.
    let name = unsafe {
        (!libc::if_indextoname(if_index, buf.as_mut_ptr()).is_null())
            .then(|| std::ffi::CStr::from_ptr(buf.as_ptr()))
    };
    if let Some(name) = name.and_then(|n| n.to_str().ok())
        && (is_blocked_virtual_interface_name(name)
            || (!allow_overlay && is_overlay_interface_name(name)))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("refusing to bind physical socket to TUN/VPN interface '{name}'"),
        ));
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    let (v4, v6, idx, bound) = {
        let bound = name.is_some_and(|name| {
            // SAFETY: the name includes its NUL terminator and remains valid for the call.
            unsafe {
                libc::setsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_BINDTODEVICE,
                    name.as_ptr().cast(),
                    name.to_bytes_with_nul().len() as libc::socklen_t,
                ) == 0
            }
        });
        (50, 76, encode_linux_unicast_if_optval(if_index), bound)
    };
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    let (v4, v6, idx, bound) = (
        libc::IP_BOUND_IF,
        libc::IPV6_BOUND_IF,
        encode_apple_bound_if_optval(if_index),
        false,
    );
    let (level, opt) = if is_ipv6 {
        (libc::IPPROTO_IPV6, v6)
    } else {
        (libc::IPPROTO_IP, v4)
    };
    // SAFETY: both socket options take a 32-bit integer by pointer.
    let rc = unsafe {
        libc::setsockopt(
            fd,
            level,
            opt,
            std::ptr::from_ref(&idx).cast(),
            std::mem::size_of_val(&idx) as libc::socklen_t,
        )
    };
    if rc != 0 && !bound {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Binds `sock` to a physical OS interface index (`if_index > 0`) without requiring root/`CAP_NET_RAW`.
pub fn bind_socket_to_physical_if(
    sock: &UdpSocket,
    if_index: u32,
    is_ipv6: bool,
) -> io::Result<()> {
    bind_socket_to_direct_if(sock, if_index, is_ipv6, false)
}

/// Binds `sock` to a direct OS interface index (`if_index > 0`), permitting opted-in third-party
/// overlay interfaces when `allow_overlay` is `true` while always refusing blocked proxy/container/EasyTier adapters.
pub fn bind_socket_to_direct_if(
    sock: &UdpSocket,
    if_index: u32,
    is_ipv6: bool,
    allow_overlay: bool,
) -> io::Result<()> {
    if if_index == 0 {
        return Ok(());
    }

    #[cfg(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios"
    ))]
    {
        use std::os::fd::AsRawFd;
        return bind_direct_fd(sock.as_raw_fd(), if_index, is_ipv6, allow_overlay);
    }

    #[cfg(windows)]
    unsafe {
        let _ = allow_overlay;
        use std::os::windows::io::AsRawSocket;
        unsafe extern "system" {
            fn setsockopt(
                s: usize,
                level: i32,
                optname: i32,
                optval: *const u8,
                optlen: i32,
            ) -> i32;
        }
        const WIN_IPPROTO_IP: i32 = 0;
        const WIN_IPPROTO_IPV6: i32 = 41;
        const WIN_UNICAST_IF: i32 = 31;
        let level = if is_ipv6 {
            WIN_IPPROTO_IPV6
        } else {
            WIN_IPPROTO_IP
        };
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
/// `connect` when available. Do not retry a rejected interface using a different route.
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
    #[cfg(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios"
    ))]
    let stream = if let Some(if_idx) = physical_if_index.filter(|&i| i > 0) {
        use socket2::{Domain, Protocol, Socket, Type};
        use std::os::fd::AsRawFd;
        // This synchronous DNS fallback can run in a Tokio context. Do not create a nested runtime.
        let socket = Socket::new(
            Domain::for_address(target),
            Type::STREAM,
            Some(Protocol::TCP),
        )?;
        #[cfg(target_os = "android")]
        let _ = bind_raw_fd_to_android_net_handle(
            socket.as_raw_fd(),
            current_android_active_network_handle(),
        );
        if let Err(e) = bind_direct_fd(socket.as_raw_fd(), if_idx, target.is_ipv6(), false)
            && e.kind() == io::ErrorKind::InvalidInput
            && e.raw_os_error().is_none()
        {
            return Err(e);
        }
        socket.connect_timeout(&target.into(), timeout)?;
        TcpStream::from(socket)
    } else {
        TcpStream::connect_timeout(&target, timeout)?
    };
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios"
    )))]
    let stream = {
        let _ = physical_if_index;
        TcpStream::connect_timeout(&target, timeout)?
    };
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
            format!(
                "route preflight selected non-physical TUN/loopback source {}",
                local
            ),
        ));
    }
    Ok(local)
}

#[cfg(target_os = "android")]
#[test]
fn android_pairing_resolves_network_api_without_preloading_libandroid() {
    use std::os::fd::AsRawFd;

    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    bind_pairing_socket(&socket, 0).unwrap();
    let mut sdk = [0; libc::PROP_VALUE_MAX as usize];
    let level = unsafe {
        libc::__system_property_get(c"ro.build.version.sdk".as_ptr(), sdk.as_mut_ptr());
        std::ffi::CStr::from_ptr(sdk.as_ptr())
    };
    if level.to_str().unwrap().parse::<u32>().unwrap() >= 23 {
        let bind = android_socket_binder().expect("android_setsocknetwork missing on API 23+");
        // NETWORK_UNSPECIFIED exercises the NDK call without needing a live Wi-Fi network.
        assert_eq!(unsafe { bind(0, socket.as_raw_fd()) }, 0);
    }
}

#[test]
fn physical_interface_filter_handles_apple_and_cellular_names() {
    for name in [
        "utun7",
        "AWDL0",
        "llw0",
        "anpi1",
        "bridge0",
        "vmenet1",
        "rmnet_ims0",
    ] {
        assert!(is_tunnel_or_vpn_interface_name(name), "{name}");
    }
    for name in ["en0", "en12", "pdp_ip0", "bridge100", "rmnet_data0", "eth0"] {
        assert!(!is_tunnel_or_vpn_interface_name(name), "{name}");
    }
}

#[test]
fn overlay_and_blocked_virtual_interface_classification() {
    for overlay in [
        "tailscale0",
        "Tailscale1",
        "wg0",
        "wireguard0",
        "zt0",
        "zerotier0",
    ] {
        assert!(
            is_overlay_interface_name(overlay),
            "{overlay} must be an opt-in overlay"
        );
        assert!(
            !is_blocked_virtual_interface_name(overlay),
            "{overlay} must not be hard-blocked"
        );
        assert!(
            is_tunnel_or_vpn_interface_name(overlay),
            "{overlay} remains virtual"
        );
    }
    for blocked in [
        "clash0",
        "mihomo0",
        "sing-box",
        "tun0",
        "utun4",
        "docker0",
        "br-1234abcd",
        "veth0",
        "easytier0",
        "bridge0",
    ] {
        assert!(
            !is_overlay_interface_name(blocked),
            "{blocked} must not be an opt-in overlay"
        );
        assert!(
            is_blocked_virtual_interface_name(blocked),
            "{blocked} must remain blocked"
        );
        assert!(
            is_tunnel_or_vpn_interface_name(blocked),
            "{blocked} remains virtual"
        );
    }
    for physical in ["eth0", "en0", "wlan0", "rmnet_data0"] {
        assert!(!is_overlay_interface_name(physical), "{physical}");
        assert!(!is_blocked_virtual_interface_name(physical), "{physical}");
        assert!(!is_tunnel_or_vpn_interface_name(physical), "{physical}");
    }
}

#[test]
fn vanished_interface_allows_loopback_tcp_within_a_single_timeout() {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let peer = server.local_addr().unwrap();
    let stream = connect_physical_tcp_stream(peer, Some(999_999), Duration::from_secs(1)).unwrap();
    assert_eq!(stream.peer_addr().unwrap(), peer);
}
