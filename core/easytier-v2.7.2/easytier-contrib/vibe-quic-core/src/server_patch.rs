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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DirectPath {
    Lan,
    P2p,
}

// A tunnel may change its next hop without a QUIC address migration. Check
// the current peer as well as the server gate, never a different mesh node.
fn direct_path(state: &VibeServerState, addr: std::net::SocketAddr) -> Option<DirectPath> {
    let class = state.relay_breaker.link_class();
    if matches!(class, TransportLinkClass::MeteredRelay { .. }) {
        return None;
    }
    let pipe = state.hybrid_socket.tunnel_endpoint();
    let ip = addr.ip().to_canonical();
    let peer = crate::transport::decode_stateless_tunnel_ula(addr)
        .map(|(id, _)| id)
        .or_else(|| pipe.as_ref()?.resolve_virtual_ip(ip));
    if let Some(id) = peer {
        return match pipe?.classify_peer_link(id)?.0 {
            TransportLinkClass::PunchedP2p | TransportLinkClass::DirectPhysical => {
                Some(DirectPath::P2p)
            }
            TransportLinkClass::MeteredRelay { .. } => None,
        };
    }
    if crate::transport_ula::is_easytier_virtual_ipv4(ip)
        || VspSyntheticFirewallPolicy::is_forbidden_physical_stun_ip(ip)
    {
        return None;
    }
    if class == TransportLinkClass::DirectPhysical && lan_address(ip) {
        Some(DirectPath::Lan)
    } else {
        Some(DirectPath::P2p)
    }
}

pub(crate) fn negotiate(
    state: &VibeServerState,
    conn: &quinn::Connection,
    catalog: Option<&MediaCapabilityCatalog>,
    options: u32,
) -> bool {
    if !state.patch_enabled.load(Ordering::Acquire)
        || state.active_bit_depth.load(Ordering::Acquire) != 8
        || !catalog.is_some_and(|cat| {
            cat.extensions
                .iter()
                .any(|ext| ext.namespace_uri == URI && ext.version == 1 && ext.payload.is_empty())
        })
    {
        return false;
    }
    // Basic single rectangles stay local. Only an explicitly requested
    // patch mode can prepare an off-LAN receiver. On an upgradeable relay
    // this reserves the format only; limit() stays zero until verified P2P.
    let addr = conn.remote_address();
    let path = direct_path(state, addr);
    path == Some(DirectPath::Lan)
        || (options & crate::performance_options::PATCH_MODES != 0
            && (path == Some(DirectPath::P2p)
                || state.hybrid_socket.tunnel_endpoint().is_some_and(|pipe| {
                    pipe.allows_physical_breakout()
                        && (crate::transport::decode_stateless_tunnel_ula(addr).is_some()
                            || pipe.resolve_virtual_ip(addr.ip().to_canonical()).is_some())
                })))
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct PathKey {
    address: std::net::SocketAddr,
    generation: u64,
    route: DirectPath,
    loss: u64,
    congestion: u64,
}

struct LinkSample {
    key: PathKey,
    stable_at: Instant,
}

impl LinkSample {
    fn budget(
        sample: &mut Option<Self>,
        now: Instant,
        key: PathKey,
        rtt: Duration,
        cwnd: u64,
        fps_x100: u32,
        abr: &crate::gcc::VibeAbrDecision,
    ) -> usize {
        // Kbit/s * 1000 * 100 / 8, scaled to 72% on LAN or 50% on P2P.
        // Limit a remote update to 1/4 of cwnd even on a high-rate link.
        let (initial_ms, max_rtt_ms, share, divisor) = match key.route {
            DirectPath::Lan => (150, 12, 9_000, 2),
            DirectPath::P2p => (1_000, 60, 6_250, 4),
        };
        let kbps = abr
            .recommended_encoder_bitrate_kbps
            .min(abr.target_max_bitrate_kbps);
        let entry = sample.get_or_insert_with(|| Self {
            key,
            stable_at: now + Duration::from_millis(initial_ms),
        });
        if entry.key != key
            || rtt > Duration::from_millis(max_rtt_ms)
            || (key.route == DirectPath::P2p && rtt.is_zero())
            || kbps < 8_000
            || abr.loss_ratio > 0.005
            || abr.should_drop_pending_non_ref
            || abr.state == crate::gcc::BandwidthUsageState::Overusing
        {
            entry.key = key;
            entry.stable_at = now + Duration::from_secs(1);
            return 0;
        }
        if now < entry.stable_at {
            return 0;
        }
        (u64::from(kbps) * share / u64::from(fps_x100.clamp(1500, 24_000)))
            .min(MAX_WIRE as u64)
            .min(cwnd / divisor) as usize
    }
}

#[derive(Default)]
struct Presentation {
    latest_serial: u32,
    // Only publish (epoch, base) after the latest update has a FIN.
    expected: Option<(u32, u32)>,
    presented: bool,
}

impl Presentation {
    fn begin(&mut self, serial: u32) -> bool {
        if self.latest_serial != 0 && !crate::seq_arith::seq_gt_u32(serial, self.latest_serial) {
            return false;
        }
        *self = Self { latest_serial: serial, ..Default::default() };
        true
    }

    fn sent(&mut self, serial: u32, epoch: u32, base: u32) {
        if self.latest_serial == serial {
            self.expected = Some((epoch, base));
        }
    }

    fn stopped(&mut self, serial: u32, epoch: u32, base: u32) {
        if self.latest_serial == serial && self.expected == Some((epoch, base)) {
            self.expected = None;
            self.presented = false;
        }
    }
}

pub(crate) struct PatchSender {
    session: AtomicU64,
    sequence: AtomicU32,
    presentation: Mutex<Presentation>,
    available: Arc<Semaphore>,
    path: Mutex<Option<LinkSample>>,
}

impl Default for PatchSender {
    fn default() -> Self {
        Self {
            session: AtomicU64::new(0),
            sequence: AtomicU32::new(1),
            presentation: Mutex::default(),
            available: Arc::new(Semaphore::new(2)),
            path: Mutex::new(None),
        }
    }
}

impl PatchSender {
    pub fn start(&self, session: u64) {
        *self.path.lock().unwrap() = None;
        let mut presentation = self.presentation.lock().unwrap();
        *presentation = Presentation::default();
        self.session.store(session, Ordering::Release);
    }

    pub(crate) fn acknowledge(&self, data: &[u8]) {
        if data.len() != 17 || data[0] != crate::protocol::DGRAM_DESKTOP_PRESENTED {
            return;
        }
        let session = u64::from_le_bytes(data[1..9].try_into().unwrap());
        let base = u32::from_le_bytes(data[9..13].try_into().unwrap());
        let serial = u32::from_le_bytes(data[13..17].try_into().unwrap());
        let mut p = self.presentation.lock().unwrap();
        if session != 0
            && serial != 0
            && base != 0
            && self.session.load(Ordering::Acquire) == session
            && p.latest_serial == serial
            && p.expected.is_some_and(|(_, sent_base)| sent_base == base)
        {
            p.presented = true;
        }
    }

    pub(crate) fn is_presented(&self, session: u64, epoch: u32, base: u32) -> bool {
        let p = self.presentation.lock().unwrap();
        session != 0
            && base != 0
            && self.session.load(Ordering::Acquire) == session
            && p.expected == Some((epoch, base))
            && p.presented
    }

    fn limit(&self, state: &VibeServerState, client: &ServerClient, session: u64) -> usize {
        if session == 0
            || self.session.load(Ordering::Acquire) != session
            || client.media_session_id.load(Ordering::Acquire) != session
        {
            return 0;
        }
        let address = client.conn.remote_address();
        let Some(route) = direct_path(state, address).filter(|&route| {
            state.patch_enabled.load(Ordering::Acquire)
                && !state.pacing_handle.is_migration_clamp_active()
                && state.active_bit_depth.load(Ordering::Acquire) == 8
                && (route == DirectPath::Lan
                    || client.performance_plan.load(Ordering::Acquire) as u32
                        & crate::performance_options::PATCH_MODES
                        != 0)
        }) else {
            *self.path.lock().unwrap() = None;
            return 0;
        };
        let stats = client.conn.stats().path;
        let key = PathKey {
            address,
            generation: state.path_generation.load(Ordering::Acquire),
            route,
            loss: stats.lost_packets,
            congestion: stats.congestion_events,
        };
        let fps = state.bootstrap.read().unwrap().active_fps_x100;
        let abr = *state.latest_abr.read().unwrap();
        LinkSample::budget(
            &mut self.path.lock().unwrap(),
            Instant::now(),
            key,
            stats.rtt,
            stats.cwnd,
            fps,
            &abr,
        )
    }
}

impl VibeServerState {
    pub(crate) fn patch_limit(&self, session: u64) -> usize {
        self.streaming_client()
            .filter(|client| client.patches.available.available_permits() > 0)
            .map_or(0, |client| client.patches.limit(self, &client, session))
    }

    pub(crate) fn can_finish_patch(
        &self,
        client: &Arc<ServerClient>,
        session: u64,
        epoch: u32,
        deadline: Instant,
        wire_bytes: usize,
    ) -> bool {
        self.streaming_client()
            .is_some_and(|active| Arc::ptr_eq(&active, client))
            && self.media_epoch.load(Ordering::Acquire) == epoch
            && wire_bytes > 0
            && client.patches.limit(self, client, session) >= wire_bytes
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
        let seq = sender.sequence.try_update(Ordering::Relaxed, Ordering::Relaxed, |s| {
            Some(s.wrapping_add(1).max(1))
        }).unwrap();
        let Some(wire) = desktop_patch::encode(session, base, seq, geometry, pixels, limit) else {
            return 0;
        };
        if Instant::now() >= deadline {
            return 0;
        }
        let len = wire.len();
        let detail = client.performance_plan.load(Ordering::Acquire) as u32
            & crate::performance_options::DETAIL
            != 0;
        if detail {
            // Invalidate the old confirmation immediately. Cancellation,
            // including before the task's first poll, leaves no valid ticket.
            let mut p = sender.presentation.lock().unwrap();
            if sender.session.load(Ordering::Acquire) != session
                || self.media_epoch.load(Ordering::Acquire) != epoch
                || !p.begin(seq)
            {
                return 0;
            }
        }
        let state = self.clone();
        let emit = async move {
            let _permit = permit;
            if !state.can_finish_patch(&client, session, epoch, deadline, len) {
                return;
            }
            let Ok(Ok(mut stream)) =
                tokio::time::timeout_at(deadline.into(), client.conn.open_uni()).await
            else {
                return;
            };
            if !state.can_finish_patch(&client, session, epoch, deadline, len)
                || stream.set_priority(90).is_err()
            {
                let _ = stream.reset(quinn::VarInt::from_u32(
                    crate::dgram_video::ERR_VIDEO_STREAM_DEADLINE_EXPIRED,
                ));
                return;
            }
            let cwnd = state.pacing_handle.enter_video_write(len);
            let written = matches!(
                tokio::time::timeout_at(deadline.into(), stream.write_all(&wire)).await,
                Ok(Ok(()))
            );
            // A ready write can complete in the same poll that crosses
            // the deadline. A receiver only accepts the update after FIN.
            if !written || !state.can_finish_patch(&client, session, epoch, deadline, len) {
                let _ = stream.reset(quinn::VarInt::from_u32(
                    crate::dgram_video::ERR_VIDEO_STREAM_DEADLINE_EXPIRED,
                ));
                return;
            }
            {
                // A fast peer can respond during finish(). Serialize only
                // this synchronous operation with application receipts.
                let mut p = detail.then(|| client.patches.presentation.lock().unwrap());
                if stream.finish().is_err() {
                    return;
                }
                if let Some(p) = p.as_mut() {
                    p.sent(seq, epoch, base);
                }
            }
            let _tail_guard = cwnd.finished();
            let ack = (client.conn.rtt() * 2)
                .clamp(Duration::from_millis(50), Duration::from_millis(120));
            // Quinn can report successful finish() after STOP_SENDING. A
            // slow transport ACK alone does not invalidate an application ACK.
            if matches!(tokio::time::timeout(ack, stream.stopped()).await, Ok(Ok(Some(_)) | Err(_)))
                && detail
            {
                let mut p = client.patches.presentation.lock().unwrap();
                if client.patches.session.load(Ordering::Acquire) == session {
                    p.stopped(seq, epoch, base);
                }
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

    #[tokio::test]
    async fn blocked_patch_expires_without_a_receipt_or_a_video_window() {
        use crate::performance_options::DETAIL;
        use std::sync::atomic::Ordering;
        use std::time::{Duration, Instant};
        use tokio::time::{sleep, timeout};

        let (server, _client, _, session) = crate::tests_experiment_control::connect().await;
        let state = &server.state;
        let peer = state.streaming_client().unwrap();
        peer.performance_plan.fetch_or(u64::from(DETAIL), Ordering::Release);
        let mut held = Vec::new();
        while let Ok(stream) = timeout(Duration::from_millis(5), peer.conn.open_uni()).await {
            held.push(stream.unwrap());
            assert!(held.len() <= crate::congestion::MAX_CONCURRENT_UNI_STREAMS as usize);
        }
        timeout(Duration::from_secs(3), async {
            while state.patch_limit(session) == 0 {
                sleep(Duration::from_millis(20)).await;
            }
        }).await.unwrap();
        let serial = peer.patches.sequence.load(Ordering::Relaxed);
        let epoch = state.media_epoch.load(Ordering::Acquire);
        let deadline = Instant::now() + Duration::from_millis(60);
        assert!(state.send_patch(session, 3, &[1, 1, 0, 0, 1, 1], &[0; 4], deadline) > 0);
        let receiver = crate::desktop_patch::PatchInbox::default();
        receiver.start_with_flags(session, DETAIL);
        let receipt = receiver.receipt(3, serial).unwrap();
        tokio::task::yield_now().await;
        assert!(!state.pacing_handle.is_video_uni_cwnd_elevated());
        timeout(Duration::from_secs(1), async {
            while peer.patches.available.available_permits() != 2 {
                sleep(Duration::from_millis(2)).await;
            }
        }).await.unwrap();
        peer.patches.acknowledge(&receipt);
        assert!(!peer.patches.is_presented(session, epoch, 3));
        assert!(!state.pacing_handle.is_video_uni_tail_ack_pending());
        drop(held);
    }

    #[test]
    fn only_newest_presentation_for_current_base_can_cancel_settling() {
        use super::PatchSender;
        let s = PatchSender::default();
        let receiver = crate::desktop_patch::PatchInbox::default();
        s.start(10);
        receiver.start_with_flags(10, crate::performance_options::DETAIL);
        let receipt = receiver.receipt(7, 42).unwrap();
        assert!(s.presentation.lock().unwrap().begin(42));
        s.acknowledge(&receipt);
        assert!(!s.is_presented(10, 1, 7));
        s.presentation.lock().unwrap().sent(42, 1, 7);
        for n in 0..receipt.len() {
            s.acknowledge(&receipt[..n]);
            assert!(!s.is_presented(10, 1, 7));
        }
        s.acknowledge(&receiver.receipt(7, 41).unwrap());
        s.acknowledge(&receiver.receipt(8, 42).unwrap());
        assert!(!s.is_presented(10, 1, 7));
        s.acknowledge(&receipt);
        assert!(s.is_presented(10, 1, 7));
        assert!(!s.is_presented(11, 1, 7));
        assert!(!s.is_presented(10, 17, 7));
        assert!(s.presentation.lock().unwrap().begin(43));
        // A cancelled write and the late FIN of the prior write cannot
        // authorize either receipt for the new edits on the same base.
        s.presentation.lock().unwrap().sent(42, 1, 7);
        s.acknowledge(&receipt);
        s.acknowledge(&receiver.receipt(7, 43).unwrap());
        assert!(!s.is_presented(10, 1, 7));
        assert!(s.presentation.lock().unwrap().begin(44));
        s.presentation.lock().unwrap().sent(44, 1, 7);
        s.acknowledge(&receiver.receipt(7, 44).unwrap());
        assert!(!s.presentation.lock().unwrap().begin(43));
        s.presentation.lock().unwrap().sent(43, 1, 7);
        s.presentation.lock().unwrap().stopped(43, 1, 7);
        s.presentation.lock().unwrap().stopped(44, 17, 7);
        assert!(s.is_presented(10, 1, 7));
        s.presentation.lock().unwrap().stopped(44, 1, 7);
        s.acknowledge(&receiver.receipt(7, 44).unwrap());
        assert!(!s.is_presented(10, 1, 7));
        s.start(11);
        assert!(s.presentation.lock().unwrap().begin(42));
        s.presentation.lock().unwrap().sent(42, 1, 7);
        s.acknowledge(&receipt);
        assert!(!s.is_presented(11, 1, 7));
        receiver.start_with_flags(11, 0);
        assert!(receiver.receipt(7, 43).is_none());
    }

    #[test]
    fn patch_limits_require_a_clean_window_and_reserve_room_for_video() {
        use super::{DirectPath, LinkSample, PathKey};
        use crate::gcc::{BandwidthUsageState, LossRecoveryAction, VibeGccController};
        use std::time::{Duration, Instant};

        let start = Instant::now();
        let mut path = None;
        let mut key = PathKey {
            address: "203.0.113.2:47999".parse().unwrap(),
            generation: 1,
            route: DirectPath::P2p,
            loss: 0,
            congestion: 0,
        };
        let mut abr = VibeGccController::new(48_000, 1_500, 6_000, 0)
            .current_decision(LossRecoveryAction::None);
        abr.recommended_encoder_bitrate_kbps = 48_000;
        let mut sample = |ms, k, rtt, cwnd, decision| {
            LinkSample::budget(
                &mut path,
                start + Duration::from_millis(ms),
                k,
                Duration::from_millis(rtt),
                cwnd,
                6_000,
                &decision,
            )
        };
        assert_eq!(sample(0, key, 50, 256_000, abr), 0);
        assert_eq!(sample(999, key, 50, 256_000, abr), 0);
        assert_eq!(sample(1000, key, 60, 256_000, abr), 50_000);
        assert_eq!(sample(1001, key, 50, 80_000, abr), 20_000);
        assert_eq!(sample(1002, key, 61, 256_000, abr), 0);
        assert_eq!(sample(2001, key, 10, 256_000, abr), 0);
        assert_eq!(sample(2002, key, 10, 256_000, abr), 50_000);
        key.loss += 1;
        assert_eq!(sample(2003, key, 50, 256_000, abr), 0);
        key.congestion += 1;
        assert_eq!(sample(4000, key, 50, 256_000, abr), 0);
        abr.loss_ratio = 0.006;
        assert_eq!(sample(5100, key, 50, 256_000, abr), 0);
        abr.loss_ratio = 0.0;
        abr.state = BandwidthUsageState::Overusing;
        assert_eq!(sample(6200, key, 50, 256_000, abr), 0);
        abr.state = BandwidthUsageState::Normal;
        abr.recommended_encoder_bitrate_kbps = 7999;
        assert_eq!(sample(7300, key, 50, 256_000, abr), 0);
        abr.recommended_encoder_bitrate_kbps = 8000;
        assert_eq!(sample(8300, key, 50, 256_000, abr), 8333);
        key.route = DirectPath::Lan;
        assert_eq!(sample(8301, key, 10, 256_000, abr), 0);
        assert_eq!(sample(9301, key, 12, 256_000, abr), 12_000);
        assert_eq!(sample(9302, key, 13, 256_000, abr), 0);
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
