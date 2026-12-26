//! Optional connection-local relay policy for VV Remote. A route advertised
//! by a gateway is not authorization to use that gateway for application data.
use super::traffic_metrics::data_packet_payload_len;
use crate::{config::PeerId, packet::ZCPacket};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
    },
};

const OFF: u8 = 0;
const CONTROL: u8 = 1;
const ALLOW: u8 = 2;

#[derive(Default)]
pub(super) struct Permissions(Mutex<HashMap<String, Arc<AtomicU8>>>);

impl Permissions {
    pub(super) fn set(&self, entries: &[(String, bool)]) {
        let mut links = self.0.lock().unwrap_or_else(|e| e.into_inner());
        links.retain(|uri, flag| {
            if entries.iter().any(|(u, _)| u == uri) {
                return true;
            }
            flag.store(OFF, Ordering::Release);
            false
        });
        for (uri, allow) in entries {
            links
                .entry(uri.clone())
                .or_default()
                .store(if *allow { ALLOW } else { CONTROL }, Ordering::Release);
        }
    }

    pub(super) fn bind(
        &self,
        url: Option<&str>,
        foreign: bool,
        local: PeerId,
        remote: PeerId,
    ) -> Link {
        // Only locally dialed, exact configured URLs can acquire a grant.
        let flag = url.and_then(|url| {
            self.0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(url)
                .cloned()
        });
        Link {
            flag,
            foreign,
            local,
            remote,
        }
    }
}

#[derive(Clone)]
pub(super) struct Link {
    flag: Option<Arc<AtomicU8>>,
    foreign: bool,
    local: PeerId,
    remote: PeerId,
}

impl Link {
    #[inline]
    pub(super) fn permits(&self, packet: &ZCPacket, tx: bool) -> bool {
        let rule = self
            .flag
            .as_ref()
            .map_or(CONTROL, |f| f.load(Ordering::Acquire));
        if rule == OFF {
            return false;
        }
        if rule == ALLOW || data_packet_payload_len(packet).is_none() {
            return true;
        }
        if self.foreign {
            return false;
        }
        // Ordinary same-room P2P packets have no intermediate hop.
        let Some(h) = packet.peer_manager_header() else {
            return false;
        };
        let (src, dst) = if tx {
            (self.local, self.remote)
        } else {
            (self.remote, self.local)
        };
        h.from_peer_id.get() == src && h.to_peer_id.get() == dst
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packet::PacketType;
    fn packet(src: PeerId, dst: PeerId, kind: PacketType) -> ZCPacket {
        let mut p = ZCPacket::new_with_payload(&[1, 2, 3]);
        p.fill_peer_manager_hdr(src, dst, kind as u8);
        p
    }
    #[test]
    fn filters_the_actual_link_in_both_directions_and_revokes_without_reconnect() {
        let rules = Permissions::default();
        rules.set(&[
            ("udp://a:11010".into(), true),
            ("udp://b:11010".into(), false),
        ]);
        let a = rules.bind(Some("udp://a:11010"), true, 1, 2);
        let b = rules.bind(Some("udp://b:11010"), true, 1, 3);
        let direct = rules.bind(None, false, 1, 4);
        let tx = packet(1, 4, PacketType::Data);
        let rx = packet(4, 1, PacketType::Data);
        let ctrl = packet(1, 4, PacketType::RpcReq);
        assert!(a.permits(&tx, true) && a.permits(&rx, false));
        assert!(direct.permits(&tx, true) && direct.permits(&rx, false));
        assert!(!direct.permits(&packet(1, 7, PacketType::Data), true));
        assert!(!b.permits(&tx, true) && !b.permits(&rx, false) && b.permits(&ctrl, true));
        rules.set(&[("udp://a:11010".into(), false)]);
        assert!(!a.permits(&tx, true) && a.permits(&ctrl, true));
        assert!(!b.permits(&ctrl, true));
    }
}
