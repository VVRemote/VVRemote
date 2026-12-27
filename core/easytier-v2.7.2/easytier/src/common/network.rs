#[cfg(not(mobile))]
use std::collections::HashMap;
use std::net::IpAddr;
#[cfg(any(target_os = "windows", test))]
use std::sync::{Arc, RwLock};
#[cfg(any(target_os = "windows", test))]
use std::time::{Duration, Instant};

use network_interface::NetworkInterface;
#[cfg(not(target_os = "android"))]
use network_interface::NetworkInterfaceConfig;

#[cfg(target_os = "android")]
pub(crate) mod android;

use crate::proto::peer_rpc::GetIpListResponse;

use super::netns::NetNS;

fn is_virtual_or_tunnel_iface_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if lower.is_empty() || lower == "lo" || lower == "lo0" || lower == "bridge0" {
        return true;
    }
    const REJECT_PREFIXES: &[&str] = &[
        "tun",
        "tap",
        "utun",
        "ppp",
        "ipsec",
        "gif",
        "stf",
        "wg",
        "tailscale",
        "zt",
        "easytier",
        "mihomo",
        "clash",
        "sing",
        "awdl",
        "llw",
        "anpi",
        "docker",
        "br-",
        "veth",
        "virbr",
        "vboxnet",
        "vmnet",
        "vmenet",
        "dummy",
        "epdg",
        "rmnet_ims",
    ];
    REJECT_PREFIXES.iter().any(|p| lower.starts_with(p))
}

pub(crate) fn is_advertisable_underlay_ipv4(ip: std::net::Ipv4Addr) -> bool {
    if ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_link_local()
    {
        return false;
    }
    let o = ip.octets();
    // Reject RFC 2544 / Mihomo / Clash / Surge Fake-IP (198.18.0.0/15),
    // EasyTier overlay subnets (10.144.0.0/16, 10.126.0.0/16), and CGNAT/Tailscale (100.64.0.0/10).
    if o[0] == 198 && (o[1] & 0xfe) == 18 {
        return false;
    }
    if o[0] == 10 && (o[1] == 144 || o[1] == 126) {
        return false;
    }
    if o[0] == 100 && (o[1] & 0xc0) == 64 {
        return false;
    }
    true
}

pub(crate) fn is_advertisable_underlay_ipv6(v6: std::net::Ipv6Addr) -> bool {
    if v6.is_loopback() || v6.is_unspecified() || v6.is_multicast() || v6.is_unicast_link_local() {
        return false;
    }
    let seg = v6.segments();
    // Reject VSP/1 ULA overlay fd56:5350::/32.
    !(seg[0] == 0xfd56 && seg[1] == 0x5350)
}

#[cfg(not(mobile))]
#[derive(Clone, Copy, Debug, Default)]
struct InterfaceState {
    is_point_to_point: bool,
    is_loopback: bool,
    is_up: bool,
    #[cfg(target_os = "linux")]
    is_lower_up: bool,
}

#[cfg(any(
    all(target_os = "linux", not(target_env = "ohos")),
    all(target_os = "macos", not(feature = "macos-ne")),
    target_os = "freebsd"
))]
fn collect_interface_states() -> HashMap<String, InterfaceState> {
    let mut states = HashMap::new();
    if let Ok(interfaces) = nix::ifaddrs::getifaddrs() {
        use nix::net::if_::InterfaceFlags;

        for interface in interfaces {
            let flags = interface.flags;
            #[cfg(target_os = "linux")]
            let is_lower_up = flags.contains(InterfaceFlags::IFF_LOWER_UP);
            states.insert(
                interface.interface_name,
                InterfaceState {
                    is_point_to_point: flags.contains(InterfaceFlags::IFF_POINTOPOINT),
                    is_loopback: flags.contains(InterfaceFlags::IFF_LOOPBACK),
                    is_up: flags.contains(InterfaceFlags::IFF_UP),
                    #[cfg(target_os = "linux")]
                    is_lower_up,
                },
            );
        }
    }
    states
}

#[cfg(not(mobile))]
#[cfg(not(any(
    all(target_os = "linux", not(target_env = "ohos")),
    all(target_os = "macos", not(feature = "macos-ne")),
    target_os = "freebsd"
)))]
fn collect_interface_states() -> HashMap<String, InterfaceState> {
    HashMap::new()
}

#[cfg(any(target_os = "freebsd", target_os = "windows"))]
fn has_nonzero_mac(iface: &NetworkInterface) -> bool {
    iface.mac_addr.as_deref().is_some_and(|mac| {
        let mut octets = mac.split([':', '-']);
        let mut nonzero = false;
        for _ in 0..6 {
            let Some(value) = octets
                .next()
                .and_then(|octet| u8::from_str_radix(octet, 16).ok())
            else {
                return false;
            };
            nonzero |= value != 0;
        }
        octets.next().is_none() && nonzero
    })
}

#[allow(dead_code)]
pub(crate) fn ip_mask_to_prefix(mask: IpAddr) -> Result<u8, ()> {
    match mask {
        IpAddr::V4(mask) => {
            let raw = u32::from(mask);
            let prefix = raw.leading_ones() as u8;
            let expected = if prefix == 0 {
                0
            } else {
                u32::MAX << (32 - prefix)
            };
            (raw == expected).then_some(prefix).ok_or(())
        }
        IpAddr::V6(mask) => {
            let raw = u128::from(mask);
            let prefix = raw.leading_ones() as u8;
            let expected = if prefix == 0 {
                0
            } else {
                u128::MAX << (128 - prefix)
            };
            (raw == expected).then_some(prefix).ok_or(())
        }
    }
}

#[cfg(not(mobile))]
struct InterfaceFilter {
    iface: NetworkInterface,
    state: InterfaceState,
}

#[cfg(not(mobile))]
fn interface_state(
    iface: &NetworkInterface,
    states: &HashMap<String, InterfaceState>,
) -> InterfaceState {
    states.get(&iface.name).copied().unwrap_or(InterfaceState {
        is_loopback: iface.internal,
        is_up: true,
        #[cfg(target_os = "linux")]
        is_lower_up: true,
        ..Default::default()
    })
}

#[cfg(all(target_os = "linux", not(target_env = "ohos")))]
impl InterfaceFilter {
    async fn is_tun_tap_device(&self) -> bool {
        let path = format!("/sys/class/net/{}/tun_flags", self.iface.name);
        tokio::fs::metadata(&path).await.is_ok()
    }

    async fn has_valid_ip(&self) -> bool {
        self.iface.addr.iter().map(|ip| ip.ip()).any(|ip| match ip {
            IpAddr::V4(v4) => is_advertisable_underlay_ipv4(v4),
            IpAddr::V6(v6) => is_advertisable_underlay_ipv6(v6),
        })
    }

    async fn filter_iface(&self) -> bool {
        tracing::trace!(
            "filter linux iface: {:?}, is_point_to_point: {}, is_loopback: {}, is_up: {}, is_lower_up: {}, is_tun: {}, has_valid_ip: {}",
            self.iface,
            self.state.is_point_to_point,
            self.state.is_loopback,
            self.state.is_up,
            self.state.is_lower_up,
            self.is_tun_tap_device().await,
            self.has_valid_ip().await
        );

        !self.state.is_point_to_point
            && !self.state.is_loopback
            && self.state.is_up
            && self.state.is_lower_up
            && !is_virtual_or_tunnel_iface_name(&self.iface.name)
            && !self.is_tun_tap_device().await
            && self.has_valid_ip().await
    }
}

#[cfg(any(
    all(target_os = "macos", not(feature = "macos-ne")),
    target_os = "freebsd"
))]
impl InterfaceFilter {
    #[cfg(all(target_os = "macos", not(feature = "macos-ne")))]
    async fn is_interface_physical(&self) -> bool {
        let name = self.iface.name.trim();
        if is_virtual_or_tunnel_iface_name(name) {
            return false;
        }
        let has_usable_ip = self.iface.addr.iter().map(|a| a.ip()).any(|ip| match ip {
            IpAddr::V4(v4) => is_advertisable_underlay_ipv4(v4),
            IpAddr::V6(v6) => is_advertisable_underlay_ipv6(v6),
        });
        if !has_usable_ip {
            return false;
        }
        // Physical Wi-Fi/Ethernet/USB (`en*`) plus macOS Personal Hotspot (`bridge100`, `ap*`).
        name.starts_with("en")
            || name == "bridge100"
            || name.starts_with("ap")
            || (name.starts_with("bridge") && name != "bridge0")
    }

    #[cfg(target_os = "freebsd")]
    async fn is_interface_physical(&self) -> bool {
        !is_virtual_or_tunnel_iface_name(&self.iface.name) && has_nonzero_mac(&self.iface)
    }

    async fn filter_iface(&self) -> bool {
        !self.state.is_point_to_point
            && !self.state.is_loopback
            && self.state.is_up
            && self.is_interface_physical().await
    }
}

#[cfg(target_os = "windows")]
impl InterfaceFilter {
    async fn filter_iface(&self) -> bool {
        tracing::debug!(
            "iface_name: {:?}, p2p: {:?}, is_up: {:?}, iface: {:?}",
            self.iface.name,
            self.state.is_point_to_point,
            self.state.is_up,
            self.iface
        );
        !self.state.is_point_to_point
            && !self.state.is_loopback
            && !is_virtual_or_tunnel_iface_name(&self.iface.name)
            && self.iface.addr.iter().map(|ip| ip.ip()).any(|ip| match ip {
                IpAddr::V4(v4) => is_advertisable_underlay_ipv4(v4),
                IpAddr::V6(v6) => is_advertisable_underlay_ipv6(v6),
            })
            && has_nonzero_mac(&self.iface)
    }
}

pub async fn local_ipv4() -> std::io::Result<std::net::Ipv4Addr> {
    let socket = tokio::net::UdpSocket::bind("0.0.0.0:0").await?;
    socket.connect("8.8.8.8:80").await?;
    let addr = socket.local_addr()?;
    match addr.ip() {
        std::net::IpAddr::V4(ip) => Ok(ip),
        std::net::IpAddr::V6(_) => Err(std::io::Error::new(
            std::io::ErrorKind::AddrNotAvailable,
            "no ipv4 address",
        )),
    }
}

pub async fn local_ipv6() -> std::io::Result<std::net::Ipv6Addr> {
    let socket = tokio::net::UdpSocket::bind("[::]:0").await?;
    socket
        .connect("[2001:4860:4860:0000:0000:0000:0000:8888]:80")
        .await?;
    let addr = socket.local_addr()?;
    match addr.ip() {
        std::net::IpAddr::V6(ip) => Ok(ip),
        std::net::IpAddr::V4(_) => Err(std::io::Error::new(
            std::io::ErrorKind::AddrNotAvailable,
            "no ipv4 address",
        )),
    }
}

pub(crate) async fn collect_interfaces(net_ns: NetNS, filter: bool) -> Vec<NetworkInterface> {
    #[cfg(target_os = "linux")]
    {
        run_in_namespace(net_ns, move || async move {
            collect_interfaces_in_current_namespace(filter).await
        })
        .await
    }

    #[cfg(not(target_os = "linux"))]
    {
        let _g = net_ns.guard();
        collect_interfaces_in_current_namespace(filter).await
    }
}

/// The Windows bind path resolves an interface name and then its index
/// through full `NetworkInterface::show()` enumerations for every bind
/// candidate. With 10+ adapters (VMware / Hyper-V / APIPA leftovers are
/// common), one connect round turns into O(candidates) synchronous
/// enumerations on the async worker. Interfaces rarely change within a
/// connect round, so snapshots are reused for a short TTL.
/// Only use this cache for socket binding; interface configuration needs
/// fresh enumeration to observe adapter creation and replacement immediately.
#[cfg(target_os = "windows")]
pub(crate) fn get_interfaces_cached() -> Option<Arc<Vec<NetworkInterface>>> {
    static SNAPSHOT: InterfaceSnapshot = RwLock::new(None);
    get_or_refresh_interfaces(&SNAPSHOT, || NetworkInterface::show().ok())
}

#[cfg(any(target_os = "windows", test))]
type InterfaceSnapshot = RwLock<Option<(Instant, Arc<Vec<NetworkInterface>>)>>;

#[cfg(any(target_os = "windows", test))]
fn get_or_refresh_interfaces(
    snapshot: &InterfaceSnapshot,
    enumerate: impl FnOnce() -> Option<Vec<NetworkInterface>>,
) -> Option<Arc<Vec<NetworkInterface>>> {
    const SNAPSHOT_TTL: Duration = Duration::from_secs(1);
    if let Some((at, ifaces)) = snapshot.read().ok().and_then(|guard| guard.clone())
        && at.elapsed() < SNAPSHOT_TTL
    {
        return Some(ifaces);
    }

    // Recheck after acquiring the write lock: another caller may have refreshed
    // while we waited. Keep the lock during enumeration to coalesce refreshes.
    let mut snapshot = snapshot.write().ok()?;
    if let Some((at, ifaces)) = snapshot.as_ref()
        && at.elapsed() < SNAPSHOT_TTL
    {
        return Some(ifaces.clone());
    }
    let ifaces = Arc::new(enumerate()?);
    *snapshot = Some((Instant::now(), ifaces.clone()));
    Some(ifaces)
}

#[cfg(feature = "faketcp")]
fn convert_pnet_interface(iface: pnet_datalink::NetworkInterface) -> NetworkInterface {
    let internal = iface.is_loopback();
    let addr = iface
        .ips
        .into_iter()
        .filter_map(|network| match (network.ip(), network.mask()) {
            (IpAddr::V4(ip), IpAddr::V4(netmask)) => {
                Some(network_interface::Addr::V4(network_interface::V4IfAddr {
                    ip,
                    broadcast: None,
                    netmask: Some(netmask),
                }))
            }
            (IpAddr::V6(ip), IpAddr::V6(netmask)) => {
                Some(network_interface::Addr::V6(network_interface::V6IfAddr {
                    ip,
                    broadcast: None,
                    netmask: Some(netmask),
                }))
            }
            _ => None,
        })
        .collect();
    NetworkInterface {
        name: iface.name,
        addr,
        mac_addr: iface.mac.map(|mac| mac.to_string()),
        index: iface.index,
        internal,
    }
}

async fn collect_interfaces_in_current_namespace(filter: bool) -> Vec<NetworkInterface> {
    #[cfg(target_os = "android")]
    let ifaces = android::interfaces();
    #[cfg(not(target_os = "android"))]
    let ifaces = match NetworkInterface::show() {
        Ok(ifaces) => ifaces,
        Err(error) => {
            tracing::warn!(?error, "failed to enumerate network interfaces");
            #[cfg(feature = "faketcp")]
            {
                match std::panic::catch_unwind(pnet_datalink::interfaces) {
                    Ok(ifaces) => ifaces.into_iter().map(convert_pnet_interface).collect(),
                    Err(_) => {
                        tracing::error!(
                            "failed to enumerate network interfaces via network-interface and pnet"
                        );
                        return Vec::new();
                    }
                }
            }
            #[cfg(not(feature = "faketcp"))]
            return Vec::new();
        }
    };
    #[cfg(mobile)]
    {
        if !filter {
            return ifaces;
        }
        ifaces
            .into_iter()
            .filter(|iface| {
                !iface.internal
                    && !is_virtual_or_tunnel_iface_name(&iface.name)
                    && iface.addr.iter().map(|a| a.ip()).any(|ip| match ip {
                        IpAddr::V4(v4) => is_advertisable_underlay_ipv4(v4),
                        IpAddr::V6(v6) => is_advertisable_underlay_ipv6(v6),
                    })
            })
            .collect()
    }

    #[cfg(not(mobile))]
    {
        let states = collect_interface_states();
        let mut ret = vec![];
        for iface in ifaces {
            let f = InterfaceFilter {
                iface: iface.clone(),
                state: interface_state(&iface, &states),
            };

            if filter && !f.filter_iface().await {
                continue;
            }

            ret.push(iface);
        }

        ret
    }
}

#[cfg(target_os = "linux")]
async fn run_in_namespace<T, F, Fut>(net_ns: NetNS, operation: F) -> T
where
    T: Send + 'static,
    F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = T> + 'static,
{
    tokio::task::spawn_blocking(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build namespace-local runtime");
        net_ns.run(|| runtime.block_on(operation()))
    })
    .await
    .expect("namespace-local network operation panicked")
}

#[tracing::instrument(skip(net_ns))]
pub(crate) async fn collect_local_ip_addrs(net_ns: NetNS) -> GetIpListResponse {
    #[cfg(target_os = "linux")]
    {
        return run_in_namespace(net_ns, || async {
            collect_local_ip_addrs_in_current_namespace().await
        })
        .await;
    }

    #[cfg(not(target_os = "linux"))]
    {
        let _g = net_ns.guard();
        collect_local_ip_addrs_in_current_namespace().await
    }
}

async fn collect_local_ip_addrs_in_current_namespace() -> GetIpListResponse {
    let mut ret = GetIpListResponse::default();

    let ifaces = collect_interfaces_in_current_namespace(true).await;
    for iface in ifaces {
        if is_virtual_or_tunnel_iface_name(&iface.name) {
            continue;
        }
        for ip in iface.addr {
            let ip: std::net::IpAddr = ip.ip();
            if let std::net::IpAddr::V4(v4) = ip {
                if !is_advertisable_underlay_ipv4(v4) {
                    continue;
                }
                let encoded = v4.into();
                if !ret.interface_ipv4s.contains(&encoded) {
                    ret.interface_ipv4s.push(encoded);
                }
            }
        }
    }

    let ifaces = collect_interfaces_in_current_namespace(false).await;
    for iface in ifaces {
        if is_virtual_or_tunnel_iface_name(&iface.name) {
            continue;
        }
        for ip in iface.addr {
            let ip: std::net::IpAddr = ip.ip();
            if let std::net::IpAddr::V6(v6) = ip {
                if !is_advertisable_underlay_ipv6(v6) {
                    continue;
                }
                let encoded = v6.into();
                if !ret.interface_ipv6s.contains(&encoded) {
                    ret.interface_ipv6s.push(encoded);
                }
            }
        }
    }

    if let Ok(v4_addr) = local_ipv4().await {
        tracing::trace!("got local ipv4: {}", v4_addr);
        if is_advertisable_underlay_ipv4(v4_addr) && !ret.interface_ipv4s.contains(&v4_addr.into())
        {
            ret.interface_ipv4s.push(v4_addr.into());
        }
    }

    if let Ok(v6_addr) = local_ipv6().await {
        tracing::trace!("got local ipv6: {}", v6_addr);
        if is_advertisable_underlay_ipv6(v6_addr) && !ret.interface_ipv6s.contains(&v6_addr.into())
        {
            ret.interface_ipv6s.push(v6_addr.into());
        }
    }

    ret
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_contiguous_ip_masks_to_prefixes() {
        assert_eq!(
            ip_mask_to_prefix(IpAddr::V4("255.255.254.0".parse().unwrap())),
            Ok(23)
        );
        assert_eq!(
            ip_mask_to_prefix(IpAddr::V6("ffff:ffff:ffff:ffff::".parse().unwrap())),
            Ok(64)
        );
        assert_eq!(
            ip_mask_to_prefix(IpAddr::V4("255.0.255.0".parse().unwrap())),
            Err(())
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn namespace_operation_does_not_migrate_between_os_threads() {
        let (before, after) = run_in_namespace(NetNS::new(None), || async {
            let before = std::thread::current().id();
            tokio::task::yield_now().await;
            (before, std::thread::current().id())
        })
        .await;

        assert_eq!(before, after);
    }
}

#[cfg(test)]
mod interface_snapshot_tests {
    use super::*;
    use std::sync::{
        Barrier,
        atomic::{AtomicUsize, Ordering},
    };

    #[test]
    fn concurrent_refreshes_share_cold_and_expired_snapshots() {
        for initial in [
            None,
            Some((Instant::now() - Duration::from_secs(2), Arc::new(vec![]))),
        ] {
            let snapshot = InterfaceSnapshot::new(initial);
            let calls = AtomicUsize::new(0);
            let barrier = Barrier::new(8);
            let results = std::thread::scope(|scope| {
                let handles: Vec<_> = (0..8)
                    .map(|_| {
                        scope.spawn(|| {
                            barrier.wait();
                            get_or_refresh_interfaces(&snapshot, || {
                                calls.fetch_add(1, Ordering::SeqCst);
                                std::thread::sleep(Duration::from_millis(20));
                                Some(vec![])
                            })
                            .unwrap()
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|h| h.join().unwrap())
                    .collect::<Vec<_>>()
            });
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            for result in &results {
                assert!(Arc::ptr_eq(&results[0], result));
            }
        }
    }

    #[test]
    fn failed_refresh_is_retried_without_serving_expired_snapshot() {
        let snapshot = InterfaceSnapshot::new(Some((
            Instant::now() - Duration::from_secs(2),
            Arc::new(vec![]),
        )));
        assert!(get_or_refresh_interfaces(&snapshot, || None).is_none());
        let refreshed = get_or_refresh_interfaces(&snapshot, || Some(vec![])).unwrap();
        let cached =
            get_or_refresh_interfaces(&snapshot, || panic!("cache should be fresh")).unwrap();
        assert!(Arc::ptr_eq(&refreshed, &cached));
    }
}
