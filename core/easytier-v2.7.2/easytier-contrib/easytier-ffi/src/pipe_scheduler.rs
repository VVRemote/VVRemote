//! Single-Envelope 4-Byte `[0x56, 0x53, 0x01, wire_path_epoch]` Wire Framing, Single-Copy `BytesMut`
//! Direct `ZCPacket` Construction, `254/255` Link-Control Sentinel Demux Interception, Inbound
//! Queue, and Dual-Priority CoDel Outbound Scheduler (`easytier-ffi`).
//!
//! ## Packet Encapsulation & Dual-Priority CoDel Architecture
//! 1. **Single-Copy `ZCPacket` Construction (`build_vsp_zc_packet`)**:
//!    Reserves exact `payload_offset` (`UDPTunnelHeader 12 B + PeerManagerHeader 20 B = 32 B`
//!    outer tunnel headroom) + `4 B` VSP header + inner QUIC AEAD datagram + `32 B` tail capacity
//!    in a single `BytesMut`, setting `not_send_to_tun = true` and `no_proxy = true` so packets
//!    bypass virtual NIC / smoltcp completely.
//! 2. **Canonical Framing Delegation (`net_policy::VspEpochRingPolicy`)**:
//!    `encode_vsp_wire_header`, `decode_vsp_wire_prefix`, and `is_vsp_wire_control_sentinel`
//!    delegate 100% to `vibe_quic_core::net_policy::VspEpochRingPolicy`, intercepting reserved
//!    `254` (keepalive) and `255` (link-control) sentinels before QUIC or `AtomicPeerEpochFilter`.
//! 3. **Zero-HOL-Blocking CoDel Outbound Scheduling (`DualPriorityCoDelQueue`)**:
//!    `RealtimeControlOrAudio` frames dequeue strictly ahead of `LossyVideoBulk`, while stale
//!    video ring heads exceeding `RELAY_MAX_SOJOURN (25 ms)` on metered TCP/WSS relays or
//!    `P2P_MAX_SOJOURN (90 ms)` on direct UDP P2P links are head-dropped before socket write.

use std::collections::{HashMap, VecDeque};
use std::future::poll_fn;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use bytes::{BufMut, Bytes, BytesMut};
use easytier_core::packet::{PacketType, ZCPacket};
use vibe_quic_core::net_policy::{VspEpochRingPolicy, VspMtuPolicy};
use vibe_quic_core::transport::TunnelTrafficClass;

pub const VSP_WIRE_PREFIX_3B: [u8; 3] = VspMtuPolicy::VSP_TUNNEL_WIRE_PREFIX_3B;
pub const VSP_RAW_PIPE_MAGIC: [u8; 4] = VspMtuPolicy::VSP_RAW_PIPE_DEFAULT_MAGIC;
const AEAD_TAG_TAIL_HEADROOM_BYTES: usize = 32;

const INBOUND_QUEUE_CAPACITY: usize = 2048;
const CLIENT_SUB_QUEUE_CAPACITY: usize = 1024;
pub const HIGH_PRIO_QUEUE_CAP: usize = 2048;
pub const RELAY_VIDEO_RING_CAP: usize = 32;
pub const P2P_VIDEO_RING_CAP: usize = 1024;
pub const RELAY_MAX_SOJOURN: Duration = Duration::from_millis(25);
pub const P2P_MAX_SOJOURN: Duration = Duration::from_millis(90);

struct InboundQueueInner {
    queue: VecDeque<(u32, u8, Bytes)>,
    waker: Option<Waker>,
    closed: bool,
}

struct ClientSubQueue {
    sub_id: u64,
    peer_id: u32,
    queue: VecDeque<(u32, u8, Bytes)>,
    waker: Option<Waker>,
    closed: bool,
}

// Stream, status and file subscribers can share one peer. Only parked tasks
// need space here, and a larger fan-out must still wake every subscriber.
#[derive(Default)]
struct ClientWakers {
    inline: [Option<Waker>; 4],
    overflow: Vec<Waker>,
}

impl ClientWakers {
    fn wake(self) {
        for waker in self.inline.into_iter().flatten().chain(self.overflow) {
            waker.wake();
        }
    }
}

type StunWaiterEntry = ([u8; 12], mpsc::SyncSender<(Bytes, Instant)>);

pub(crate) struct InboundVspQueue {
    inner: Mutex<InboundQueueInner>,
    next_sub_id: AtomicU64,
    active_client_subs: AtomicUsize,
    client_subs: Mutex<Vec<ClientSubQueue>>,
    active_stun_waiters: AtomicUsize,
    stun_waiters: Mutex<Vec<StunWaiterEntry>>,
    pub rx_frames: AtomicU64,
    pub rx_dropped: AtomicU64,
}

impl InboundVspQueue {
    pub(crate) fn has_client(&self) -> bool {
        // A physical LAN status query opens a subscriber before resolving
        // its destination. Only a subscriber bound to an overlay peer uses it.
        self.active_client_subs.load(Ordering::Acquire) != 0 &&
            self.client_subs.lock().unwrap_or_else(|p| p.into_inner())
                .iter().any(|sub| !sub.closed && sub.peer_id != 0)
    }

    pub fn new() -> Self {
        Self {
            inner: Mutex::new(InboundQueueInner {
                queue: VecDeque::with_capacity(256),
                waker: None,
                closed: false,
            }),
            next_sub_id: AtomicU64::new(1),
            active_client_subs: AtomicUsize::new(0),
            client_subs: Mutex::new(Vec::new()),
            active_stun_waiters: AtomicUsize::new(0),
            stun_waiters: Mutex::new(Vec::new()),
            rx_frames: AtomicU64::new(0),
            rx_dropped: AtomicU64::new(0),
        }
    }

    pub fn open_client_sub(&self) -> u64 {
        let id = self.next_sub_id.fetch_add(1, Ordering::Relaxed);
        let mut g = self.client_subs.lock().unwrap_or_else(|p| p.into_inner());
        g.push(ClientSubQueue {
            sub_id: id,
            peer_id: 0,
            queue: VecDeque::with_capacity(128),
            waker: None,
            closed: false,
        });
        self.active_client_subs.store(g.len(), Ordering::Release);
        id
    }

    pub fn bind_client_sub_peer(&self, sub_id: u64, peer_id: u32) {
        if sub_id == 0 || peer_id == 0 {
            return;
        }
        let mut g = self.client_subs.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(sub) = g.iter_mut().find(|s| s.sub_id == sub_id) {
            sub.peer_id = peer_id;
        }
    }

    pub fn close_client_sub(&self, sub_id: u64) {
        if sub_id == 0 {
            return;
        }
        let mut g = self.client_subs.lock().unwrap_or_else(|p| p.into_inner());
        let mut waker = None;
        if let Some(pos) = g.iter().position(|s| s.sub_id == sub_id) {
            let mut removed = g.remove(pos);
            waker = removed.waker.take();
        }
        self.active_client_subs.store(g.len(), Ordering::Release);
        drop(g);
        if let Some(w) = waker {
            w.wake();
        }
    }

    pub fn poll_pop_client_sub(
        &self,
        sub_id: u64,
        cx: &mut Context<'_>,
    ) -> Poll<Option<(u32, u8, Bytes)>> {
        let mut g = self.client_subs.lock().unwrap_or_else(|p| p.into_inner());
        let Some(sub) = g.iter_mut().find(|s| s.sub_id == sub_id) else {
            return Poll::Ready(None);
        };
        if let Some(item) = sub.queue.pop_front() {
            return Poll::Ready(Some(item));
        }
        if sub.closed {
            return Poll::Ready(None);
        }
        if !sub.waker.as_ref().is_some_and(|w| w.will_wake(cx.waker())) {
            sub.waker = Some(cx.waker().clone());
        }
        Poll::Pending
    }

    pub fn register_stun_waiter(
        &self,
        tx_id: [u8; 12],
    ) -> mpsc::Receiver<(Bytes, Instant)> {
        let (tx, rx) = mpsc::sync_channel(1);
        let mut g = self.stun_waiters.lock().unwrap_or_else(|p| p.into_inner());
        g.push((tx_id, tx));
        self.active_stun_waiters.store(g.len(), Ordering::Release);
        rx
    }

    pub fn unregister_stun_waiter(&self, tx_id: &[u8; 12]) {
        let mut g = self.stun_waiters.lock().unwrap_or_else(|p| p.into_inner());
        g.retain(|(id, _)| id != tx_id);
        self.active_stun_waiters.store(g.len(), Ordering::Release);
    }

    // Return an unmatched packet to the server queue. Wake only after this
    // function releases client_subs, since a task may immediately poll again.
    fn enqueue_clients(&self, peer: u32, epoch: u8, payload: Bytes) -> Result<ClientWakers, Bytes> {
        let mut subs = self.client_subs.lock().unwrap_or_else(|p| p.into_inner());
        let mut matches = subs.iter_mut().filter(|s| !s.closed && s.peer_id == peer);
        let Some(mut last) = matches.next() else {
            return Err(payload);
        };
        let mut wakers = ClientWakers::default();
        let mut slots = wakers.inline.iter_mut();
        let mut enqueue = |sub: &mut ClientSubQueue, packet| {
            if sub.queue.len() >= CLIENT_SUB_QUEUE_CAPACITY {
                let _ = sub.queue.pop_front();
                self.rx_dropped.fetch_add(1, Ordering::Relaxed);
            }
            sub.queue.push_back((peer, epoch, packet));
            if let Some(waker) = sub.waker.take() {
                match slots.next() {
                    Some(slot) => *slot = Some(waker),
                    None => wakers.overflow.push(waker),
                }
            }
        };
        // One scan and no Bytes clone for the common single-client case.
        for next in matches {
            enqueue(last, payload.clone());
            last = next;
        }
        enqueue(last, payload);
        self.rx_frames.fetch_add(1, Ordering::Relaxed);
        Ok(wakers)
    }

    pub fn push(&self, src_peer_id: u32, sender_epoch: u8, payload: Bytes) {
        if VspEpochRingPolicy::is_control_sentinel(sender_epoch) {
            return;
        }
        let has_stun_cookie =
            payload.len() >= 20 && payload[4..8] == [0x21, 0x12, 0xA4, 0x42];
        if self.active_stun_waiters.load(Ordering::Acquire) > 0
            && has_stun_cookie
            && payload[0] == 0x01
            && payload[1] == 0x01
        {
            let mut g = self.stun_waiters.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(pos) = g.iter().position(|(id, _)| &payload[8..20] == id) {
                let (_, tx) = g.swap_remove(pos);
                self.active_stun_waiters.store(g.len(), Ordering::Release);
                drop(g);
                self.rx_frames.fetch_add(1, Ordering::Relaxed);
                let _ = tx.try_send((payload, Instant::now()));
                return;
            }
        }
        let is_stun_req = has_stun_cookie && payload[0] == 0x00 && payload[1] == 0x01;
        let payload = if !is_stun_req && self.active_client_subs.load(Ordering::Acquire) > 0 {
            match self.enqueue_clients(src_peer_id, sender_epoch, payload) {
                Ok(wakers) => {
                    wakers.wake();
                    return;
                }
                Err(unmatched) => unmatched,
            }
        } else {
            payload
        };
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.closed {
            return;
        }
        if guard.queue.len() >= INBOUND_QUEUE_CAPACITY {
            let _ = guard.queue.pop_front();
            self.rx_dropped.fetch_add(1, Ordering::Relaxed);
        }
        guard.queue.push_back((src_peer_id, sender_epoch, payload));
        self.rx_frames.fetch_add(1, Ordering::Relaxed);
        let waker = guard.waker.take();
        drop(guard);
        if let Some(w) = waker {
            w.wake();
        }
    }

    pub fn poll_pop(&self, cx: &mut Context<'_>) -> Poll<Option<(u32, u8, Bytes)>> {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(item) = guard.queue.pop_front() {
            return Poll::Ready(Some(item));
        }
        if guard.closed {
            return Poll::Ready(None);
        }
        if !guard.waker.as_ref().is_some_and(|w| w.will_wake(cx.waker())) {
            guard.waker = Some(cx.waker().clone());
        }
        Poll::Pending
    }

    pub fn close(&self) {
        let mut sub_wakers = Vec::new();
        {
            let mut g = self.client_subs.lock().unwrap_or_else(|p| p.into_inner());
            for sub in g.iter_mut() {
                sub.closed = true;
                if let Some(w) = sub.waker.take() {
                    sub_wakers.push(w);
                }
            }
            g.clear();
            self.active_client_subs.store(0, Ordering::Release);
        }
        {
            let mut g = self.stun_waiters.lock().unwrap_or_else(|p| p.into_inner());
            g.clear();
            self.active_stun_waiters.store(0, Ordering::Release);
        }
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.closed = true;
        let waker = guard.waker.take();
        drop(guard);
        if let Some(w) = waker {
            w.wake();
        }
        for w in sub_wakers {
            w.wake();
        }
    }
}

#[inline]
pub const fn encode_vsp_wire_header(wire_path_epoch: u8) -> [u8; 4] {
    VspEpochRingPolicy::encode_tunnel_wire_header(wire_path_epoch)
}

/// Decodes `[0x56, 0x53, 0x01, epoch]` wire headers via `VspEpochRingPolicy::decode_tunnel_wire_prefix`,
/// intercepting reserved `254/255` control sentinels (`None`) before QUIC or `AtomicPeerEpochFilter`.
#[inline]
pub fn decode_vsp_wire_prefix(raw_payload: &[u8]) -> Option<u8> {
    VspEpochRingPolicy::decode_tunnel_wire_prefix(raw_payload)
}

#[inline]
pub fn is_vsp_wire_control_sentinel(raw_payload: &[u8]) -> bool {
    VspEpochRingPolicy::is_tunnel_wire_control_sentinel(raw_payload)
}

/// Allocates a single `BytesMut` with exact tunnel/`PeerManagerHeader` headroom + `32 B` tail
/// capacity, writing `[0x56, 0x53, 0x01, norm_epoch]` and `payload` directly at `payload_offset`.
pub fn build_vsp_zc_packet(
    my_peer_id: u32,
    dst_peer_id: u32,
    wire_path_epoch: u8,
    payload: &[u8],
) -> ZCPacket {
    let hdr4 = encode_vsp_wire_header(wire_path_epoch);
    let proto = ZCPacket::new_nic_packet();
    let payload_off = proto.payload_offset();
    let pkt_type = proto.packet_type();
    let mut buf = BytesMut::with_capacity(
        payload_off + hdr4.len() + payload.len() + AEAD_TAG_TAIL_HEADROOM_BYTES,
    );
    buf.put_bytes(0, payload_off);
    buf.extend_from_slice(&hdr4);
    buf.extend_from_slice(payload);
    let mut pkt = ZCPacket::new_from_buf(buf, pkt_type);
    pkt.fill_peer_manager_hdr(my_peer_id, dst_peer_id, PacketType::Data as u8);
    if let Some(hdr) = pkt.mut_peer_manager_header() {
        hdr.set_not_send_to_tun(true);
        hdr.set_no_proxy(true);
    }
    pkt
}

pub fn extract_inbound_vsp_packet(zc_packet: ZCPacket) -> Result<(u32, u8, Bytes), ZCPacket> {
    let Some(hdr) = zc_packet.peer_manager_header() else {
        return Err(zc_packet);
    };
    if hdr.packet_type != PacketType::Data as u8 {
        return Err(zc_packet);
    }
    let Some(sender_epoch) = decode_vsp_wire_prefix(zc_packet.payload()) else {
        return Err(zc_packet);
    };
    let (src_peer_id, payload_len, payload_off) = (
        hdr.from_peer_id.get(),
        zc_packet.payload().len(),
        zc_packet.payload_offset(),
    );
    let frozen = zc_packet.inner().freeze();
    let (start, end) = (
        payload_off + VspMtuPolicy::VSP_TUNNEL_WIRE_HEADER_BYTES,
        payload_off + payload_len,
    );
    let body = if end <= frozen.len() && start <= end {
        frozen.slice(start..end)
    } else {
        Bytes::new()
    };
    Ok((src_peer_id, sender_epoch, body))
}

struct VideoRingEntry {
    dst_peer_id: u32,
    serial: u64,
    enqueued_at: Instant,
    pkt: ZCPacket,
}

// Two deadlines, one FIFO send order. A relay packet can expire behind an
// earlier P2P packet that still has time left. Inspecting the two heads avoids scanning every
// buffered video packet on every enqueue, including control and audio.
#[derive(Default)]
struct VideoQueues {
    direct: VecDeque<VideoRingEntry>,
    relay: VecDeque<VideoRingEntry>,
    relay_counts: HashMap<u32, usize>,
    serial: u64,
}

impl VideoQueues {
    fn pop_relay(&mut self, index: usize) -> Option<VideoRingEntry> {
        let entry = self.relay.remove(index)?;
        let count = self.relay_counts.get_mut(&entry.dst_peer_id).unwrap();
        *count -= 1;
        if *count == 0 {
            self.relay_counts.remove(&entry.dst_peer_id);
        }
        Some(entry)
    }

    fn pop_front(&mut self) -> Option<VideoRingEntry> {
        match (self.direct.front(), self.relay.front()) {
            (None, _) => self.pop_relay(0),
            (Some(d), Some(r)) if (r.serial.wrapping_sub(d.serial) as i64) < 0 => self.pop_relay(0),
            _ => self.direct.pop_front(),
        }
    }

    fn expire(&mut self, now: Instant) -> u64 {
        let mut dropped = 0;
        while self.direct.front().is_some_and(|e| now.saturating_duration_since(e.enqueued_at) > P2P_MAX_SOJOURN) {
            self.direct.pop_front();
            dropped += 1;
        }
        while self.relay.front().is_some_and(|e| now.saturating_duration_since(e.enqueued_at) > RELAY_MAX_SOJOURN) {
            self.pop_relay(0);
            dropped += 1;
        }
        dropped
    }

    fn push(&mut self, dst_peer_id: u32, metered: bool, now: Instant, pkt: ZCPacket) -> u64 {
        let mut dropped = 0;
        if metered && self.relay_counts.get(&dst_peer_id).copied().unwrap_or(0) >= RELAY_VIDEO_RING_CAP {
            // Only an overflowing relay can displace another packet of
            // that same relay peer. Never scan or drain the direct queue.
            if let Some(pos) = self.relay.iter().position(|e| e.dst_peer_id == dst_peer_id) {
                self.pop_relay(pos);
                dropped += 1;
            }
        }
        if self.direct.len() + self.relay.len() >= P2P_VIDEO_RING_CAP {
            self.pop_front();
            dropped += 1;
        }
        self.serial = self.serial.wrapping_add(1);
        let ring = if metered {
            *self.relay_counts.entry(dst_peer_id).or_default() += 1;
            &mut self.relay
        } else {
            &mut self.direct
        };
        // Concurrent producers may sample the clock before acquiring the lock.
        let enqueued_at = ring.back().map_or(now, |tail| now.max(tail.enqueued_at));
        ring.push_back(VideoRingEntry { dst_peer_id, serial: self.serial, enqueued_at, pkt });
        dropped
    }
}

struct SchedulerState {
    high_prio: VecDeque<(u32, ZCPacket)>,
    video: VideoQueues,
    waker: Option<Waker>,
    closed: bool,
}

pub struct DualPriorityCoDelQueue {
    inner: Mutex<SchedulerState>,
    tx_enqueued: AtomicU64,
    tx_dropped: AtomicU64,
    codel_head_dropped: AtomicU64,
}

impl Default for DualPriorityCoDelQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl DualPriorityCoDelQueue {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(SchedulerState {
                high_prio: VecDeque::with_capacity(64),
                video: VideoQueues::default(),
                waker: None,
                closed: false,
            }),
            tx_enqueued: AtomicU64::new(0),
            tx_dropped: AtomicU64::new(0),
            codel_head_dropped: AtomicU64::new(0),
        }
    }

    pub fn push_at(
        &self,
        dst_peer_id: u32,
        traffic_class: TunnelTrafficClass,
        is_metered_relay: bool,
        now: Instant,
        pkt: ZCPacket,
    ) -> Result<(), ()> {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.closed {
            return Err(());
        }
        let mut dropped = guard.video.expire(now);

        match traffic_class {
            TunnelTrafficClass::RealtimeControlOrAudio => {
                if guard.high_prio.len() >= HIGH_PRIO_QUEUE_CAP {
                    let _ = guard.high_prio.pop_front();
                    self.tx_dropped.fetch_add(1, Ordering::Relaxed);
                }
                guard.high_prio.push_back((dst_peer_id, pkt));
            }
            TunnelTrafficClass::LossyVideoBulk => {
                dropped += guard.video.push(dst_peer_id, is_metered_relay, now, pkt);
            }
        }

        if dropped > 0 {
            self.codel_head_dropped.fetch_add(dropped, Ordering::Relaxed);
            self.tx_dropped.fetch_add(dropped, Ordering::Relaxed);
        }
        self.tx_enqueued.fetch_add(1, Ordering::Relaxed);
        let waker = guard.waker.take();
        drop(guard);
        if let Some(w) = waker {
            w.wake();
        }
        Ok(())
    }

    pub fn poll_pop_at(&self, cx: &mut Context<'_>, now: Instant) -> Poll<Option<(u32, ZCPacket)>> {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(hp) = guard.high_prio.pop_front() {
            return Poll::Ready(Some(hp));
        }
        let dropped = guard.video.expire(now);
        if dropped > 0 {
            self.codel_head_dropped.fetch_add(dropped, Ordering::Relaxed);
            self.tx_dropped.fetch_add(dropped, Ordering::Relaxed);
        }
        if let Some(vp) = guard.video.pop_front() {
            return Poll::Ready(Some((vp.dst_peer_id, vp.pkt)));
        }
        if guard.closed {
            return Poll::Ready(None);
        }
        if !guard.waker.as_ref().is_some_and(|w| w.will_wake(cx.waker())) {
            guard.waker = Some(cx.waker().clone());
        }
        Poll::Pending
    }

    pub fn poll_pop_batch_at(
        &self,
        cx: &mut Context<'_>,
        now: Instant,
        out_batch: &mut Vec<(u32, ZCPacket)>,
        max_batch: usize,
    ) -> Poll<bool> {
        out_batch.clear();
        let limit = max_batch.max(1);
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        while out_batch.len() < limit {
            if let Some(hp) = guard.high_prio.pop_front() {
                out_batch.push(hp);
            } else {
                break;
            }
        }
        let dropped = guard.video.expire(now);
        if dropped > 0 {
            self.codel_head_dropped.fetch_add(dropped, Ordering::Relaxed);
            self.tx_dropped.fetch_add(dropped, Ordering::Relaxed);
        }
        while out_batch.len() < limit {
            if let Some(vp) = guard.video.pop_front() {
                out_batch.push((vp.dst_peer_id, vp.pkt));
            } else {
                break;
            }
        }
        if !out_batch.is_empty() {
            return Poll::Ready(true);
        }
        if guard.closed {
            return Poll::Ready(false);
        }
        if !guard.waker.as_ref().is_some_and(|w| w.will_wake(cx.waker())) {
            guard.waker = Some(cx.waker().clone());
        }
        Poll::Pending
    }

    pub async fn next_packet(&self) -> Option<(u32, ZCPacket)> {
        poll_fn(|cx| self.poll_pop_at(cx, Instant::now())).await
    }

    pub async fn next_packet_batch(
        &self,
        out_batch: &mut Vec<(u32, ZCPacket)>,
        max_batch: usize,
    ) -> bool {
        poll_fn(|cx| self.poll_pop_batch_at(cx, Instant::now(), out_batch, max_batch)).await
    }

    pub fn close(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.closed = true;
        let waker = guard.waker.take();
        drop(guard);
        if let Some(w) = waker {
            w.wake();
        }
    }

    pub fn tx_frames(&self) -> u64 {
        self.tx_enqueued.load(Ordering::Relaxed)
    }

    pub fn tx_dropped(&self) -> u64 {
        self.tx_dropped.load(Ordering::Relaxed)
    }

    pub fn codel_head_dropped(&self) -> u64 {
        self.codel_head_dropped.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod inbound_tests;

#[cfg(test)]
mod scheduler_tests {
    use super::*;

    fn insert(q: &mut VideoQueues, dst: u32, relay: bool, now: Instant, seq: u8) -> u64 {
        q.push(dst, relay, now, build_vsp_zc_packet(1, dst, 1, &[seq]))
    }

    #[test]
    fn unbound_status_subscriber_does_not_suppress_seed_recovery() {
        let queue = InboundVspQueue::new();
        let idle = queue.open_client_sub();
        assert!(!queue.has_client());
        let active = queue.open_client_sub();
        queue.bind_client_sub_peer(active, 27);
        assert!(queue.has_client());
        queue.close_client_sub(active);
        assert!(!queue.has_client());
        queue.close_client_sub(idle);
    }

    #[test]
    fn expiring_a_relay_behind_a_live_direct_frame_preserves_send_order() {
        let mut q = VideoQueues { serial: u64::MAX - 2, ..Default::default() };
        let t = Instant::now();
        insert(&mut q, 7, false, t, 1);
        insert(&mut q, 9, true, t, 2);
        insert(&mut q, 7, false, t, 3);
        insert(&mut q, 9, true, t + Duration::from_millis(10), 4);
        insert(&mut q, 7, false, t + Duration::from_millis(10), 5);
        assert_eq!(q.expire(t + RELAY_MAX_SOJOURN), 0);
        assert_eq!(q.expire(t + RELAY_MAX_SOJOURN + Duration::from_millis(1)), 1);
        for n in [1, 3, 4, 5] {
            assert_eq!(q.pop_front().unwrap().pkt.payload()[4], n);
        }
        assert!(q.pop_front().is_none() && q.relay_counts.is_empty());
    }

    #[test]
    fn relay_overflow_is_per_peer_and_direct_backlog_expires_before_100ms() {
        let mut q = VideoQueues::default();
        let t = Instant::now();
        assert_eq!(insert(&mut q, 7, false, t, 0), 0);
        assert_eq!(insert(&mut q, 8, true, t, 1), 0);
        for i in 0..RELAY_VIDEO_RING_CAP {
            assert_eq!(insert(&mut q, 9, true, t, i as u8), 0);
        }
        assert_eq!(insert(&mut q, 9, true, t, 255), 1);
        assert_eq!(q.relay_counts.get(&9), Some(&RELAY_VIDEO_RING_CAP));
        assert_eq!(q.pop_front().unwrap().dst_peer_id, 7);
        assert_eq!(q.pop_front().unwrap().dst_peer_id, 8);
        assert_eq!(q.pop_front().unwrap().pkt.payload()[4], 1);
        for i in 0..P2P_VIDEO_RING_CAP {
            insert(&mut q, 7, false, t, i as u8);
        }
        assert!(q.relay_counts.is_empty());
        assert_eq!(q.expire(t + Duration::from_millis(100)), P2P_VIDEO_RING_CAP as u64);
        assert!(q.pop_front().is_none());
    }
}
