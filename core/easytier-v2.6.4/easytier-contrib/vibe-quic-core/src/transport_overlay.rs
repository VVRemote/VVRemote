//! Legacy In-Process Overlay Bus, Tunnel/Legacy Batch Receive Helpers, and Lock-Free 256-Slot
//! (`32 sets × 8 ways`) AEAD-Pinned `AtomicPeerEpochFilter`.
//!
//! ## Lock-Free Memory-Ordering & Security Design (`AtomicPeerEpochFilter`)
//! 1. **Packed 64-Bit Slot Representation (`slots[256]`)**:
//!    `[bit 63: occupied][bits 62..48: tick15 LRU][bits 47..40: aead_ep][bits 39..8: peer_id][bits 7..0: aead_ep]`.
//!    Each way is a single `AtomicU64` read with `Ordering::Acquire` and mutated via `compare_exchange_weak`
//!    with `(Ordering::AcqRel, Ordering::Acquire)` so `(peer_id, aead_ep)` pairs can never tear across threads.
//! 2. **Strictly Read-Only `accept_inbound` on Cache Miss**:
//!    Unauthenticated pre-AEAD packets **never** allocate, write, or evict any slot in `slots`.
//!    Unknown `peer_id` packets pass statelessly into `quinn` (where forged short-header packets fail
//!    CID lookup / AEAD decryption in O(1) without touching the epoch filter), completely eliminating
//!    `unverified_epoch` cache-thrashing DoS attacks by spoofed `peer_id` floods.
//! 3. **Sole Post-AEAD Writers (`commit_authenticated_epoch` & `release_peer_lock`)**:
//!    Only post-mTLS handshake acceptance, `quinn` 1-RTT AEAD + highest-PN `remote_address()` migration
//!    (`commit_authenticated_epoch`), and session teardown (`release_peer_lock`) write to `slots`.
//! 4. **Cross-Half-Ring (`Δ_ep > 126`, `back_dist > 16`) Resync Pass-Through**:
//!    Delayed packets from recent retiring paths (`1..=16` epochs behind `aead_ep`) drop immediately on
//!    packet #1, whereas `back_dist > 16` permits a `1 pkt / 50 ms` CAS-guarded probe into `quinn` 1-RTT
//!    AEAD so an extreme `> 126`-epoch wraparound self-heals deterministically without deadlock.

use std::collections::VecDeque;
use std::io::IoSliceMut;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Instant;

use bytes::Bytes;
use dashmap::DashMap;
use once_cell::sync::Lazy;
use quinn::udp::RecvMeta;

use crate::net_policy::{VspEpochRingPolicy, VspMigrationPolicy, VspMtuPolicy};
use crate::transport_ula::{
    InProcessTunnelEndpoint, decode_stateless_tunnel_ula, encode_stateless_tunnel_ula,
    ensure_v6_socket_addr, is_os_forbidden_synthetic_ip, is_tunnel_control_sentinel_epoch,
    normalize_tunnel_epoch, unmap_v4_socket_addr,
};

pub type ExternalOverlaySink = Arc<dyn Fn(SocketAddr, SocketAddr, Bytes) -> bool + Send + Sync>;

pub(crate) struct LegacyInbox {
    pub queue: Mutex<LegacyInboxState>,
}

pub(crate) struct LegacyInboxState {
    pub packets: VecDeque<(SocketAddr, Bytes)>,
    pub recv_waker: Option<Waker>,
}

pub(crate) static LEGACY_OVERLAY_BUS: Lazy<DashMap<SocketAddr, Arc<LegacyInbox>>> =
    Lazy::new(DashMap::new);
pub(crate) static EXTERNAL_OVERLAY_SINK: Lazy<Mutex<Option<ExternalOverlaySink>>> =
    Lazy::new(|| Mutex::new(None));
pub(crate) static NEXT_OVERLAY_PORT: AtomicU16 = AtomicU16::new(40_000);
pub(crate) static EXTERNAL_SINK_ACTIVE: AtomicBool = AtomicBool::new(false);
static FILTER_BOOT_MONO: Lazy<Instant> = Lazy::new(Instant::now);

#[inline]
pub(crate) fn filter_mono_ns() -> u64 {
    (FILTER_BOOT_MONO.elapsed().as_nanos() as u64).max(1)
}

pub fn register_external_overlay_sink(sink: Option<ExternalOverlaySink>) {
    EXTERNAL_SINK_ACTIVE.store(sink.is_some(), Ordering::Release);
    if let Ok(mut g) = EXTERNAL_OVERLAY_SINK.lock() {
        *g = sink;
    }
}

pub fn inject_overlay_datagram(src: SocketAddr, dst: SocketAddr, payload: Bytes) -> bool {
    let norm_src = unmap_v4_socket_addr(src);
    let norm_dst = unmap_v4_socket_addr(dst);
    let Some(inbox) = LEGACY_OVERLAY_BUS.get(&norm_dst).map(|r| r.value().clone()) else {
        return false;
    };
    let waker = {
        let mut g = inbox.queue.lock().unwrap();
        if g.packets.len() >= 1024 {
            g.packets.pop_front();
        }
        g.packets.push_back((norm_src, payload));
        g.recv_waker.take()
    };
    if let Some(w) = waker {
        w.wake();
    }
    true
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ClientOsRxGate {
    pub canon_is_tunnel: bool,
    pub active_phys_v6: Option<SocketAddr>,
    pub grace_phys_v6: Option<SocketAddr>,
}

#[cfg(test)]
#[inline]
pub(crate) fn filter_and_normalize_os_recv_batch(
    bufs: &mut [IoSliceMut<'_>],
    meta_slice: &mut [RecvMeta],
    n: usize,
    canonical: Option<SocketAddr>,
    override_pair: Option<(SocketAddr, SocketAddr)>,
) -> usize {
    filter_and_normalize_os_recv_batch_ex(bufs, meta_slice, n, canonical, override_pair, None, None)
}

#[inline]
pub(crate) fn filter_and_normalize_os_recv_batch_ex(
    bufs: &mut [IoSliceMut<'_>],
    meta_slice: &mut [RecvMeta],
    n: usize,
    canonical: Option<SocketAddr>,
    override_pair: Option<(SocketAddr, SocketAddr)>,
    client_gate: Option<ClientOsRxGate>,
    last_physical_rx_ns: Option<&AtomicU64>,
) -> usize {
    let resolved_gate = canonical.map(|canon| {
        client_gate.unwrap_or_else(|| {
            let canon_unmapped = unmap_v4_socket_addr(canon);
            let canon_is_tunnel = decode_stateless_tunnel_ula(canon).is_some()
                || crate::transport_ula::is_easytier_virtual_ipv4(canon_unmapped.ip());
            let eff = override_pair.map(|(_, t)| t).unwrap_or(canon);
            let eff_unmapped = unmap_v4_socket_addr(eff);
            let eff_is_tunnel = decode_stateless_tunnel_ula(eff).is_some()
                || crate::transport_ula::is_easytier_virtual_ipv4(eff_unmapped.ip());
            ClientOsRxGate {
                canon_is_tunnel,
                active_phys_v6: (!eff_is_tunnel).then_some(eff),
                grace_phys_v6: None,
            }
        })
    });
    if let Some(gate) = resolved_gate
        && gate.active_phys_v6.is_none()
        && gate.grace_phys_v6.is_none()
    {
        return 0;
    }
    let now_ns = filter_mono_ns();
    let mut stamped_active_phys = false;
    let mut write_idx = 0usize;
    for read_idx in 0..n {
        let raw_addr = meta_slice[read_idx].addr;
        if is_os_forbidden_synthetic_ip(raw_addr.ip()) {
            continue;
        }
        let mut addr_v6 = ensure_v6_socket_addr(raw_addr);
        if let Some(canon) = canonical {
            let gate = resolved_gate.unwrap();
            if !gate.canon_is_tunnel && override_pair.is_none() {
                stamped_active_phys = true;
                addr_v6 = canon;
            } else if Some(addr_v6) == gate.active_phys_v6 {
                stamped_active_phys = true;
                addr_v6 = canon;
            } else if Some(addr_v6) == gate.grace_phys_v6 {
                addr_v6 = canon;
            } else {
                continue;
            }
        } else if let Some((logical, physical)) = override_pair
            && addr_v6 == physical
        {
            stamped_active_phys = true;
            addr_v6 = logical;
        } else {
            stamped_active_phys = true;
        }
        let mut m = meta_slice[read_idx];
        m.addr = addr_v6;
        m.dst_ip = m.dst_ip.map(|ip| match ip {
            IpAddr::V4(v4) => IpAddr::V6(v4.to_ipv6_mapped()),
            IpAddr::V6(v6) => IpAddr::V6(v6),
        });
        if write_idx != read_idx {
            let copy_len = m.len.min(bufs[read_idx].len()).min(bufs[write_idx].len());
            let (left, right) = bufs.split_at_mut(read_idx);
            left[write_idx][..copy_len].copy_from_slice(&right[0][..copy_len]);
        }
        meta_slice[write_idx] = m;
        write_idx += 1;
    }
    if stamped_active_phys
        && let Some(ts) = last_physical_rx_ns
    {
        ts.store(now_ns, Ordering::Release);
    }
    write_idx
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn drain_tunnel_batch(
    tun: &dyn InProcessTunnelEndpoint,
    client_sub_id: u64,
    epoch_filter: &AtomicPeerEpochFilter,
    prflx_filter: &crate::stun_mux::PrflxProbeFilter,
    last_tunnel_probe_reply_ns: &AtomicU64,
    canonical: Option<SocketAddr>,
    cx: &mut Context,
    bufs: &mut [IoSliceMut<'_>],
    meta: &mut [RecvMeta],
    max_batch: usize,
) -> usize {
    let mut count = 0usize;
    let host_ed25519 = prflx_filter.host_identity_key();
    while count < max_batch {
        let polled = if client_sub_id != 0 {
            tun.poll_recv_client_datagram(client_sub_id, cx)
        } else {
            tun.poll_recv_datagram(cx)
        };
        match polled {
            Poll::Ready(Some((src_peer_id, sender_epoch, payload))) => {
                if is_tunnel_control_sentinel_epoch(sender_epoch) {
                    epoch_filter
                        .intercepted_sentinels
                        .fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                let norm_epoch = normalize_tunnel_epoch(sender_epoch);
                let synth_src = encode_stateless_tunnel_ula(src_peer_id, norm_epoch);
                if crate::stun_mux::is_rfc5389_stun_packet(&payload) {
                    if client_sub_id == 0 && canonical.is_none() {
                        if let Some((tx_id, req_prflx)) =
                            crate::stun_mux::parse_stun_binding_request(&payload)
                        {
                            let echo = req_prflx.map(|mut p| {
                                p.role = 1;
                                p.flags |= 0x80;
                                p
                            });
                            let mut resp_buf = [0u8;
                                crate::net_policy::VspTraversalPolicy::STUN_MAX_TUNNEL_RESPONSE_BYTES];
                            let resp_len =
                                crate::stun_mux::encode_tunnel_stun_binding_response_stack(
                                    &tx_id,
                                    synth_src,
                                    echo,
                                    host_ed25519,
                                    &mut resp_buf,
                                );
                            let _ = tun.try_send_datagram(
                                src_peer_id,
                                norm_epoch,
                                crate::transport_ula::TunnelTrafficClass::RealtimeControlOrAudio,
                                Bytes::copy_from_slice(&resp_buf[..resp_len]),
                            );
                        }
                    } else if prflx_filter.try_complete_outbound_stun_response(&payload) {
                        // Only a response for a live request proves a round trip.
                        // A queued media tail or an epoch sentinel proves nothing.
                        last_tunnel_probe_reply_ns.store(filter_mono_ns(), Ordering::Release);
                    }
                    continue;
                }
                if canonical.is_none()
                    && !epoch_filter.accept_inbound(src_peer_id, norm_epoch, &payload)
                {
                    continue;
                }
                let copy_len = payload.len().min(bufs[count].len());
                bufs[count][..copy_len].copy_from_slice(&payload[..copy_len]);
                meta[count] = RecvMeta {
                    addr: canonical.unwrap_or(synth_src),
                    len: copy_len,
                    stride: copy_len,
                    ecn: None,
                    dst_ip: None,
                };
                count += 1;
            }
            Poll::Ready(None) | Poll::Pending => break,
        }
    }
    count
}

pub(crate) fn drain_legacy_inbox_batch(
    inbox: &LegacyInbox,
    canonical: Option<SocketAddr>,
    override_pair: Option<(SocketAddr, SocketAddr)>,
    cx: &mut Context,
    bufs: &mut [IoSliceMut<'_>],
    meta: &mut [RecvMeta],
    max_batch: usize,
) -> usize {
    let mut g = inbox.queue.lock().unwrap();
    let mut count = 0usize;
    while count < max_batch {
        let Some((raw_src, bytes)) = g.packets.pop_front() else {
            break;
        };
        let mut src_v6 = ensure_v6_socket_addr(raw_src);
        if let Some(canon) = canonical {
            src_v6 = canon;
        } else if let Some((logical, physical)) = override_pair
            && src_v6 == physical
        {
            src_v6 = logical;
        }
        let copy_len = bytes.len().min(bufs[count].len());
        bufs[count][..copy_len].copy_from_slice(&bytes[..copy_len]);
        meta[count] = RecvMeta {
            addr: src_v6,
            len: copy_len,
            stride: copy_len,
            ecn: None,
            dst_ip: None,
        };
        count += 1;
    }
    if count == 0 {
        g.recv_waker = Some(cx.waker().clone());
    }
    count
}

pub(crate) const PEER_EPOCH_SETS: usize = 32;
pub(crate) const PEER_EPOCH_WAYS: usize = 8;
pub(crate) const PEER_EPOCH_SLOTS: usize = PEER_EPOCH_SETS * PEER_EPOCH_WAYS;

#[inline]
pub(crate) fn is_quic_v1_long_handshake_packet(payload: &[u8]) -> bool {
    let Some(&first) = payload.first() else {
        return false;
    };
    let form = first & 0xF0;
    (form == 0xC0 && payload.len() >= VspMtuPolicy::QUIC_MIN_SAFE_MTU as usize) || form == 0xE0
}

pub(crate) struct AtomicPeerEpochFilter {
    slots: [AtomicU64; PEER_EPOCH_SLOTS],
    last_resync_probe_ns: [AtomicU64; PEER_EPOCH_SLOTS],
    clock: AtomicU64,
    pub dropped_stale: AtomicU64,
    pub intercepted_sentinels: AtomicU64,
}

impl AtomicPeerEpochFilter {
    pub const fn new() -> Self {
        Self {
            slots: [const { AtomicU64::new(0) }; PEER_EPOCH_SLOTS],
            last_resync_probe_ns: [const { AtomicU64::new(0) }; PEER_EPOCH_SLOTS],
            clock: AtomicU64::new(1),
            dropped_stale: AtomicU64::new(0),
            intercepted_sentinels: AtomicU64::new(0),
        }
    }

    #[inline]
    fn next_tick15(&self) -> u64 {
        self.clock.fetch_add(1, Ordering::Relaxed) & 0x7FFF
    }

    #[inline]
    fn set_base(peer_id: u32) -> usize {
        (((peer_id.wrapping_mul(0x9E37_79B9) >> 27) as usize) & (PEER_EPOCH_SETS - 1))
            * PEER_EPOCH_WAYS
    }

    #[inline]
    fn pack(peer_id: u32, aead_ep: u8, tick15: u64) -> u64 {
        (1u64 << 63)
            | ((tick15 & 0x7FFF) << 48)
            | ((aead_ep as u64) << 40)
            | ((peer_id as u64) << 8)
            | (aead_ep as u64)
    }

    #[inline]
    fn unpack(raw: u64) -> (bool, u64, u8, u32) {
        let occupied = (raw >> 63) != 0;
        let tick15 = (raw >> 48) & 0x7FFF;
        let aead_ep = ((raw >> 40) & 0xFF) as u8;
        let peer_id = ((raw >> 8) & 0xFFFF_FFFF) as u32;
        (occupied, tick15, aead_ep, peer_id)
    }

    /// Releases an AEAD-locked way when a `quinn` session disconnects so closed peers immediately
    /// free their way in the 8-way associative set (`AcqRel` CAS + `Release` probe timestamp reset).
    pub fn release_peer_lock(&self, peer_id: u32) -> bool {
        let base = Self::set_base(peer_id);
        loop {
            let mut found: Option<(usize, u64)> = None;
            for w in 0..PEER_EPOCH_WAYS {
                let cur = self.slots[base + w].load(Ordering::Acquire);
                let (occ, _, _, pid) = Self::unpack(cur);
                if occ && pid == peer_id {
                    found = Some((base + w, cur));
                    break;
                }
            }
            let Some((slot_idx, cur_val)) = found else {
                return false;
            };
            if self.slots[slot_idx]
                .compare_exchange_weak(cur_val, 0, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                self.last_resync_probe_ns[slot_idx].store(0, Ordering::Release);
                return true;
            }
        }
    }

    /// Sole writer to `slots` (alongside `release_peer_lock`): locks or ratchets the
    /// AEAD-authenticated `wire_path_epoch` for `peer_id` strictly after mTLS handshake or
    /// `quinn` 1-RTT AEAD + highest-PN `remote_address()` migration.
    pub fn commit_authenticated_epoch(&self, peer_id: u32, authed_epoch: u8, force_reset: bool) {
        let norm_ep = normalize_tunnel_epoch(authed_epoch);
        let base = Self::set_base(peer_id);
        loop {
            let mut ways = [(0u64, false, 0u64, 0u8, 0u32); PEER_EPOCH_WAYS];
            let mut hit: Option<(usize, u64, u8)> = None;
            for (w, slot) in ways.iter_mut().enumerate() {
                let cur = self.slots[base + w].load(Ordering::Acquire);
                let (occ, tick, aead_ep, pid) = Self::unpack(cur);
                *slot = (cur, occ, tick, aead_ep, pid);
                if occ && pid == peer_id {
                    hit = Some((base + w, cur, aead_ep));
                    break;
                }
            }
            if let Some((slot_idx, cur_val, cur_aead)) = hit {
                if !force_reset
                    && cur_aead != 0
                    && !VspEpochRingPolicy::is_newer_or_eq(norm_ep, cur_aead)
                {
                    return;
                }
                let next_val = Self::pack(peer_id, norm_ep, self.next_tick15());
                if self.slots[slot_idx]
                    .compare_exchange_weak(cur_val, next_val, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    self.last_resync_probe_ns[slot_idx].store(0, Ordering::Release);
                    return;
                }
                continue;
            }
            let victim = ways
                .iter()
                .enumerate()
                .find(|(_, w)| !w.1)
                .map(|(idx, w)| (base + idx, w.0))
                .unwrap_or_else(|| {
                    let mut oldest_w = 0usize;
                    for w in 1..PEER_EPOCH_WAYS {
                        let age_diff = ways[w].2.wrapping_sub(ways[oldest_w].2) & 0x7FFF;
                        if age_diff > 0x3FFF {
                            oldest_w = w;
                        }
                    }
                    (base + oldest_w, ways[oldest_w].0)
                });
            let next_val = Self::pack(peer_id, norm_ep, self.next_tick15());
            if self.slots[victim.0]
                .compare_exchange_weak(victim.1, next_val, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                self.last_resync_probe_ns[victim.0].store(0, Ordering::Release);
                return;
            }
        }
    }

    /// Strictly read-only on `slots` (`Ordering::Acquire` loads only): NEVER allocates or evicts
    /// slots on miss. Unknown `peer_id` packets pass statelessly to `quinn`.
    #[inline]
    pub fn accept_inbound(&self, peer_id: u32, sender_epoch: u8, payload: &[u8]) -> bool {
        if is_tunnel_control_sentinel_epoch(sender_epoch) {
            self.intercepted_sentinels.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        let norm_ep = normalize_tunnel_epoch(sender_epoch);
        let base = Self::set_base(peer_id);
        let mut hit: Option<(usize, u8)> = None;
        for w in 0..PEER_EPOCH_WAYS {
            let cur = self.slots[base + w].load(Ordering::Acquire);
            let (occ, _, aead_ep, pid) = Self::unpack(cur);
            if occ && pid == peer_id && aead_ep != 0 {
                hit = Some((base + w, aead_ep));
                break;
            }
        }

        let Some((slot_idx, aead_ep)) = hit else {
            return true;
        };
        if norm_ep == aead_ep
            || is_quic_v1_long_handshake_packet(payload)
            || VspEpochRingPolicy::is_newer_or_eq(norm_ep, aead_ep)
        {
            return true;
        }

        let back_dist = VspEpochRingPolicy::epoch253_backward_distance(aead_ep, norm_ep);
        if back_dist > VspMigrationPolicy::RECENT_STALE_BACKWARD_WINDOW {
            let now_ns = filter_mono_ns();
            let last_probe = self.last_resync_probe_ns[slot_idx].load(Ordering::Relaxed);
            if (last_probe == 0
                || now_ns.saturating_sub(last_probe)
                    >= VspMigrationPolicy::CROSS_RING_PROBE_COOLDOWN_NS)
                && self.last_resync_probe_ns[slot_idx]
                    .compare_exchange(
                        last_probe,
                        now_ns,
                        Ordering::AcqRel,
                        Ordering::Relaxed,
                    )
                    .is_ok()
            {
                return true;
            }
        }

        self.dropped_stale.fetch_add(1, Ordering::Relaxed);
        false
    }
}
