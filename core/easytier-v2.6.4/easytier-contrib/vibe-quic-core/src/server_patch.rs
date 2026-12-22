//! Negotiation and live budget for small, independent, low-cost desktop updates.
use std::net::IpAddr;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU32, AtomicU64, Ordering},
};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

use crate::desktop_patch::{self, MAX_WIRE, URI};
use crate::media_caps::MediaCapabilityCatalog;
use crate::net_policy::VspSyntheticFirewallPolicy;
use crate::server::{ServerClient, VibeServerState};
use crate::transport::TransportLinkClass;

fn lan_address(ip: IpAddr) -> bool {
    if VspSyntheticFirewallPolicy::is_synthetic_tunnel_ip(ip) {
        return false;
    }
    match ip.to_canonical() {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local() || ip.is_loopback(),
        IpAddr::V6(ip) => ip.is_unique_local() || ip.is_unicast_link_local() || ip.is_loopback(),
    }
}

fn direct(state: &VibeServerState, conn: &quinn::Connection) -> bool {
    state.patch_enabled.load(Ordering::Acquire)
        && matches!(
            state.relay_breaker.link_class(),
            TransportLinkClass::DirectPhysical
        )
        && !state.pacing_handle.is_migration_clamp_active()
        && lan_address(conn.remote_address().ip())
        && state.active_bit_depth.load(Ordering::Acquire) == 8
}

pub(crate) fn negotiate(
    state: &VibeServerState,
    conn: &quinn::Connection,
    catalog: Option<&MediaCapabilityCatalog>,
) -> bool {
    direct(state, conn)
        && catalog.is_some_and(|cat| {
            cat.extensions
                .iter()
                .any(|ext| ext.namespace_uri == URI && ext.version == 1 && ext.payload.is_empty())
        })
}

struct LinkSample {
    address: std::net::SocketAddr,
    loss: u64,
    congestion: u64,
    stable_at: Instant,
}

pub(crate) struct PatchSender {
    session: AtomicU64,
    sequence: AtomicU32,
    expected: AtomicU64,
    presented: AtomicU64,
    available: Arc<Semaphore>,
    path: Mutex<Option<LinkSample>>,
}

impl Default for PatchSender {
    fn default() -> Self {
        Self {
            session: AtomicU64::new(0),
            sequence: AtomicU32::new(1),
            expected: AtomicU64::new(0),
            presented: AtomicU64::new(0),
            available: Arc::new(Semaphore::new(2)),
            path: Mutex::new(None),
        }
    }
}

impl PatchSender {
    pub fn start(&self, session: u64) {
        *self.path.lock().unwrap() = None;
        self.expected.store(0, Ordering::Release);
        self.presented.store(0, Ordering::Release);
        self.session.store(session, Ordering::Release);
    }

    fn ticket(base: u32, serial: u32) -> u64 {
        (u64::from(base) << 32) | u64::from(serial)
    }

    pub(crate) fn acknowledge(&self, data: &[u8]) {
        if data.len() != 17 || data[0] != crate::protocol::DGRAM_DESKTOP_PRESENTED {
            return;
        }
        let session = u64::from_le_bytes(data[1..9].try_into().unwrap());
        let base = u32::from_le_bytes(data[9..13].try_into().unwrap());
        let serial = u32::from_le_bytes(data[13..17].try_into().unwrap());
        let ticket = Self::ticket(base, serial);
        if session != 0
            && serial != 0
            && base != 0
            && self.session.load(Ordering::Acquire) == session
            && self.expected.load(Ordering::Acquire) == ticket
        {
            self.presented.store(ticket, Ordering::Release);
        }
    }

    pub(crate) fn is_presented(&self, session: u64, base: u32) -> bool {
        let ticket = self.expected.load(Ordering::Acquire);
        session != 0
            && base != 0
            && self.session.load(Ordering::Acquire) == session
            && ticket >> 32 == u64::from(base)
            && self.presented.load(Ordering::Acquire) == ticket
    }

    /// A private address alone does not establish LAN quality. Observe a
    /// stable path before admission and close it immediately on degradation.
    fn limit(&self, state: &VibeServerState, client: &ServerClient, session: u64) -> usize {
        if session == 0
            || self.session.load(Ordering::Acquire) != session
            || client.media_session_id.load(Ordering::Acquire) != session
        {
            return 0;
        }
        let conn = &client.conn;
        if !direct(state, conn) {
            *self.path.lock().unwrap() = None;
            return 0;
        }
        let addr = conn.remote_address();
        let stats = conn.stats().path;
        let now = Instant::now();
        let mut path = self.path.lock().unwrap();
        let sample = path.get_or_insert_with(|| LinkSample {
            address: addr,
            loss: stats.lost_packets,
            congestion: stats.congestion_events,
            stable_at: now + Duration::from_millis(150),
        });
        if sample.address != addr
            || stats.rtt > Duration::from_millis(12)
            || stats.lost_packets != sample.loss
            || stats.congestion_events != sample.congestion
        {
            *sample = LinkSample {
                address: addr,
                loss: stats.lost_packets,
                congestion: stats.congestion_events,
                stable_at: now + Duration::from_secs(1),
            };
        }
        if now < sample.stable_at {
            return 0;
        }
        drop(path);
        let fps = state
            .bootstrap
            .read()
            .unwrap()
            .active_fps_x100
            .clamp(1500, 24_000);
        let abr = state.latest_abr.read().unwrap();
        let kbps = abr
            .recommended_encoder_bitrate_kbps
            .min(abr.target_max_bitrate_kbps);
        if kbps < 8_000 || abr.loss_ratio > 0.005 || abr.should_drop_pending_non_ref {
            return 0;
        }
        // A single update may consume at most 72% of one frame's share,
        // leaving space for QUIC/IP framing, audio and the 20% reserve.
        (u64::from(kbps) * 9_000 / u64::from(fps))
            .min(MAX_WIRE as u64)
            .min(stats.cwnd / 2) as usize
    }
}

impl VibeServerState {
    pub(crate) fn patch_limit(&self, session: u64) -> usize {
        self.streaming_client()
            .map_or(0, |client| client.patches.limit(self, &client, session))
    }

    pub(crate) fn can_finish_patch(
        &self,
        client: &Arc<ServerClient>,
        session: u64,
        epoch: u32,
        deadline: Instant,
    ) -> bool {
        self.streaming_client()
            .is_some_and(|active| Arc::ptr_eq(&active, client))
            && direct(self, &client.conn)
            && client.patches.session.load(Ordering::Acquire) == session
            && client.media_session_id.load(Ordering::Acquire) == session
            && self.media_epoch.load(Ordering::Acquire) == epoch
            && Instant::now() < deadline
    }

    pub(crate) fn send_patch(
        self: &Arc<Self>,
        session: u64,
        base: u32,
        geometry: &[u16; 6],
        pixels: &[u8],
        deadline: Instant,
    ) -> usize {
        let Some(client) = self.streaming_client() else {
            return 0;
        };
        let epoch = self.media_epoch.load(Ordering::Acquire);
        let sender = &client.patches;
        if geometry[0] == 0
            && !desktop_patch::validate(
                geometry,
                pixels,
                client.performance_plan.load(Ordering::Acquire) as u32,
            )
        {
            return 0;
        }
        let limit = sender.limit(self, &client, session);
        if limit == 0 || Instant::now() >= deadline {
            return 0;
        }
        let Ok(permit) = sender.available.clone().try_acquire_owned() else {
            return 0;
        };
        let seq = sender.sequence.fetch_add(1, Ordering::Relaxed);
        let Some(wire) = desktop_patch::encode(session, base, seq, geometry, pixels, limit) else {
            return 0;
        };
        if Instant::now() >= deadline {
            return 0;
        }
        let len = wire.len();
        if client.performance_plan.load(Ordering::Acquire) as u32
            & crate::performance_options::DETAIL
            != 0
        {
            sender
                .expected
                .store(PatchSender::ticket(base, seq), Ordering::Release);
        }
        let state = self.clone();
        let emit = async move {
            let _permit = permit;
            let _cwnd_guard = state.pacing_handle.enter_video_uni_stream();
            state.pacing_handle.arm_video_uni_serialization_lease(len);
            if !state.can_finish_patch(&client, session, epoch, deadline) {
                return;
            }
            let Ok(Ok(mut stream)) =
                tokio::time::timeout_at(deadline.into(), client.conn.open_uni()).await
            else {
                return;
            };
            if Instant::now() >= deadline
                || state.media_epoch.load(Ordering::Acquire) != epoch
                || client.media_session_id.load(Ordering::Acquire) != session
            {
                return;
            }
            let _ = stream.set_priority(90);
            let written = matches!(
                tokio::time::timeout_at(deadline.into(), stream.write_all(&wire)).await,
                Ok(Ok(()))
            );
            // A ready write can complete in the same poll that crosses
            // the deadline. A receiver only accepts the update after FIN.
            if !written || !state.can_finish_patch(&client, session, epoch, deadline) {
                let _ = stream.reset(quinn::VarInt::from_u32(
                    crate::dgram_video::ERR_VIDEO_STREAM_DEADLINE_EXPIRED,
                ));
                return;
            }
            if stream.finish().is_ok() {
                let _ = tokio::time::timeout(Duration::from_millis(50), stream.stopped()).await;
            }
        };
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(emit);
        } else {
            crate::vibe_runtime().spawn(emit);
        }
        len
    }
}

#[cfg(test)]
mod tests {
    use super::lan_address;

    #[test]
    fn only_newest_presentation_for_current_base_can_cancel_settling() {
        use super::PatchSender;
        use std::sync::atomic::Ordering;
        let s = PatchSender::default();
        let receiver = crate::desktop_patch::PatchInbox::default();
        s.start(10);
        receiver.start_with_flags(10, crate::performance_options::DETAIL);
        let receipt = receiver.receipt(7, 42).unwrap();
        s.expected
            .store(PatchSender::ticket(7, 42), Ordering::Release);
        for n in 0..receipt.len() {
            s.acknowledge(&receipt[..n]);
            assert!(!s.is_presented(10, 7));
        }
        s.acknowledge(&receiver.receipt(7, 41).unwrap());
        s.acknowledge(&receiver.receipt(8, 42).unwrap());
        assert!(!s.is_presented(10, 7));
        s.acknowledge(&receipt);
        assert!(s.is_presented(10, 7));
        assert!(!s.is_presented(11, 7));
        s.expected
            .store(PatchSender::ticket(7, 43), Ordering::Release);
        s.acknowledge(&receipt);
        assert!(!s.is_presented(10, 7));
        s.start(11);
        s.expected
            .store(PatchSender::ticket(7, 42), Ordering::Release);
        s.acknowledge(&receipt);
        assert!(!s.is_presented(11, 7));
        receiver.start_with_flags(11, 0);
        assert!(receiver.receipt(7, 43).is_none());
    }

    #[test]
    fn physical_lan_excludes_overlay_fake_and_carrier_addresses() {
        for ip in [
            "192.168.1.4",
            "10.2.0.5",
            "::ffff:172.17.0.7",
            "fdac::2",
            "fe80::1",
        ] {
            assert!(lan_address(ip.parse().unwrap()));
        }
        for ip in [
            "198.19.254.10",
            "198.18.0.2",
            "fd56:5350:100::2",
            "100.65.1.2",
            "203.0.113.9",
            "2001:db8::5",
        ] {
            assert!(!lan_address(ip.parse().unwrap()));
        }
    }
}
