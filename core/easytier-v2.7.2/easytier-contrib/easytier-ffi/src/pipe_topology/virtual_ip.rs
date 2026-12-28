use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};

use vibe_quic_core::transport::{VSP_STATELESS_ULA_PORT, decode_stateless_tunnel_ula};

use super::TopologyCache;
use crate::android_sanitize::canonicalize_embedded_ip;

/// A negative filter built from every IP in this immutable snapshot. A positive
/// bit always requires an exact lookup, including for custom mesh address ranges.
#[derive(Default)]
pub(crate) struct VirtualIpIndex {
    prefixes: [u64; 4],
    entries: HashMap<IpAddr, u32>,
    #[cfg(test)]
    exact_lookups: std::sync::atomic::AtomicUsize,
}

impl VirtualIpIndex {
    pub(super) fn with_capacity(capacity: usize) -> Self {
        Self {
            entries: HashMap::with_capacity(capacity),
            ..Default::default()
        }
    }

    fn prefix(ip: IpAddr) -> (usize, u64) {
        let octet = match ip {
            IpAddr::V4(v4) => v4.octets()[0],
            IpAddr::V6(v6) => v6.octets()[0],
        };
        (usize::from(octet / 64), 1 << (octet % 64))
    }

    pub(super) fn insert(&mut self, ip: IpAddr, peer: u32) {
        let (word, bit) = Self::prefix(ip);
        self.prefixes[word] |= bit;
        self.entries.insert(ip, peer);
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn get(&self, ip: IpAddr) -> Option<u32> {
        let (word, bit) = Self::prefix(ip);
        if self.prefixes[word] & bit == 0 {
            return None;
        }
        #[cfg(test)]
        self.exact_lookups
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.entries.get(&ip).copied()
    }
}

impl TopologyCache {
    pub(crate) fn resolve_virtual_ip(&self, ip: IpAddr) -> Option<u32> {
        let canon = canonicalize_embedded_ip(ip);
        if let Some(peer) = self.ip_to_peer.get(canon) {
            return Some(peer);
        }
        // A peer can use a different epoch from the ULA in the route table.
        let (peer, _) =
            decode_stateless_tunnel_ula(SocketAddr::new(canon, VSP_STATELESS_ULA_PORT))?;
        self.by_peer.contains_key(&peer).then_some(peer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arc_swap::ArcSwap;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use vibe_quic_core::transport::encode_stateless_tunnel_ula;

    fn topology(ip: IpAddr, peer: u32) -> TopologyCache {
        let mut table = TopologyCache::default();
        table.ip_to_peer.insert(ip, peer);
        table
            .ip_to_peer
            .insert(encode_stateless_tunnel_ula(peer, 1).ip(), peer);
        table
    }

    #[test]
    fn direct_traffic_skips_exact_lookups_until_route_publication() {
        let mesh = IpAddr::from([10, 144, 4, 7]);
        let direct = IpAddr::from([192, 168, 1, 21]);
        let mapped = "::ffff:192.168.1.21".parse().unwrap();
        let nat64 = "64:ff9b::c0a8:115".parse().unwrap();
        let native_v6 = "2001:db8::21".parse().unwrap();
        let cache = ArcSwap::from_pointee(topology(mesh, 7));
        for _ in 0..256 {
            for ip in [direct, mapped, nat64, native_v6] {
                assert_eq!(cache.load().resolve_virtual_ip(ip), None);
            }
        }
        let lookups = || {
            cache
                .load()
                .ip_to_peer
                .exact_lookups
                .load(Ordering::Relaxed)
        };
        assert_eq!(lookups(), 0);
        // A matching prefix alone must not divert a physical packet.
        assert_eq!(cache.load().resolve_virtual_ip([10, 0, 0, 2].into()), None);
        assert_eq!(cache.load().resolve_virtual_ip(mesh), Some(7));
        assert_eq!(lookups(), 2);

        let old = cache.load();
        cache.store(Arc::new(topology(direct, 9)));
        assert_eq!(old.resolve_virtual_ip(direct), None);
        assert_eq!(cache.load().resolve_virtual_ip(mesh), None);
        for ip in [direct, mapped, nat64] {
            assert_eq!(cache.load().resolve_virtual_ip(ip), Some(9));
        }
        assert_eq!(lookups(), 3);
        cache.store(Arc::new(topology(direct, 11)));
        assert_eq!(cache.load().resolve_virtual_ip(direct), Some(11));
        cache.store(Arc::new(TopologyCache::default()));
        assert_eq!(cache.load().resolve_virtual_ip(direct), None);
        assert_eq!(lookups(), 0);
    }
}
