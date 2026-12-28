//! Zero-Conf UDP LAN Host Presence Beacon & Discovery Scanner (`VSPD1`, port `47998/udp`).
//! - Responder binds `0.0.0.0:47998` (joining IPv4 multicast `239.255.86.83` + broadcast) and replies
//!   immediately to `VSPD1_DISCOVER` probes with the live `LanHostAnnouncement` JSON payload.
//! - Scanner probes loopback (`127.0.0.1`), multicast (`239.255.86.83`), directed `/24` subnet broadcast,
//!   and `255.255.255.255`, measuring real round-trip latency and deduplicating by `ed25519_pubkey_hex`.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, RwLock};
use std::time::{Duration, Instant};

use arc_swap::ArcSwap;
use serde::{Deserialize, Serialize};

const LOCAL_LAN_SUBNET_CACHE_TTL: Duration = Duration::from_secs(2);

struct CachedLanSubnets {
    subnets: Vec<(Ipv4Addr, u8)>,
    refreshed_at: Instant,
    generation: u64,
}

#[derive(Default)]
struct LanSubnetCache {
    current: ArcSwap<Option<CachedLanSubnets>>,
    generation: AtomicU64,
    refresh: Mutex<()>,
}

static LOCAL_LAN_SUBNET_CACHE: LazyLock<LanSubnetCache> = LazyLock::new(LanSubnetCache::default);

impl LanSubnetCache {
    fn invalidate(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    fn fresh(&self, entry: &CachedLanSubnets) -> bool {
        entry.generation == self.generation.load(Ordering::Acquire)
            && entry.refreshed_at.elapsed() < LOCAL_LAN_SUBNET_CACHE_TTL
    }

    // Route signatures force an OS scan and publish the same result used by
    // subsequent physical-LAN checks. Readers inside the TTL take no mutex.
    fn with_subnets<R>(
        &self,
        force: bool,
        probe: impl FnOnce() -> Vec<(Ipv4Addr, u8)>,
        read: impl FnOnce(&[(Ipv4Addr, u8)]) -> R,
    ) -> R {
        if !force && let Some(entry) = self.current.load().as_ref() && self.fresh(entry) {
            return read(&entry.subnets);
        }
        let _refresh = self.refresh.lock().unwrap_or_else(|e| e.into_inner());
        if !force && let Some(entry) = self.current.load().as_ref() && self.fresh(entry) {
            return read(&entry.subnets);
        }
        let generation = self.generation.load(Ordering::Acquire);
        let subnets = probe();
        // A network change during enumeration makes the snapshot unusable,
        // even for this caller. The next lookup retries on the new network.
        if self.generation.load(Ordering::Acquire) != generation {
            return read(&[]);
        }
        let result = read(&subnets);
        self.current.store(Arc::new(Some(CachedLanSubnets {
            subnets,
            refreshed_at: Instant::now(),
            generation,
        })));
        result
    }
}

#[cfg(test)]
pub(crate) fn lan_cache_generation() -> u64 {
    LOCAL_LAN_SUBNET_CACHE.generation.load(Ordering::Acquire)
}

pub const VSP_LAN_BEACON_PORT: u16 = 47998;
pub const VSP_LAN_MULTICAST_V4: Ipv4Addr = Ipv4Addr::new(239, 255, 86, 83);
pub const VSP_DISCOVER_MAGIC: &[u8] = b"VSPD1_DISCOVER";
pub const VSP_ANNOUNCE_MAGIC: &str = "VSPD1";

const fn default_vdd_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LanHostAnnouncement {
    pub magic: String,
    pub host_name: String,
    pub ed25519_pubkey_hex: String,
    pub quic_port: u16,
    pub os_family: String,
    pub gpu_encoder: String,
    pub max_resolution: String,
    pub max_fps: u32,
    pub hdr10_capable: bool,
    #[serde(default = "default_vdd_true")]
    pub virtual_display_capable: bool,
    #[serde(default = "default_vdd_true")]
    pub virtual_display_driver_ready: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredLanHost {
    pub announcement: LanHostAnnouncement,
    pub source_ip: IpAddr,
    pub endpoint: String,
    pub rtt_ms: u32,
}

pub struct LanBeaconResponder {
    stop_flag: Arc<AtomicBool>,
    state: Arc<RwLock<LanHostAnnouncement>>,
    local_port: u16,
    join_handle: Option<std::thread::JoinHandle<()>>,
}

impl LanBeaconResponder {
    pub fn start(initial: LanHostAnnouncement) -> Result<Self, String> {
        Self::start_on_port(initial, VSP_LAN_BEACON_PORT)
    }

    pub fn start_on_port(initial: LanHostAnnouncement, port: u16) -> Result<Self, String> {
        let sock = UdpSocket::bind(("0.0.0.0", port))
            .map_err(|e| format!("LAN beacon bind 0.0.0.0:{port} failed: {e}"))?;
        let local_port = sock.local_addr().map(|a| a.port()).unwrap_or(port);
        let _ = sock.set_broadcast(true);
        let _ = sock.set_read_timeout(Some(Duration::from_millis(150)));
        let _ = sock.join_multicast_v4(&VSP_LAN_MULTICAST_V4, &Ipv4Addr::UNSPECIFIED);
        let mut joined_ifaces: HashSet<Ipv4Addr> = HashSet::new();
        for lan_ip in enumerate_local_lan_ipv4s() {
            if sock.join_multicast_v4(&VSP_LAN_MULTICAST_V4, &lan_ip).is_ok() {
                joined_ifaces.insert(lan_ip);
            }
        }

        let stop_flag = Arc::new(AtomicBool::new(false));
        let state = Arc::new(RwLock::new(initial));
        let stop_inner = stop_flag.clone();
        let state_inner = state.clone();

        let handle = std::thread::Builder::new()
            .name("vsp-lan-beacon".into())
            .spawn(move || {
                let mut buf = [0u8; 512];
                let mut last_mcast_sync = Instant::now();
                while !stop_inner.load(Ordering::Acquire) {
                    if last_mcast_sync.elapsed() >= Duration::from_secs(3) {
                        last_mcast_sync = Instant::now();
                        for lan_ip in enumerate_local_lan_ipv4s() {
                            if !joined_ifaces.contains(&lan_ip)
                                && sock.join_multicast_v4(&VSP_LAN_MULTICAST_V4, &lan_ip).is_ok()
                            {
                                joined_ifaces.insert(lan_ip);
                            }
                        }
                    }
                    if let Ok((len, peer_addr)) = sock.recv_from(&mut buf)
                        && len >= VSP_DISCOVER_MAGIC.len()
                        && &buf[..VSP_DISCOVER_MAGIC.len()] == VSP_DISCOVER_MAGIC
                    {
                        let snap = state_inner.read().unwrap().clone();
                        if let Ok(payload) = serde_json::to_vec(&snap) {
                            let _ = sock.send_to(&payload, peer_addr);
                        }
                    }
                }
            })
            .map_err(|e| format!("spawn vsp-lan-beacon failed: {e}"))?;

        Ok(Self {
            stop_flag,
            state,
            local_port,
            join_handle: Some(handle),
        })
    }

    pub fn local_port(&self) -> u16 {
        self.local_port
    }

    pub fn update(&self, mut next: LanHostAnnouncement) {
        next.magic = VSP_ANNOUNCE_MAGIC.to_string();
        if let Ok(mut g) = self.state.write() {
            *g = next;
        }
    }

    pub fn snapshot(&self) -> LanHostAnnouncement {
        self.state.read().unwrap().clone()
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(h) = self.join_handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for LanBeaconResponder {
    fn drop(&mut self) {
        self.stop();
    }
}

fn score_lan_ipv4(v4: Ipv4Addr) -> i32 {
    let o = v4.octets();
    if v4.is_loopback() || v4.is_unspecified() || v4.is_multicast() || o[3] == 255 {
        return 0;
    }
    if o[0] == 169 && o[1] == 254 {
        return 0;
    }
    // Clash / Mihomo / Sing-box Fake-IP TUN (`198.18.0.0/15`), EasyTier (`10.126/16`, `10.144/16`), CGNAT (`100.64/10`)
    if (o[0] == 198 && (o[1] == 18 || o[1] == 19))
        || (o[0] == 10 && (o[1] == 144 || o[1] == 126))
        || (o[0] == 100 && (64..=127).contains(&o[1]))
    {
        return 0;
    }
    if o[0] == 192 && o[1] == 168 {
        // VirtualBox default Host-Only adapter (`192.168.56.0/24`) sorts below real Wi-Fi/Hotspot subnets.
        return if o[2] == 56 { 55 } else { 100 };
    }
    if o[0] == 172 && o[1] == 20 && o[2] == 10 {
        // Apple Personal Hotspot (`172.20.10.0/28`).
        return 98;
    }
    if o[0] == 10 {
        return 90;
    }
    if o[0] == 172 && (16..=31).contains(&o[1]) {
        // Docker (`172.17..18.*`) and Sing-box TUN (`172.19.*`) sort below normal RFC1918 LANs.
        return if (17..=19).contains(&o[1]) { 50 } else { 75 };
    }
    0
}

fn netmask_to_prefix_len(mask: Ipv4Addr) -> u8 {
    let raw = u32::from_be_bytes(mask.octets());
    if raw == 0 {
        return 24;
    }
    (raw.leading_ones() as u8).clamp(8, 30)
}

#[cfg(windows)]
fn collect_os_lan_ipv4_subnets(mut push: impl FnMut(Ipv4Addr, u8)) {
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
    const SIO_GET_INTERFACE_LIST: u32 = 0x4004_747F;
    const IFF_UP: u32 = 0x0000_0001;
    const IFF_LOOPBACK: u32 = 0x0000_0004;
    const AF_INET_WIN: u16 = 2;
    const ENTRY_BYTES: usize = 76;

    let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else {
        return;
    };
    let mut buf = [0u8; ENTRY_BYTES * 64];
    let mut bytes_ret: u32 = 0;
    let rc = unsafe {
        WSAIoctl(
            sock.as_raw_socket() as usize,
            SIO_GET_INTERFACE_LIST,
            std::ptr::null(),
            0,
            buf.as_mut_ptr(),
            buf.len() as u32,
            &mut bytes_ret,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if rc != 0 {
        return;
    }
    let count = (bytes_ret as usize).min(buf.len()) / ENTRY_BYTES;
    for idx in 0..count {
        let e = &buf[idx * ENTRY_BYTES..(idx + 1) * ENTRY_BYTES];
        let flags = u32::from_ne_bytes(e[0..4].try_into().unwrap());
        if (flags & IFF_UP) == 0 || (flags & IFF_LOOPBACK) != 0 {
            continue;
        }
        let fam = u16::from_ne_bytes(e[4..6].try_into().unwrap());
        if fam != AF_INET_WIN {
            continue;
        }
        let ip = Ipv4Addr::new(e[8], e[9], e[10], e[11]);
        let mask_fam = u16::from_ne_bytes(e[52..54].try_into().unwrap());
        let pfx = if mask_fam == AF_INET_WIN {
            netmask_to_prefix_len(Ipv4Addr::new(e[56], e[57], e[58], e[59]))
        } else {
            24
        };
        push(ip, pfx);
    }
}

#[cfg(any(target_os = "linux", target_vendor = "apple"))]
fn collect_os_lan_ipv4_subnets(mut push: impl FnMut(Ipv4Addr, u8)) {
    unsafe {
        let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut head) != 0 || head.is_null() {
            return;
        }
        let mut cur = head;
        while !cur.is_null() {
            let ifa = &*cur;
            let flags = ifa.ifa_flags as i32;
            if (flags & libc::IFF_UP) != 0
                && (flags & libc::IFF_LOOPBACK) == 0
                && !ifa.ifa_addr.is_null()
                && i32::from((*ifa.ifa_addr).sa_family) == libc::AF_INET
            {
                let skip = !ifa.ifa_name.is_null()
                    && std::ffi::CStr::from_ptr(ifa.ifa_name)
                        .to_str()
                        .is_ok_and(crate::phys_net::is_tunnel_or_vpn_interface_name);
                if !skip {
                    let sin = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                    let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                    let pfx = if !ifa.ifa_netmask.is_null()
                        && i32::from((*ifa.ifa_netmask).sa_family) == libc::AF_INET
                    {
                        let msin = &*(ifa.ifa_netmask as *const libc::sockaddr_in);
                        netmask_to_prefix_len(Ipv4Addr::from(u32::from_be(msin.sin_addr.s_addr)))
                    } else {
                        24
                    };
                    push(ip, pfx);
                }
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(head);
    }
}

#[cfg(target_os = "android")]
fn collect_os_lan_ipv4_subnets(mut push: impl FnMut(Ipv4Addr, u8)) {
    unsafe {
        unsafe extern "C" {
            fn dlsym(
                handle: *mut std::ffi::c_void,
                symbol: *const std::ffi::c_char,
            ) -> *mut std::ffi::c_void;
        }
        #[cfg(target_pointer_width = "64")]
        let rtld_default = std::ptr::null_mut();
        #[cfg(target_pointer_width = "32")]
        let rtld_default = usize::MAX as *mut std::ffi::c_void;

        let get_sym = dlsym(rtld_default, c"getifaddrs".as_ptr());
        let free_sym = dlsym(rtld_default, c"freeifaddrs".as_ptr());
        if get_sym.is_null() || free_sym.is_null() {
            return;
        }
        type GetIfAddrsFn = unsafe extern "C" fn(*mut *mut libc::ifaddrs) -> libc::c_int;
        type FreeIfAddrsFn = unsafe extern "C" fn(*mut libc::ifaddrs);
        let get_fn: GetIfAddrsFn = std::mem::transmute(get_sym);
        let free_fn: FreeIfAddrsFn = std::mem::transmute(free_sym);

        let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
        if get_fn(&mut head) != 0 || head.is_null() {
            return;
        }
        let mut cur = head;
        while !cur.is_null() {
            let ifa = &*cur;
            let flags = ifa.ifa_flags as i32;
            if (flags & libc::IFF_UP) != 0
                && (flags & libc::IFF_LOOPBACK) == 0
                && !ifa.ifa_addr.is_null()
                && i32::from((*ifa.ifa_addr).sa_family) == libc::AF_INET
            {
                let skip = !ifa.ifa_name.is_null()
                    && std::ffi::CStr::from_ptr(ifa.ifa_name)
                        .to_str()
                        .is_ok_and(crate::phys_net::is_tunnel_or_vpn_interface_name);
                if !skip {
                    let sin = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                    let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                    let pfx = if !ifa.ifa_netmask.is_null()
                        && i32::from((*ifa.ifa_netmask).sa_family) == libc::AF_INET
                    {
                        let msin = &*(ifa.ifa_netmask as *const libc::sockaddr_in);
                        netmask_to_prefix_len(Ipv4Addr::from(u32::from_be(msin.sin_addr.s_addr)))
                    } else {
                        24
                    };
                    push(ip, pfx);
                }
            }
            cur = ifa.ifa_next;
        }
        free_fn(head);
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "android", target_vendor = "apple")))]
fn collect_os_lan_ipv4_subnets(_push: impl FnMut(Ipv4Addr, u8)) {}

#[cfg(any(target_os = "linux", target_vendor = "apple"))]
fn collect_os_overlay_ipv4_subnets(mut push: impl FnMut(Ipv4Addr, u8)) {
    unsafe {
        let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut head) != 0 || head.is_null() {
            return;
        }
        let mut cur = head;
        while !cur.is_null() {
            let ifa = &*cur;
            let flags = ifa.ifa_flags as i32;
            if (flags & libc::IFF_UP) != 0
                && (flags & libc::IFF_LOOPBACK) == 0
                && !ifa.ifa_addr.is_null()
                && i32::from((*ifa.ifa_addr).sa_family) == libc::AF_INET
            {
                let is_overlay = !ifa.ifa_name.is_null()
                    && std::ffi::CStr::from_ptr(ifa.ifa_name)
                        .to_str()
                        .is_ok_and(|name| {
                            crate::phys_net::is_overlay_interface_name(name)
                                && !crate::phys_net::is_blocked_virtual_interface_name(name)
                        });
                if is_overlay {
                    let sin = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                    let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                    let pfx = if !ifa.ifa_netmask.is_null()
                        && i32::from((*ifa.ifa_netmask).sa_family) == libc::AF_INET
                    {
                        let msin = &*(ifa.ifa_netmask as *const libc::sockaddr_in);
                        netmask_to_prefix_len(Ipv4Addr::from(u32::from_be(msin.sin_addr.s_addr)))
                    } else {
                        24
                    };
                    push(ip, pfx);
                }
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(head);
    }
}

#[cfg(target_os = "android")]
fn collect_os_overlay_ipv4_subnets(mut push: impl FnMut(Ipv4Addr, u8)) {
    unsafe {
        unsafe extern "C" {
            fn dlsym(
                handle: *mut std::ffi::c_void,
                symbol: *const std::ffi::c_char,
            ) -> *mut std::ffi::c_void;
        }
        #[cfg(target_pointer_width = "64")]
        let rtld_default = std::ptr::null_mut();
        #[cfg(target_pointer_width = "32")]
        let rtld_default = usize::MAX as *mut std::ffi::c_void;

        let get_sym = dlsym(rtld_default, c"getifaddrs".as_ptr());
        let free_sym = dlsym(rtld_default, c"freeifaddrs".as_ptr());
        if get_sym.is_null() || free_sym.is_null() {
            return;
        }
        type GetIfAddrsFn = unsafe extern "C" fn(*mut *mut libc::ifaddrs) -> libc::c_int;
        type FreeIfAddrsFn = unsafe extern "C" fn(*mut libc::ifaddrs);
        let get_fn: GetIfAddrsFn = std::mem::transmute(get_sym);
        let free_fn: FreeIfAddrsFn = std::mem::transmute(free_sym);

        let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
        if get_fn(&mut head) != 0 || head.is_null() {
            return;
        }
        let mut cur = head;
        while !cur.is_null() {
            let ifa = &*cur;
            let flags = ifa.ifa_flags as i32;
            if (flags & libc::IFF_UP) != 0
                && (flags & libc::IFF_LOOPBACK) == 0
                && !ifa.ifa_addr.is_null()
                && i32::from((*ifa.ifa_addr).sa_family) == libc::AF_INET
            {
                let is_overlay = !ifa.ifa_name.is_null()
                    && std::ffi::CStr::from_ptr(ifa.ifa_name)
                        .to_str()
                        .is_ok_and(|name| {
                            crate::phys_net::is_overlay_interface_name(name)
                                && !crate::phys_net::is_blocked_virtual_interface_name(name)
                        });
                if is_overlay {
                    let sin = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                    let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                    let pfx = if !ifa.ifa_netmask.is_null()
                        && i32::from((*ifa.ifa_netmask).sa_family) == libc::AF_INET
                    {
                        let msin = &*(ifa.ifa_netmask as *const libc::sockaddr_in);
                        netmask_to_prefix_len(Ipv4Addr::from(u32::from_be(msin.sin_addr.s_addr)))
                    } else {
                        24
                    };
                    push(ip, pfx);
                }
            }
            cur = ifa.ifa_next;
        }
        free_fn(head);
    }
}

#[cfg(windows)]
fn collect_os_overlay_ipv4_subnets(mut push: impl FnMut(Ipv4Addr, u8)) {
    // On Windows, SIO_GET_INTERFACE_LIST does not expose interface names; collect
    // RFC 6598 100.64.0.0/10 Tailscale/overlay addresses while excluding Fake-IP & EasyTier.
    collect_os_lan_ipv4_subnets(|ip, pfx| {
        let o = ip.octets();
        if o[0] == 100 && (64..=127).contains(&o[1]) {
            push(ip, pfx.min(10));
        }
    });
}

#[cfg(not(any(windows, target_os = "linux", target_os = "android", target_vendor = "apple")))]
fn collect_os_overlay_ipv4_subnets(_push: impl FnMut(Ipv4Addr, u8)) {}

/// Enumerates active local third-party overlay IPv4 `(Ipv4Addr, prefix_len)` subnets
/// (e.g., Tailscale `100.64.0.0/10`, WireGuard, ZeroTier) while excluding Clash Fake-IP
/// (`198.18.0.0/15`), synthetic tunnels (`198.19.254.0/24`), and EasyTier (`10.144/16`, `10.126/16`).
pub fn enumerate_local_overlay_ipv4_subnets() -> Vec<(Ipv4Addr, u8)> {
    let mut out: Vec<(Ipv4Addr, u8)> = Vec::new();
    collect_os_overlay_ipv4_subnets(|v4, pfx| {
        let o = v4.octets();
        if v4.is_loopback()
            || v4.is_unspecified()
            || v4.is_link_local()
            || v4.is_multicast()
            || v4.is_broadcast()
            || crate::net_policy::VspSyntheticFirewallPolicy::is_rfc2544_fake_ip(IpAddr::V4(v4))
            || crate::net_policy::VspSyntheticFirewallPolicy::is_os_forbidden_synthetic_ip(
                IpAddr::V4(v4),
            )
            || crate::net_policy::VspSyntheticFirewallPolicy::is_synthetic_tunnel_ip(IpAddr::V4(
                v4,
            ))
            || (o[0] == 10 && (o[1] == 144 || o[1] == 126))
        {
            return;
        }
        // Tailscale commonly assigns /32 to tailscale0/utun* even though tailnet peers share 100.64.0.0/10.
        let norm_pfx = if o[0] == 100 && (64..=127).contains(&o[1]) {
            pfx.min(10)
        } else {
            pfx.clamp(8, 30)
        };
        if !out.iter().any(|&(existing, _)| existing == v4) {
            out.push((v4, norm_pfx));
        }
    });
    out
}

/// Invalidates the process-wide local LAN IPv4 subnet cache so the next lookup
/// probes fresh OS interfaces immediately (for example, after network handover).
pub fn invalidate_local_lan_subnet_cache() {
    LOCAL_LAN_SUBNET_CACHE.invalidate();
}

fn probe_local_lan_ipv4_subnets_uncached() -> Vec<(Ipv4Addr, u8)> {
    let mut candidates: Vec<(i32, Ipv4Addr, u8)> = Vec::new();
    let mut push_v4 = |v4: Ipv4Addr, pfx: u8| {
        let sc = score_lan_ipv4(v4);
        if sc > 0 && !candidates.iter().any(|(_, existing, _)| *existing == v4) {
            candidates.push((sc, v4, pfx.clamp(8, 30)));
        }
    };

    collect_os_lan_ipv4_subnets(&mut push_v4);

    for probe in [
        "192.168.1.1:47998",
        "192.168.0.1:47998",
        "192.168.31.1:47998",
        "192.168.43.1:47998",
        "192.168.137.1:47998",
        "10.0.0.1:47998",
        "172.16.0.1:47998",
        "172.20.10.1:47998",
    ] {
        if let Ok(sock) = UdpSocket::bind("0.0.0.0:0")
            && sock.connect(probe).is_ok()
            && let Ok(local) = sock.local_addr()
            && let IpAddr::V4(v4) = local.ip()
        {
            push_v4(v4, 24);
        }
    }

    if let Ok(host) = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME"))
        && !host.trim().is_empty()
        && let Ok(addrs) = (host.trim(), 0u16).to_socket_addrs()
    {
        for sa in addrs {
            if let IpAddr::V4(v4) = sa.ip() {
                push_v4(v4, 24);
            }
        }
    }

    candidates.sort_by(|a, b| b.0.cmp(&a.0));
    candidates.into_iter().map(|(_, ip, pfx)| (ip, pfx)).collect()
}

fn with_cached_local_lan_ipv4_subnets<R>(read: impl FnOnce(&[(Ipv4Addr, u8)]) -> R) -> R {
    LOCAL_LAN_SUBNET_CACHE.with_subnets(false, probe_local_lan_ipv4_subnets_uncached, read)
}

/// Enumerates physical non-TUN LAN `(Ipv4Addr, prefix_len)` subnets sorted best-first,
/// discovering active hotspot subnets (`172.16..31.x.x`, `172.20.10.x/28`, `192.168.43/137.x`)
/// even when Clash/Mihomo TUN (`198.18.0.0/15`) or Android VPN owns the system default route.
/// Reuses a process-wide 2-second TTL snapshot to avoid synchronous OS probes on hot paths.
pub fn enumerate_local_lan_ipv4_subnets() -> Vec<(Ipv4Addr, u8)> {
    with_cached_local_lan_ipv4_subnets(|subnets| subnets.to_vec())
}

/// Returns `true` iff `peer_ip` belongs to any active physical local LAN / hotspot IPv4 subnet.
pub fn local_lan_contains_ipv4(peer_ip: Ipv4Addr) -> bool {
    if score_lan_ipv4(peer_ip) <= 0 {
        return false;
    }
    let peer_u32 = u32::from_be_bytes(peer_ip.octets());
    with_cached_local_lan_ipv4_subnets(|subnets| {
        subnets.iter().any(|&(net, pfx)| {
            let p = pfx.clamp(8, 30);
            let mask = u32::MAX << (32 - p);
            (peer_u32 & mask) == (u32::from_be_bytes(net.octets()) & mask)
        })
    })
}

/// Enumerates physical non-Clash-TUN LAN IPv4 addresses sorted best-first (`192.168.x.x` > `10.x.x.x`).
pub fn enumerate_local_lan_ipv4s() -> Vec<Ipv4Addr> {
    with_cached_local_lan_ipv4_subnets(|subnets| subnets.iter().map(|&(ip, _)| ip).collect())
}

/// Detects the primary outbound physical LAN IPv4 address without picking Clash TUN (`198.18.0.0/15`).
pub fn detect_primary_lan_ipv4() -> Option<Ipv4Addr> {
    enumerate_local_lan_ipv4s().into_iter().next()
}

/// Computes a zero-traffic local interface & default-route signature (`0` when completely offline).
/// Changes immediately whenever the host or controller switches Wi-Fi, Ethernet, Hotspot, cellular, or VPN.
pub fn outbound_route_signature() -> u64 {
    use std::hash::{Hash, Hasher};
    let mut lan_ips: Vec<Ipv4Addr> = LOCAL_LAN_SUBNET_CACHE.with_subnets(
        true,
        probe_local_lan_ipv4_subnets_uncached,
        |subnets| subnets.iter().map(|&(ip, _)| ip).collect(),
    );
    lan_ips.sort_unstable();
    let mut default_locals: Vec<IpAddr> = Vec::with_capacity(2);
    for (bind_sa, target_sa) in [
        ("0.0.0.0:0", "1.1.1.1:47999"),
        ("[::]:0", "[2606:4700:4700::1111]:47999"),
    ] {
        if let Ok(sock) = UdpSocket::bind(bind_sa)
            && sock.connect(target_sa).is_ok()
            && let Ok(local) = sock.local_addr()
            && !local.ip().is_unspecified()
            && !local.ip().is_loopback()
        {
            default_locals.push(local.ip().to_canonical());
        }
    }
    if lan_ips.is_empty() && default_locals.is_empty() {
        return 0;
    }
    let mut hasher = std::hash::DefaultHasher::new();
    (&lan_ips, &default_locals).hash(&mut hasher);
    hasher.finish().max(1)
}

pub fn discover_lan_hosts(timeout: Duration) -> Vec<DiscoveredLanHost> {
    discover_lan_hosts_on_port(VSP_LAN_BEACON_PORT, timeout)
}

pub fn discover_lan_hosts_on_port(beacon_port: u16, timeout: Duration) -> Vec<DiscoveredLanHost> {
    let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else {
        return Vec::new();
    };
    let _ = sock.set_broadcast(true);
    let _ = sock.set_read_timeout(Some(Duration::from_millis(20)));

    let mut targets = vec![SocketAddr::from((Ipv4Addr::LOCALHOST, beacon_port))];

    let lan_subnets = enumerate_local_lan_ipv4_subnets();
    if lan_subnets.is_empty() {
        targets.push(SocketAddr::from((VSP_LAN_MULTICAST_V4, beacon_port)));
    }
    let mut mesh_lan_unicast: Vec<SocketAddr> = Vec::new();
    if beacon_port == VSP_LAN_BEACON_PORT
        && let Some(pipe) = crate::transport_ula::default_client_tunnel()
    {
        for pid in pipe.reachable_peers() {
            if let Some(peer_lan) = pipe.peer_underlay_lan_ipv4(pid)
                && score_lan_ipv4(peer_lan) > 0
            {
                let sa = SocketAddr::from((peer_lan, beacon_port));
                if !mesh_lan_unicast.contains(&sa) {
                    mesh_lan_unicast.push(sa);
                }
            }
        }
    }
    let mut iface_socks: Vec<UdpSocket> = Vec::new();
    for &(lan_ip, pfx) in &lan_subnets {
        let o = lan_ip.octets();
        let bcast24 = SocketAddr::from((Ipv4Addr::new(o[0], o[1], o[2], 255), beacon_port));
        let mask = u32::MAX << (32 - pfx.clamp(8, 30));
        let exact_bcast = SocketAddr::from((
            Ipv4Addr::from(u32::from_be_bytes(o) | !mask),
            beacon_port,
        ));
        let self_sa = SocketAddr::from((lan_ip, beacon_port));
        if !targets.contains(&self_sa) {
            targets.push(self_sa);
        }
        // Bind strictly to physical LAN NIC IP so broadcast/multicast/unicast never enters Clash/Mihomo TUN default route.
        if let Ok(if_sock) = UdpSocket::bind((lan_ip, 0)) {
            let _ = if_sock.set_broadcast(true);
            let _ = if_sock.set_nonblocking(true);
            let _ = if_sock.send_to(VSP_DISCOVER_MAGIC, exact_bcast);
            if exact_bcast != bcast24 {
                let _ = if_sock.send_to(VSP_DISCOVER_MAGIC, bcast24);
            }
            let _ = if_sock.send_to(
                VSP_DISCOVER_MAGIC,
                SocketAddr::from((VSP_LAN_MULTICAST_V4, beacon_port)),
            );
            for &uni in &mesh_lan_unicast {
                let _ = if_sock.send_to(VSP_DISCOVER_MAGIC, uni);
            }
            iface_socks.push(if_sock);
        }
    }
    for uni in mesh_lan_unicast {
        if !targets.contains(&uni) {
            targets.push(uni);
        }
    }

    let started = Instant::now();
    for t in &targets {
        let _ = sock.send_to(VSP_DISCOVER_MAGIC, t);
    }

    let mut by_fp: HashMap<String, DiscoveredLanHost> = HashMap::new();
    let mut ingest_packet = |raw: &[u8], src: SocketAddr, rtt_ms: u32| {
        let Ok(ann) = serde_json::from_slice::<LanHostAnnouncement>(raw) else {
            return;
        };
        if ann.magic != VSP_ANNOUNCE_MAGIC
            || ann.ed25519_pubkey_hex.len() != 64
            || !ann.ed25519_pubkey_hex.chars().all(|c| c.is_ascii_hexdigit())
            || !(1024..=65534).contains(&ann.quic_port)
        {
            return;
        }
        let fp_key = ann.ed25519_pubkey_hex.to_ascii_lowercase();
        let src_ip = src.ip();
        let is_tun_v4 = matches!(src_ip, IpAddr::V4(v4) if v4.octets()[0] == 198 && (v4.octets()[1] == 18 || v4.octets()[1] == 19));
        let endpoint = match src_ip {
            IpAddr::V4(v4) => format!("{v4}:{}", ann.quic_port),
            IpAddr::V6(v6) => format!("[{v6}]:{}", ann.quic_port),
        };
        let candidate = DiscoveredLanHost {
            announcement: ann,
            source_ip: src_ip,
            endpoint,
            rtt_ms,
        };
        match by_fp.get(&fp_key) {
            Some(existing)
                if !existing.source_ip.is_loopback() && (src_ip.is_loopback() || is_tun_v4) => {}
            _ => {
                by_fp.insert(fp_key, candidate);
            }
        }
    };

    let mut buf = [0u8; 2048];
    while started.elapsed() < timeout {
        for if_sock in &iface_socks {
            while let Ok((len, src)) = if_sock.recv_from(&mut buf) {
                let rtt_ms = (started.elapsed().as_millis() as u32).max(1);
                ingest_packet(&buf[..len], src, rtt_ms);
            }
        }
        if let Ok((len, src)) = sock.recv_from(&mut buf) {
            let rtt_ms = (started.elapsed().as_millis() as u32).max(1);
            ingest_packet(&buf[..len], src, rtt_ms);
        }
    }

    let mut out: Vec<DiscoveredLanHost> = by_fp.into_values().collect();
    out.sort_by(|a, b| a.rtt_ms.cmp(&b.rtt_ms).then_with(|| a.endpoint.cmp(&b.endpoint)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lan_discovery_roundtrip_over_ephemeral_loopback_port() {
        let fp = "a1b2c3d4e5f60718293a4b5c6d7e8f90112233445566778899aabbccddeeff00";
        let responder = LanBeaconResponder::start_on_port(
            LanHostAnnouncement {
                magic: VSP_ANNOUNCE_MAGIC.into(),
                host_name: "Test-Vibepollo".into(),
                ed25519_pubkey_hex: fp.into(),
                quic_port: 47999,
                os_family: "windows".into(),
                gpu_encoder: "h264_nvenc".into(),
                max_resolution: "1920x1080".into(),
                max_fps: 120,
                hdr10_capable: false,
                virtual_display_capable: true,
                virtual_display_driver_ready: true,
            },
            0,
        )
        .expect("bind ephemeral beacon");
        let port = responder.local_port();
        let found = discover_lan_hosts_on_port(port, Duration::from_millis(160));
        assert!(
            found
                .iter()
                .any(|h| h.announcement.ed25519_pubkey_hex == fp && h.announcement.quic_port == 47999)
        );
    }

    #[test]
    fn physical_hotspot_subnets_bypass_tun_and_match_same_lan_peers() {
        assert_eq!(netmask_to_prefix_len(Ipv4Addr::new(255, 255, 255, 0)), 24);
        assert_eq!(netmask_to_prefix_len(Ipv4Addr::new(255, 255, 255, 240)), 28);
        assert_eq!(score_lan_ipv4(Ipv4Addr::new(198, 18, 0, 1)), 0);
        assert_eq!(score_lan_ipv4(Ipv4Addr::new(10, 144, 0, 2)), 0);
        assert!(score_lan_ipv4(Ipv4Addr::new(172, 28, 229, 34)) > 0);
        assert!(score_lan_ipv4(Ipv4Addr::new(172, 20, 10, 3)) > 0);
        assert!(!local_lan_contains_ipv4(Ipv4Addr::new(198, 18, 0, 1)));
        assert!(!local_lan_contains_ipv4(Ipv4Addr::new(8, 8, 8, 8)));
        for (ip, pfx) in enumerate_local_lan_ipv4_subnets() {
            assert!((8..=30).contains(&pfx));
            assert!(local_lan_contains_ipv4(ip));
        }
    }

    #[test]
    fn local_lan_subnet_cache_hits_ttl_and_refreshes_on_invalidation_and_route_signature() {
        // Own the cache and the simulated OS probe, so concurrent network
        // tests cannot perturb exact call counts or consume a mock snapshot.
        let cache = LanSubnetCache::default();
        let probes = std::cell::Cell::new(0);
        let probe = || {
            probes.set(probes.get() + 1);
            vec![(Ipv4Addr::new(192, 168, 1, 50), 24)]
        };
        let lookup = |force| cache.with_subnets(force, probe, |s| s.len());
        for _ in 0..1000 {
            assert_eq!(lookup(false), 1);
        }
        assert_eq!(probes.get(), 1);
        cache.invalidate();
        assert_eq!(lookup(false), 1);
        assert_eq!(probes.get(), 2);
        assert_eq!(lookup(true), 1);
        assert_eq!(lookup(false), 1);
        assert_eq!(probes.get(), 3);
        cache.current.store(Arc::new(Some(CachedLanSubnets {
            subnets: Vec::new(),
            refreshed_at: Instant::now() - LOCAL_LAN_SUBNET_CACHE_TTL,
            generation: cache.generation.load(Ordering::Acquire),
        })));
        assert_eq!(lookup(false), 1);
        assert_eq!(probes.get(), 4);

        let changed = cache.with_subnets(true, || {
            cache.invalidate();
            probe()
        }, |s| s.len());
        assert_eq!(changed, 0);
        assert_eq!(lookup(false), 1);
        assert_eq!(probes.get(), 6);

        let before = lan_cache_generation();
        crate::nat_rendezvous::invalidate_observations();
        assert_ne!(lan_cache_generation(), before);
    }

    #[test]
    #[ignore]
    fn bench_local_lan_contains_ipv4_1000_calls() {
        invalidate_local_lan_subnet_cache();
        let probe_ip = Ipv4Addr::new(192, 168, 1, 50);
        let started = Instant::now();
        let mut hits = 0usize;
        for _ in 0..1000 {
            if local_lan_contains_ipv4(probe_ip) {
                hits += 1;
            }
        }
        let elapsed = started.elapsed();
        println!(
            "BENCH local_lan_contains_ipv4 x1000: total={:?} ({:.3} us/call), hits={hits}",
            elapsed,
            elapsed.as_secs_f64() * 1_000_000.0 / 1000.0
        );
    }
}
