//! Android may supply address records without an interface name. Never
//! pass such a record to strlen or if_nametoindex.
use network_interface::{Addr, NetworkInterface, V4IfAddr, V6IfAddr};
use nix::libc;
use std::{
    collections::BTreeMap,
    ffi::CStr,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    ptr,
};

struct Addresses(*mut libc::ifaddrs);
impl Drop for Addresses {
    fn drop(&mut self) {
        // The list is owned by the successful getifaddrs call below.
        unsafe { libc::freeifaddrs(self.0) };
    }
}

unsafe fn address(ptr: *const libc::sockaddr) -> Option<IpAddr> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: getifaddrs associates each address with its native sockaddr type.
    match unsafe { (*ptr).sa_family as i32 } {
        libc::AF_INET => {
            let addr = unsafe { (*ptr.cast::<libc::sockaddr_in>()).sin_addr };
            Some(Ipv4Addr::from(addr.s_addr.to_ne_bytes()).into())
        }
        libc::AF_INET6 => {
            let addr = unsafe { (*ptr.cast::<libc::sockaddr_in6>()).sin6_addr };
            Some(Ipv6Addr::from(addr.s6_addr).into())
        }
        _ => None,
    }
}

pub(crate) fn interfaces() -> Vec<NetworkInterface> {
    let mut head = ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut head) } != 0 || head.is_null() {
        return Vec::new();
    }
    let _owner = Addresses(head);
    let mut result = BTreeMap::new();
    // The list and all pointers stay live until _owner is dropped.
    while let Some(row) = unsafe { head.as_ref() } {
        head = row.ifa_next;
        let Some(ip) = (unsafe { address(row.ifa_addr) }) else {
            continue;
        };
        let mask = unsafe { address(row.ifa_netmask) };
        let (name, index) = if row.ifa_name.is_null() {
            (format!("android_if{}", result.len()), 0)
        } else {
            let name = unsafe { CStr::from_ptr(row.ifa_name) };
            (name.to_string_lossy().into_owned(), unsafe {
                libc::if_nametoindex(row.ifa_name)
            })
        };
        let interface = result
            .entry(name.clone())
            .or_insert_with(|| NetworkInterface {
                name,
                index,
                addr: Vec::new(),
                mac_addr: None,
                internal: ip.is_loopback(),
            });
        interface.addr.push(match ip {
            IpAddr::V4(ip) => Addr::V4(V4IfAddr {
                ip,
                broadcast: None,
                netmask: match mask {
                    Some(IpAddr::V4(m)) => Some(m),
                    _ => None,
                },
            }),
            IpAddr::V6(ip) => Addr::V6(V6IfAddr {
                ip,
                broadcast: None,
                netmask: match mask {
                    Some(IpAddr::V6(m)) => Some(m),
                    _ => None,
                },
            }),
        });
    }
    result.into_values().collect()
}
