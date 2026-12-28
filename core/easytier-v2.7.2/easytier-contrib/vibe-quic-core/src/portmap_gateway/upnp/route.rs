//! UPnP trusts the configured IPv4 default router, never a guessed .1 or .254.
use super::super::is_virtual_tun_or_fakeip_v4;
use std::net::Ipv4Addr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct LanGateway {
    pub(super) local: Ipv4Addr,
    pub(super) router: Ipv4Addr,
}

impl LanGateway {
    pub(super) fn current() -> Option<Self> {
        let router = default_gateway()?;
        Self::on_lan(
            router,
            &crate::lan_discovery::enumerate_local_lan_ipv4_subnets(),
        )
    }

    pub(super) fn on_lan(router: Ipv4Addr, subnets: &[(Ipv4Addr, u8)]) -> Option<Self> {
        if !router.is_private()
            || is_virtual_tun_or_fakeip_v4(router)
            || subnets.iter().any(|&(ip, _)| router == ip)
        {
            return None;
        }
        subnets
            .iter()
            .copied()
            .filter(|&(ip, prefix)| {
                if !(8..=30).contains(&prefix)
                    || !ip.is_private()
                    || is_virtual_tun_or_fakeip_v4(ip)
                {
                    return false;
                }
                let mask = u32::MAX << (32 - prefix);
                let network = ip.to_bits() & mask;
                let addr = router.to_bits();
                addr > network && addr < (network | !mask)
            })
            .max_by_key(|&(_, prefix)| prefix)
            .map(|(local, _)| Self { local, router })
    }
}

#[cfg(windows)]
fn default_gateway() -> Option<Ipv4Addr> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetBestRoute, MIB_IPFORWARDROW, MIB_IPROUTE_TYPE_INDIRECT,
    };
    let mut row = std::mem::MaybeUninit::<MIB_IPFORWARDROW>::uninit();
    // SAFETY: IP Helper fills this row on success. Both route-type union members are integers.
    let route = unsafe {
        if GetBestRoute(0, 0, row.as_mut_ptr()) != 0 {
            return None;
        }
        let route = row.assume_init();
        if route.Anonymous1.ForwardType != MIB_IPROUTE_TYPE_INDIRECT {
            return None;
        }
        route
    };
    (route.dwForwardDest == 0 && route.dwForwardMask == 0)
        .then(|| Ipv4Addr::from(route.dwForwardNextHop.to_ne_bytes()))
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn default_gateway() -> Option<Ipv4Addr> {
    // The port mapper may run in a thread-specific network namespace.
    linux_gateway(&std::fs::read_to_string("/proc/thread-self/net/route").ok()?)
}

#[cfg(any(target_os = "linux", target_os = "android", test))]
pub(super) fn linux_gateway(routes: &str) -> Option<Ipv4Addr> {
    const UP_GATEWAY: u32 = 0x3;
    const REJECT: u32 = 0x200;
    routes
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_ascii_whitespace();
            let destination = u32::from_str_radix(fields.nth(1)?, 16).ok()?;
            let next_hop = u32::from_str_radix(fields.next()?, 16).ok()?;
            let flags = u32::from_str_radix(fields.next()?, 16).ok()?;
            let metric = fields.nth(2)?.parse::<u32>().ok()?;
            let mask = u32::from_str_radix(fields.next()?, 16).ok()?;
            (destination == 0
                && mask == 0
                && next_hop != 0
                && flags & (UP_GATEWAY | REJECT) == UP_GATEWAY)
                .then(|| (metric, Ipv4Addr::from(next_hop.to_ne_bytes())))
        })
        .min_by_key(|&(metric, _)| metric)
        .map(|(_, router)| router)
}

#[cfg(target_os = "macos")]
fn default_gateway() -> Option<Ipv4Addr> {
    let output = std::process::Command::new("/sbin/route")
        .args(["-n", "get", "-inet", "default"])
        .env("LC_ALL", "C")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    macos_gateway(std::str::from_utf8(&output.stdout).ok()?)
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn macos_gateway(route: &str) -> Option<Ipv4Addr> {
    route
        .lines()
        .find_map(|line| line.trim().strip_prefix("gateway:"))?
        .trim()
        .parse()
        .ok()
}

#[cfg(not(any(
    windows,
    target_os = "linux",
    target_os = "android",
    target_os = "macos"
)))]
fn default_gateway() -> Option<Ipv4Addr> {
    None
}
