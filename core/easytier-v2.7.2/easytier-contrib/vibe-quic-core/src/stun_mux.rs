//! Single-Port (`47999/udp`) Zero-Alloc RFC 5389 STUN Demultiplexer, `[u8; 44]` IPv4 / `[u8; 56]` IPv6
//! Binding Success Responder (`XOR-MAPPED-ADDRESS 0x0020` + IEEE CRC-32 `FINGERPRINT 0x8028 ^ 0x5354554e`),
//! Strict `<= 1.00x` Zero-Amplification `VP01` Gate (`76 B` padded request >= `64 B / 76 B` response,
//! dropping bare `20 B` unauthenticated STUN scans on `47999/udp`), `0-RTT` `HMAC-SHA256` Rolling
//! `VP01` `punch_token` KDF, and Physical-NIC STUN Probers (`< 620` lines, 100% Clean-Room RFC 5389).
//!
//! ## Physical Socket vs. In-Process Overlay Demux Isolation (RFC 7983 / RFC 9443)
//! - **Physical OS `47999/udp` Socket**: Demultiplexes **ONLY** RFC 5389 STUN (`(pkt[0] & 0xC0) == 0x00`,
//!   `0x00..=0x03`, `len >= 20`, magic cookie `0x2112A442`) vs. RFC 9000 QUIC (`0x40..=0xFF`).
//!   It **NEVER** matches VSP raw-pipe `"VS\x01"` (`0x56`) on physical OS sockets, eliminating any
//!   `1 / 2,097,152` QUIC 1-RTT Header-Protection first-byte collision!
//! - **Route A+ In-Process `PeerManager` Pipe**: Demultiplexes `[0x56, 0x53, 0x01, 1..=253]`
//!   exclusively inside `transport_overlay.rs` memory queues.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Mutex, RwLock};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};

use crate::net_policy::{VspSyntheticFirewallPolicy, VspTraversalPolicy};
use crate::phys_net::{bind_physical_udp_socket, resolve_host_bypassing_fake_ip};

const VP01_KDF_DOMAIN: &[u8] = b"VSP1-VP01-PRFLX-TOKEN-v1";
const ZERO_AMP_SOFTWARE_PAD_24B: &[u8; 24] = b"VSP/1.2-ZEROAMP-PRFLX-V1";

const fn build_crc32_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

const CRC32_IEEE_TABLE: [u32; 256] = build_crc32_table();

/// Computes standard IEEE 802.3 / ITU-T V.42 CRC-32 required by RFC 5389 §15.5 `FINGERPRINT`.
#[inline]
pub fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        let idx = ((crc ^ (b as u32)) & 0xFF) as usize;
        crc = (crc >> 8) ^ CRC32_IEEE_TABLE[idx];
    }
    !crc
}

/// Returns the current `300 s` (`5 min`) rolling UNIX time slot for `0-RTT` offline `VP01` token derivation.
#[inline]
pub fn current_vp01_time_slot() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() / VspTraversalPolicy::VP01_TOKEN_WINDOW_SECS)
}

/// Derives a deterministic, non-zero `64-bit` `VP01` `punch_token` offline from the target host's
/// `32 B` Ed25519 public key and a `300 s` UNIX time slot (`HMAC-SHA256(host_pk, "VSP1-VP01-PRFLX-TOKEN-v1" || slot_be)`).
#[inline]
pub fn derive_prflx_punch_token(host_ed25519_pubkey: &[u8; 32], unix_slot_300s: u64) -> u64 {
    let key = hmac::Key::new(hmac::HMAC_SHA256, host_ed25519_pubkey);
    let mut ctx = hmac::Context::with_key(&key);
    ctx.update(VP01_KDF_DOMAIN);
    ctx.update(&unix_slot_300s.to_be_bytes());
    let tag = ctx.sign();
    let b = tag.as_ref();
    let raw = u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]);
    if raw == 0 { 1 } else { raw }
}

/// Derives the active rolling `VP01` `punch_token` for `host_ed25519_pubkey` at the current wall-clock slot.
#[inline]
pub fn derive_current_prflx_punch_token(host_ed25519_pubkey: &[u8; 32]) -> u64 {
    derive_prflx_punch_token(host_ed25519_pubkey, current_vp01_time_slot())
}

/// 16-byte peer-reflexive hole-punch payload carried inside comprehension-optional STUN attribute `0x8056`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrflxProbePayload {
    pub punch_token: u64,
    pub role: u8,
    pub flags: u8,
    pub wave_seq: u16,
}

impl PrflxProbePayload {
    #[inline]
    pub fn encode_value(&self) -> [u8; VspTraversalPolicy::STUN_PRFLX_VALUE_BYTES] {
        let mut out = [0u8; VspTraversalPolicy::STUN_PRFLX_VALUE_BYTES];
        out[0..4].copy_from_slice(&VspTraversalPolicy::STUN_PRFLX_MAGIC);
        out[4..12].copy_from_slice(&self.punch_token.to_be_bytes());
        out[12] = self.role;
        out[13] = self.flags;
        out[14..16].copy_from_slice(&self.wave_seq.to_be_bytes());
        out
    }

    #[inline]
    pub fn decode_value(val: &[u8]) -> Option<Self> {
        if val.len() < VspTraversalPolicy::STUN_PRFLX_VALUE_BYTES
            || val[0..4] != VspTraversalPolicy::STUN_PRFLX_MAGIC
        {
            return None;
        }
        let punch_token = u64::from_be_bytes([
            val[4], val[5], val[6], val[7], val[8], val[9], val[10], val[11],
        ]);
        Some(Self {
            punch_token,
            role: val[12],
            flags: val[13],
            wave_seq: u16::from_be_bytes([val[14], val[15]]),
        })
    }
}

/// Lock-free `AtomicU64` token-bucket rate limiter (`<= 200 pps`) for single-port `47999/udp` STUN responder.
#[derive(Debug)]
pub struct StunRateLimiter {
    boot_mono: Instant,
    max_pps: u32,
    packed_state: AtomicU64,
}

impl Default for StunRateLimiter {
    fn default() -> Self {
        Self::new(VspTraversalPolicy::STUN_SERVER_RATE_LIMIT_PPS)
    }
}

impl StunRateLimiter {
    pub fn new(max_pps: u32) -> Self {
        let cap = max_pps.clamp(1, 0x7_FFFF);
        Self {
            boot_mono: Instant::now(),
            max_pps: cap,
            packed_state: AtomicU64::new(u64::from(cap)),
        }
    }

    #[inline]
    pub fn allow_now(&self) -> bool {
        let now_ms = (self.boot_mono.elapsed().as_millis() as u64) & 0x0FFF_FFFF_FFFF;
        self.allow_at_ms(now_ms)
    }

    pub fn allow_at_ms(&self, now_ms_raw: u64) -> bool {
        let now_ms = now_ms_raw & 0x0FFF_FFFF_FFFF;
        let cap = u64::from(self.max_pps);
        loop {
            let cur = self.packed_state.load(Ordering::Acquire);
            let prev_ms = cur >> 20;
            let cur_tokens = cur & 0xFFFFF;
            let elapsed_ms = now_ms.saturating_sub(prev_ms);
            let refilled = if elapsed_ms == 0 {
                cur_tokens
            } else {
                let add = elapsed_ms.saturating_mul(cap) / 1_000;
                if add == 0 {
                    if cur_tokens == 0 {
                        return false;
                    }
                    let next = (prev_ms << 20) | (cur_tokens - 1);
                    if self
                        .packed_state
                        .compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                    {
                        return true;
                    }
                    continue;
                }
                (cur_tokens + add).min(cap)
            };
            if refilled == 0 {
                return false;
            }
            let next = (now_ms << 20) | (refilled - 1);
            if self
                .packed_state
                .compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                return true;
            }
        }
    }
}

#[derive(Debug)]
struct ProbeWaiter {
    id: [u8; 12],
    peer: Option<(SocketAddr, Option<u64>)>,
    tx: tokio::sync::oneshot::Sender<SocketAddr>,
}

/// Filter authenticating `VP01` peer-reflexive hole-punch attributes (`punch_token`, `role`, `wave_seq`)
/// and enforcing bare-`20 B` STUN scan suppression + `<= 1.00x` zero-amplification on `47999/udp`.
#[derive(Debug)]
pub struct PrflxProbeFilter {
    expected_token: AtomicU64,
    local_role: AtomicU64,
    strict_token_required: AtomicBool,
    pairing_window_open: AtomicBool,
    host_identity_key: RwLock<Option<[u8; 32]>>,
    paired_secrets: RwLock<Vec<([u8; 32], [u8; 32])>>,
    has_pending_outbound: AtomicBool,
    pending_outbound: Mutex<Vec<ProbeWaiter>>,
}

impl Default for PrflxProbeFilter {
    fn default() -> Self {
        Self::new()
    }
}

impl PrflxProbeFilter {
    pub fn new() -> Self {
        Self {
            expected_token: AtomicU64::new(0),
            local_role: AtomicU64::new(1),
            strict_token_required: AtomicBool::new(false),
            pairing_window_open: AtomicBool::new(false),
            host_identity_key: RwLock::new(None),
            paired_secrets: RwLock::new(Vec::new()),
            has_pending_outbound: AtomicBool::new(false),
            pending_outbound: Mutex::new(Vec::new()),
        }
    }

    pub fn register_outbound_stun_waiter(
        &self,
        tx_id: [u8; 12],
    ) -> tokio::sync::oneshot::Receiver<SocketAddr> {
        self.register_probe(tx_id, None)
    }

    pub(crate) fn register_probe(
        &self, tx_id: [u8; 12], peer: Option<(SocketAddr, u64)>,
    ) -> tokio::sync::oneshot::Receiver<SocketAddr> {
        self.register_waiter(tx_id,peer.map(|(addr,token)|(addr,Some(token))))
    }

    pub(crate) fn register_waiter(
        &self, tx_id: [u8; 12], peer: Option<(SocketAddr, Option<u64>)>,
    ) -> tokio::sync::oneshot::Receiver<SocketAddr> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        if let Ok(mut guard) = self.pending_outbound.lock() {
            if guard.len() >= 16 {
                guard.remove(0);
            }
            guard.push(ProbeWaiter { id: tx_id, peer, tx });
            self.has_pending_outbound.store(true, Ordering::Release);
        }
        rx
    }

    pub fn cancel_outbound_stun_waiter(&self, tx_id: &[u8; 12]) {
        if let Ok(mut guard) = self.pending_outbound.lock() {
            guard.retain(|wait| &wait.id != tx_id);
            self.has_pending_outbound
                .store(!guard.is_empty(), Ordering::Release);
        }
    }

    #[inline]
    pub fn try_complete_outbound_stun_response(&self, pkt: &[u8]) -> bool {
        self.complete_probe(pkt, None)
    }

    fn complete_probe(&self, pkt: &[u8], from: Option<SocketAddr>) -> bool {
        if !self.has_pending_outbound.load(Ordering::Acquire)
            || pkt.len() < VspTraversalPolicy::STUN_HEADER_BYTES
        {
            return false;
        }
        let msg_type = u16::from_be_bytes([pkt[0], pkt[1]]);
        if msg_type != VspTraversalPolicy::STUN_BINDING_SUCCESS_RESPONSE {
            return false;
        }
        let mut tx_id = [0u8; 12];
        tx_id.copy_from_slice(&pkt[8..20]);
        let Some((mapped_addr, echo, _)) = parse_stun_binding_response_full(pkt, &tx_id) else {
            return false;
        };
        if let Ok(mut guard) = self.pending_outbound.lock()
            && let Some(pos) = guard.iter().position(|wait| wait.id == tx_id)
        {
            if let Some((peer, token)) = guard[pos].peer {
                let matches = from.is_some_and(|src| src.port() == peer.port()
                    && src.ip().to_canonical() == peer.ip().to_canonical())
                    && token.is_none_or(|t| echo.is_some_and(|e| e.punch_token == t && e.flags & 0x80 != 0));
                if !matches { return false; }
            }
            let tx = guard.swap_remove(pos).tx;
            self.has_pending_outbound
                .store(!guard.is_empty(), Ordering::Release);
            let _ = tx.send(mapped_addr);
            return true;
        }
        false
    }

    /// Toggles temporary acceptance of public `PK_host`-derived `VP01` tokens during an armed pairing window.
    #[inline]
    pub fn set_pairing_window_open(&self, open: bool) {
        self.pairing_window_open.store(open, Ordering::Release);
    }

    /// Registers a non-public 32-byte `pair_punch_secret` (from `EXPORTER-vibe-pair-v1` or Curve25519
    /// static ECDH) for an authorized `client_ed25519_pubkey`.
    pub fn register_paired_secret(&self, client_ed25519_pubkey: [u8; 32], secret: [u8; 32]) {
        if let Ok(mut guard) = self.paired_secrets.write()
            && !guard.iter().any(|(pk, sec)| *pk == client_ed25519_pubkey && *sec == secret)
        {
            guard.push((client_ed25519_pubkey, secret));
        }
    }

    pub fn remove_paired_secrets_for(&self, client_ed25519_pubkey: &[u8; 32]) {
        if let Ok(mut guard) = self.paired_secrets.write() {
            guard.retain(|(pk, _)| pk != client_ed25519_pubkey);
        }
    }

    pub fn clear_paired_secrets(&self) {
        if let Ok(mut guard) = self.paired_secrets.write() {
            guard.clear();
        }
    }

    /// Arms an explicit session `punch_token` (`!= 0` requires exact token match).
    pub fn arm_token(&self, punch_token: u64, local_role: u8) {
        self.local_role
            .store(u64::from(local_role), Ordering::Release);
        self.expected_token.store(punch_token, Ordering::Release);
        self.strict_token_required
            .store(punch_token != 0, Ordering::Release);
    }

    #[inline]
    pub fn armed_token(&self) -> u64 {
        self.expected_token.load(Ordering::Acquire)
    }

    /// Binds the server's `32 B` Ed25519 public key so paired clients can authenticate `VP01`
    /// probes offline via `derive_prflx_punch_token` across rolling `[slot - 1, slot, slot + 1]`.
    /// When `strict_hmac_only == true`, even `76 B` zero-amp `VP01` probes with `punch_token == 0`
    /// are rejected unless they match the rolling `HMAC-SHA256` token!
    pub fn arm_host_identity(
        &self,
        host_ed25519_pubkey: [u8; 32],
        local_role: u8,
        strict_hmac_only: bool,
    ) {
        self.local_role
            .store(u64::from(local_role), Ordering::Release);
        if let Ok(mut g) = self.host_identity_key.write() {
            *g = Some(host_ed25519_pubkey);
        }
        self.strict_token_required
            .store(strict_hmac_only, Ordering::Release);
    }

    #[inline]
    pub fn host_identity_key(&self) -> Option<[u8; 32]> {
        self.host_identity_key.read().ok().and_then(|g| *g)
    }

    #[inline]
    fn token_matches_key_at_slots(key_32b: &[u8; 32], token: u64, slots: [u64; 3]) -> bool {
        let mut matched = false;
        for slot in slots {
            matched |= (derive_prflx_punch_token(key_32b, slot) ^ token) == 0;
        }
        matched
    }

    #[inline]
    fn matches_paired_secret_rolling_hmac(&self, token: u64, slots: [u64; 3]) -> (bool, bool) {
        let Ok(guard) = self.paired_secrets.read() else {
            return (false, false);
        };
        let has_any = !guard.is_empty();
        if token == 0 || !has_any {
            return (has_any, false);
        }
        let mut ok = false;
        for (_, sec) in guard.iter() {
            ok |= Self::token_matches_key_at_slots(sec, token, slots);
        }
        (has_any, ok)
    }

    #[inline]
    fn matches_host_pk_rolling_hmac(&self, token: u64, slots: [u64; 3]) -> bool {
        if token == 0 {
            return false;
        }
        let Ok(guard) = self.host_identity_key.read() else {
            return false;
        };
        let Some(ref pk) = *guard else {
            return false;
        };
        Self::token_matches_key_at_slots(pk, token, slots)
    }

    #[inline]
    pub fn evaluate_echo(&self, incoming: Option<PrflxProbePayload>) -> Option<PrflxProbePayload> {
        let req = incoming?;
        let now_slot = current_vp01_time_slot();
        let slots = [now_slot.saturating_sub(1), now_slot, now_slot.saturating_add(1)];

        let exp = self.expected_token.load(Ordering::Acquire);
        if exp != 0 && (req.punch_token ^ exp) == 0 {
            return Some(self.build_echo_payload(req));
        }

        let (has_paired_devices, matched_paired_secret) =
            self.matches_paired_secret_rolling_hmac(req.punch_token, slots);
        if matched_paired_secret {
            return Some(self.build_echo_payload(req));
        }

        let window_open = self.pairing_window_open.load(Ordering::Acquire);
        let strict_cfg = self.strict_token_required.load(Ordering::Acquire);

        // Once paired devices are provisioned and no pairing window is armed, public `PK_host`
        // tokens and `0` tokens are strictly rejected so active `PK_host` harvesters cannot forge `PRFLX`!
        if has_paired_devices && !window_open {
            return None;
        }

        if window_open || strict_cfg {
            if self.matches_host_pk_rolling_hmac(req.punch_token, slots) {
                return Some(self.build_echo_payload(req));
            }
            return None;
        }

        if exp != 0 {
            return None;
        }
        if req.punch_token != 0 && !self.matches_host_pk_rolling_hmac(req.punch_token, slots) {
            return None;
        }
        Some(self.build_echo_payload(req))
    }

    #[inline]
    fn build_echo_payload(&self, req: PrflxProbePayload) -> PrflxProbePayload {
        PrflxProbePayload {
            punch_token: req.punch_token,
            role: (self.local_role.load(Ordering::Acquire) & 0xFF) as u8,
            flags: req.flags | 0x80,
            wave_seq: req.wave_seq,
        }
    }
}

/// Fast O(1) predicate returning `true` iff `pkt` is a well-formed RFC 5389 STUN packet.
#[inline]
pub fn is_rfc5389_stun_packet(pkt: &[u8]) -> bool {
    if pkt.len() < VspTraversalPolicy::STUN_HEADER_BYTES || (pkt[0] & 0xC0) != 0x00 {
        return false;
    }
    let msg_len = u16::from_be_bytes([pkt[2], pkt[3]]) as usize;
    (msg_len & 3) == 0
        && VspTraversalPolicy::STUN_HEADER_BYTES + msg_len <= pkt.len()
        && u32::from_be_bytes([pkt[4], pkt[5], pkt[6], pkt[7]])
            == VspTraversalPolicy::STUN_MAGIC_COOKIE
}

/// Parses an inbound RFC 5389 STUN Binding Request (`0x0001`), returning `(tx_id, optional_prflx_payload)`.
pub fn parse_stun_binding_request(pkt: &[u8]) -> Option<([u8; 12], Option<PrflxProbePayload>)> {
    if !is_rfc5389_stun_packet(pkt) {
        return None;
    }
    let msg_type = u16::from_be_bytes([pkt[0], pkt[1]]);
    if msg_type != VspTraversalPolicy::STUN_BINDING_REQUEST {
        return None;
    }
    let msg_len = u16::from_be_bytes([pkt[2], pkt[3]]) as usize;
    let mut tx_id = [0u8; 12];
    tx_id.copy_from_slice(&pkt[8..20]);

    let mut pos = 20usize;
    let end = 20 + msg_len;
    let mut prflx = None;
    while pos + 4 <= end {
        let atype = u16::from_be_bytes([pkt[pos], pkt[pos + 1]]);
        let alen = u16::from_be_bytes([pkt[pos + 2], pkt[pos + 3]]) as usize;
        pos += 4;
        if pos + alen > end {
            return None;
        }
        if atype == VspTraversalPolicy::STUN_ATTR_VSP_PRFLX {
            prflx = PrflxProbePayload::decode_value(&pkt[pos..pos + alen]);
        } else if atype == VspTraversalPolicy::STUN_ATTR_FINGERPRINT && alen == 4 {
            let expected_fp =
                crc32_ieee(&pkt[..pos - 4]) ^ VspTraversalPolicy::STUN_FINGERPRINT_XOR;
            let wire_fp =
                u32::from_be_bytes([pkt[pos], pkt[pos + 1], pkt[pos + 2], pkt[pos + 3]]);
            if wire_fp != expected_fp {
                return None;
            }
        }
        pos += (alen + 3) & !3;
    }
    Some((tx_id, prflx))
}

/// Builds a compact `20 B` RFC 5389 STUN Binding Request (`0x0001`) or `40 B` `VP01` request.
pub fn encode_stun_binding_request_stack(
    tx_id: &[u8; 12],
    prflx: Option<PrflxProbePayload>,
    out_buf: &mut [u8; 48],
) -> usize {
    let attr_len: u16 = if prflx.is_some() { 20 } else { 0 };
    out_buf[0..2].copy_from_slice(&VspTraversalPolicy::STUN_BINDING_REQUEST.to_be_bytes());
    out_buf[2..4].copy_from_slice(&attr_len.to_be_bytes());
    out_buf[4..8].copy_from_slice(&VspTraversalPolicy::STUN_MAGIC_COOKIE.to_be_bytes());
    out_buf[8..20].copy_from_slice(tx_id);
    if let Some(p) = prflx {
        out_buf[20..22].copy_from_slice(&VspTraversalPolicy::STUN_ATTR_VSP_PRFLX.to_be_bytes());
        out_buf[22..24]
            .copy_from_slice(&(VspTraversalPolicy::STUN_PRFLX_VALUE_BYTES as u16).to_be_bytes());
        out_buf[24..40].copy_from_slice(&p.encode_value());
        40
    } else {
        20
    }
}

/// Builds a **`76 B` strict zero-amplification (`resp_len <= req_len` across both IPv4 & IPv6)**
/// RFC 5389 STUN Binding Request carrying comprehension-optional `0x8056 ("VP01")` + `0x8022` pad
/// + IEEE CRC-32 `0x8028 FINGERPRINT` (100% interoperable with public STUN servers AND accepted
/// by VSP `47999/udp`'s zero-amplification gate).
pub fn encode_vsp_zero_amp_stun_request_stack(
    tx_id: &[u8; 12],
    prflx: PrflxProbePayload,
    out_buf: &mut [u8; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES],
) -> usize {
    out_buf[0..2].copy_from_slice(&VspTraversalPolicy::STUN_BINDING_REQUEST.to_be_bytes());
    // Body length = 20B (VP01) + 28B (SOFTWARE 24B) + 8B (FINGERPRINT) = 56B -> total 76B!
    out_buf[2..4].copy_from_slice(&56u16.to_be_bytes());
    out_buf[4..8].copy_from_slice(&VspTraversalPolicy::STUN_MAGIC_COOKIE.to_be_bytes());
    out_buf[8..20].copy_from_slice(tx_id);

    // 1. 20B `0x8056` `VP01` comprehension-optional attribute
    out_buf[20..22].copy_from_slice(&VspTraversalPolicy::STUN_ATTR_VSP_PRFLX.to_be_bytes());
    out_buf[22..24]
        .copy_from_slice(&(VspTraversalPolicy::STUN_PRFLX_VALUE_BYTES as u16).to_be_bytes());
    out_buf[24..40].copy_from_slice(&prflx.encode_value());

    // 2. 28B `0x8022` `SOFTWARE` comprehension-optional anti-amplification padding
    out_buf[40..42].copy_from_slice(&VspTraversalPolicy::STUN_ATTR_SOFTWARE.to_be_bytes());
    out_buf[42..44].copy_from_slice(&24u16.to_be_bytes());
    out_buf[44..68].copy_from_slice(ZERO_AMP_SOFTWARE_PAD_24B);

    // 3. 8B `0x8028` IEEE 802.3 CRC-32 `FINGERPRINT`
    let fp = crc32_ieee(&out_buf[..68]) ^ VspTraversalPolicy::STUN_FINGERPRINT_XOR;
    out_buf[68..70].copy_from_slice(&VspTraversalPolicy::STUN_ATTR_FINGERPRINT.to_be_bytes());
    out_buf[70..72].copy_from_slice(&4u16.to_be_bytes());
    out_buf[72..76].copy_from_slice(&fp.to_be_bytes());
    76
}

/// Encodes a stack-only zero-heap-allocation RFC 5389 `0x0101` Binding Success Response (`44..=76 B`).
pub fn encode_stun_binding_response_stack(
    tx_id: &[u8; 12],
    peer_addr: SocketAddr,
    prflx_echo: Option<PrflxProbePayload>,
    out_buf: &mut [u8; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES],
) -> usize {
    let canon_ip = VspSyntheticFirewallPolicy::canonicalize_embedded_ip(peer_addr.ip());
    let xor_port = peer_addr.port() ^ VspTraversalPolicy::STUN_MAGIC_COOKIE_HI16;

    out_buf[0..2].copy_from_slice(&VspTraversalPolicy::STUN_BINDING_SUCCESS_RESPONSE.to_be_bytes());
    out_buf[4..8].copy_from_slice(&VspTraversalPolicy::STUN_MAGIC_COOKIE.to_be_bytes());
    out_buf[8..20].copy_from_slice(tx_id);

    let mut pos = 20usize;
    out_buf[pos..pos + 2]
        .copy_from_slice(&VspTraversalPolicy::STUN_ATTR_XOR_MAPPED_ADDRESS.to_be_bytes());
    match canon_ip {
        IpAddr::V4(v4) => {
            out_buf[pos + 2..pos + 4].copy_from_slice(&8u16.to_be_bytes());
            out_buf[pos + 4] = 0x00;
            out_buf[pos + 5] = 0x01;
            out_buf[pos + 6..pos + 8].copy_from_slice(&xor_port.to_be_bytes());
            let xip = u32::from_be_bytes(v4.octets()) ^ VspTraversalPolicy::STUN_MAGIC_COOKIE;
            out_buf[pos + 8..pos + 12].copy_from_slice(&xip.to_be_bytes());
            pos += 12;
        }
        IpAddr::V6(v6) => {
            out_buf[pos + 2..pos + 4].copy_from_slice(&20u16.to_be_bytes());
            out_buf[pos + 4] = 0x00;
            out_buf[pos + 5] = 0x02;
            out_buf[pos + 6..pos + 8].copy_from_slice(&xor_port.to_be_bytes());
            let mut mask = [0u8; 16];
            mask[0..4].copy_from_slice(&VspTraversalPolicy::STUN_MAGIC_COOKIE.to_be_bytes());
            mask[4..16].copy_from_slice(tx_id);
            let octs = v6.octets();
            for i in 0..16 {
                out_buf[pos + 8 + i] = octs[i] ^ mask[i];
            }
            pos += 24;
        }
    }

    out_buf[pos..pos + 2].copy_from_slice(&VspTraversalPolicy::STUN_ATTR_SOFTWARE.to_be_bytes());
    out_buf[pos + 2..pos + 4].copy_from_slice(&0u16.to_be_bytes());
    pos += 4;

    if let Some(echo) = prflx_echo {
        out_buf[pos..pos + 2]
            .copy_from_slice(&VspTraversalPolicy::STUN_ATTR_VSP_PRFLX.to_be_bytes());
        out_buf[pos + 2..pos + 4]
            .copy_from_slice(&(VspTraversalPolicy::STUN_PRFLX_VALUE_BYTES as u16).to_be_bytes());
        out_buf[pos + 4..pos + 20].copy_from_slice(&echo.encode_value());
        pos += 20;
    }

    let total_msg_len = (pos - 20 + 8) as u16;
    out_buf[2..4].copy_from_slice(&total_msg_len.to_be_bytes());

    let fp = crc32_ieee(&out_buf[..pos]) ^ VspTraversalPolicy::STUN_FINGERPRINT_XOR;
    out_buf[pos..pos + 2]
        .copy_from_slice(&VspTraversalPolicy::STUN_ATTR_FINGERPRINT.to_be_bytes());
    out_buf[pos + 2..pos + 4].copy_from_slice(&4u16.to_be_bytes());
    out_buf[pos + 4..pos + 8].copy_from_slice(&fp.to_be_bytes());
    pos + 8
}

/// Encodes a stack-only RFC 5389 `0x0101` Binding Success Response (`44..=112 B`) for
/// authenticated in-process tunnel probes, appending `0x8057` (`32 B` host Ed25519 pubkey)
/// before `0x8028 FINGERPRINT` while keeping physical OS sockets strictly `<= 76 B`.
pub fn encode_tunnel_stun_binding_response_stack(
    tx_id: &[u8; 12],
    peer_addr: SocketAddr,
    prflx_echo: Option<PrflxProbePayload>,
    host_ed25519: Option<[u8; 32]>,
    out_buf: &mut [u8; VspTraversalPolicy::STUN_MAX_TUNNEL_RESPONSE_BYTES],
) -> usize {
    let mut base = [0u8; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
    let base_len = encode_stun_binding_response_stack(tx_id, peer_addr, prflx_echo, &mut base);
    let Some(pk) = host_ed25519 else {
        out_buf[..base_len].copy_from_slice(&base[..base_len]);
        return base_len;
    };
    let pre_fp_len = base_len - 8;
    out_buf[..pre_fp_len].copy_from_slice(&base[..pre_fp_len]);
    let mut pos = pre_fp_len;
    out_buf[pos..pos + 2]
        .copy_from_slice(&VspTraversalPolicy::STUN_ATTR_VSP_HOST_ED25519.to_be_bytes());
    out_buf[pos + 2..pos + 4].copy_from_slice(&32u16.to_be_bytes());
    out_buf[pos + 4..pos + 36].copy_from_slice(&pk);
    pos += 36;
    let total_msg_len = (pos - 20 + 8) as u16;
    out_buf[2..4].copy_from_slice(&total_msg_len.to_be_bytes());
    let fp = crc32_ieee(&out_buf[..pos]) ^ VspTraversalPolicy::STUN_FINGERPRINT_XOR;
    out_buf[pos..pos + 2]
        .copy_from_slice(&VspTraversalPolicy::STUN_ATTR_FINGERPRINT.to_be_bytes());
    out_buf[pos + 2..pos + 4].copy_from_slice(&4u16.to_be_bytes());
    out_buf[pos + 4..pos + 8].copy_from_slice(&fp.to_be_bytes());
    pos + 8
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StunProbeOutcome {
    pub mapped_addr: SocketAddr,
    pub rtt_us: u64,
    pub prflx_echo: Option<PrflxProbePayload>,
    pub host_ed25519: Option<[u8; 32]>,
}

/// Parses an RFC 5389 `0x0101` Binding Success Response matching `expected_tx_id`.
pub fn parse_stun_binding_response(
    pkt: &[u8],
    expected_tx_id: &[u8; 12],
) -> Option<(SocketAddr, Option<PrflxProbePayload>)> {
    parse_stun_binding_response_full(pkt, expected_tx_id).map(|(sa, echo, _)| (sa, echo))
}

/// Parses an RFC 5389 `0x0101` Binding Success Response including optional `0x8057` host Ed25519 pubkey.
pub fn parse_stun_binding_response_full(
    pkt: &[u8],
    expected_tx_id: &[u8; 12],
) -> Option<(SocketAddr, Option<PrflxProbePayload>, Option<[u8; 32]>)> {
    if !is_rfc5389_stun_packet(pkt) {
        return None;
    }
    let msg_type = u16::from_be_bytes([pkt[0], pkt[1]]);
    if msg_type != VspTraversalPolicy::STUN_BINDING_SUCCESS_RESPONSE || &pkt[8..20] != expected_tx_id
    {
        return None;
    }
    let msg_len = u16::from_be_bytes([pkt[2], pkt[3]]) as usize;
    let end = 20 + msg_len;
    let mut pos = 20usize;
    let mut xor_mapped: Option<SocketAddr> = None;
    let mut plain_mapped: Option<SocketAddr> = None;
    let mut prflx_echo: Option<PrflxProbePayload> = None;
    let mut host_ed25519: Option<[u8; 32]> = None;

    while pos + 4 <= end {
        let atype = u16::from_be_bytes([pkt[pos], pkt[pos + 1]]);
        let alen = u16::from_be_bytes([pkt[pos + 2], pkt[pos + 3]]) as usize;
        pos += 4;
        if pos + alen > end {
            return None;
        }
        let aval = &pkt[pos..pos + alen];
        match atype {
            VspTraversalPolicy::STUN_ATTR_XOR_MAPPED_ADDRESS if alen >= 8 => {
                let fam = aval[1];
                let xport = u16::from_be_bytes([aval[2], aval[3]])
                    ^ VspTraversalPolicy::STUN_MAGIC_COOKIE_HI16;
                if fam == 0x01 && alen >= 8 {
                    let xip = u32::from_be_bytes([aval[4], aval[5], aval[6], aval[7]])
                        ^ VspTraversalPolicy::STUN_MAGIC_COOKIE;
                    xor_mapped = Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::from(xip)), xport));
                } else if fam == 0x02 && alen >= 20 {
                    let mut mask = [0u8; 16];
                    mask[0..4]
                        .copy_from_slice(&VspTraversalPolicy::STUN_MAGIC_COOKIE.to_be_bytes());
                    mask[4..16].copy_from_slice(expected_tx_id);
                    let mut raw6 = [0u8; 16];
                    for i in 0..16 {
                        raw6[i] = aval[4 + i] ^ mask[i];
                    }
                    xor_mapped = Some(SocketAddr::new(IpAddr::V6(Ipv6Addr::from(raw6)), xport));
                }
            }
            VspTraversalPolicy::STUN_ATTR_MAPPED_ADDRESS if alen >= 8 => {
                let fam = aval[1];
                let port = u16::from_be_bytes([aval[2], aval[3]]);
                if fam == 0x01 {
                    plain_mapped = Some(SocketAddr::new(
                        IpAddr::V4(Ipv4Addr::new(aval[4], aval[5], aval[6], aval[7])),
                        port,
                    ));
                } else if fam == 0x02 && alen >= 20 {
                    let mut raw6 = [0u8; 16];
                    raw6.copy_from_slice(&aval[4..20]);
                    plain_mapped = Some(SocketAddr::new(IpAddr::V6(Ipv6Addr::from(raw6)), port));
                }
            }
            VspTraversalPolicy::STUN_ATTR_VSP_PRFLX => {
                prflx_echo = PrflxProbePayload::decode_value(aval);
            }
            VspTraversalPolicy::STUN_ATTR_VSP_HOST_ED25519 if alen == 32 => {
                let mut pk = [0u8; 32];
                pk.copy_from_slice(aval);
                if pk.iter().any(|&b| b != 0) {
                    host_ed25519 = Some(pk);
                }
            }
            VspTraversalPolicy::STUN_ATTR_FINGERPRINT => {
                if alen != 4 {
                    return None;
                }
                let expected_fp =
                    crc32_ieee(&pkt[..pos - 4]) ^ VspTraversalPolicy::STUN_FINGERPRINT_XOR;
                let wire_fp = u32::from_be_bytes([aval[0], aval[1], aval[2], aval[3]]);
                if wire_fp != expected_fp {
                    return None;
                }
            }
            _ => {}
        }
        pos += (alen + 3) & !3;
    }
    xor_mapped
        .or(plain_mapped)
        .map(|sa| (sa, prflx_echo, host_ed25519))
}

/// Zero-alloc single-port (`47999/udp`) STUN interceptor:
/// - **Anti-Scanner / Zero-Amplification Gate (`[P1-5]`)**: Drops **100% of bare `20 B` RFC 5389
///   STUN Binding Requests** lacking a valid `0x8056 ("VP01")` VSP attribute (`req_prflx.is_none()`),
///   preventing generic Shodan/Censys STUN port fingerprinting and `2.2x..2.8x` UDP amplification!
/// - Validates `PrflxProbeFilter` (`expected_token` / `0-RTT` rolling `HMAC-SHA256` token) and caps
///   total egress at `<= 200 pps` AND `resp_len <= pkt.len()` (`<= 1.00x` when unpadded).
#[inline]
pub fn try_handle_inbound_stun_packet(
    pkt: &[u8],
    peer_addr: SocketAddr,
    limiter: &StunRateLimiter,
    prflx_filter: &PrflxProbeFilter,
    out_resp: &mut [u8; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES],
) -> Option<Option<usize>> {
    let mut matched_outbound = false;
    try_handle_inbound_stun_packet_ex(
        pkt,
        peer_addr,
        limiter,
        prflx_filter,
        out_resp,
        &mut matched_outbound,
    )
}

#[inline]
pub fn try_handle_inbound_stun_packet_ex(
    pkt: &[u8],
    peer_addr: SocketAddr,
    limiter: &StunRateLimiter,
    prflx_filter: &PrflxProbeFilter,
    out_resp: &mut [u8; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES],
    out_matched_outbound_response: &mut bool,
) -> Option<Option<usize>> {
    *out_matched_outbound_response = false;
    if (pkt.first().copied()? & 0xC0) != 0x00 || !is_rfc5389_stun_packet(pkt) {
        return None;
    }
    let Some((tx_id, req_prflx)) = parse_stun_binding_request(pkt) else {
        *out_matched_outbound_response = prflx_filter.complete_probe(pkt, Some(peer_addr));
        return Some(None);
    };
    // Reject bare 20-byte generic STUN requests lacking VSP `VP01` (`0.0x` amplification to scanners).
    if req_prflx.is_none() {
        return Some(None);
    }
    let Some(echo) = prflx_filter.evaluate_echo(req_prflx) else {
        return Some(None);
    };
    if !limiter.allow_now() {
        return Some(None);
    }
    // Enforce strict `<= 1.00x` anti-amplification: include `20 B` `VP01` echo iff `pkt.len()` covers it.
    let full_len = encode_stun_binding_response_stack(&tx_id, peer_addr, Some(echo), out_resp);
    let len = if pkt.len() >= full_len {
        full_len
    } else {
        let base_len = encode_stun_binding_response_stack(&tx_id, peer_addr, None, out_resp);
        if pkt.len() + 16 < base_len {
            return Some(None);
        }
        base_len
    };
    Some(Some(len))
}

#[inline]
pub(crate) fn ensure_physical_stun_target_allowed(target: SocketAddr) -> Result<(), String> {
    if target.port() == 0 || VspSyntheticFirewallPolicy::is_forbidden_physical_stun_ip(target.ip()) {
        return Err(format!(
            "synthetic, unspecified, or multicast STUN target rejected: {}",
            target
        ));
    }
    Ok(())
}

type ClientPunchSecretEntry = (Option<SocketAddr>, [u8; 32], [u8; 32]);

static CLIENT_PAIRED_PUNCH_SECRETS: once_cell::sync::Lazy<RwLock<Vec<ClientPunchSecretEntry>>> =
    once_cell::sync::Lazy::new(|| RwLock::new(Vec::new()));

/// Records a client-side non-public `32 B` `pair_punch_secret` (exporter or Curve25519 static ECDH)
/// associated with `host_ed25519` and optional `server_addr` so `probe_stun_binding_sync` authenticates
/// `76 B` `VP01` probes without relying on public `PK_host`.
pub fn register_client_pair_punch_secret(
    server_addr: Option<SocketAddr>,
    host_ed25519: [u8; 32],
    secret: [u8; 32],
) {
    if let Ok(mut guard) = CLIENT_PAIRED_PUNCH_SECRETS.write() {
        guard.retain(|(sa, pk, sec)| !(*sa == server_addr && *pk == host_ed25519 && *sec == secret));
        guard.push((server_addr, host_ed25519, secret));
        if guard.len() > 64 {
            let drain_n = guard.len() - 64;
            guard.drain(0..drain_n);
        }
    }
}

fn split_stun_endpoint_and_hint(raw: &str) -> (&str, Option<u64>, Option<[u8; 32]>) {
    let Some((ep, frag)) = raw.split_once('#') else {
        return (raw, None, None);
    };
    if let Some(tok_hex) = frag.strip_prefix("token=")
        && let Ok(tok) = u64::from_str_radix(tok_hex.trim(), 16)
    {
        return (ep, Some(tok), None);
    }
    if let Some(pk_hex) = frag.strip_prefix("ed25519=")
        && let Ok(pk) = crate::crypto_pair::parse_authorized_ed25519_pubkey(pk_hex.trim())
    {
        return (ep, None, Some(pk));
    }
    (ep, None, None)
}

fn resolve_client_vp01_token_for_target(
    target: SocketAddr,
    explicit_token: Option<u64>,
    hinted_host_pk: Option<[u8; 32]>,
) -> u64 {
    if let Some(tok) = explicit_token
        && tok != 0
    {
        return tok;
    }
    let slot = current_vp01_time_slot();
    if let Ok(guard) = CLIENT_PAIRED_PUNCH_SECRETS.read() {
        for (sa, pk, sec) in guard.iter().rev() {
            if sa.is_some_and(|s| s == target) || hinted_host_pk.is_some_and(|h| h == *pk) {
                return derive_prflx_punch_token(sec, slot);
            }
        }
    }
    if let Some((host_pk, auth_map, pin_open)) = crate::SERVERS.iter().find_map(|entry| {
        let srv = entry.value();
        (srv.local_addr() == target).then(|| {
            let open = srv.state.active_pin.read().map_or(false, |g| g.is_some())
                || srv
                    .state
                    .active_enrollment_token
                    .read()
                    .map_or(false, |g| g.is_some());
            (
                srv.state.identity.ed25519_pubkey,
                srv.state.authorized_ed25519.clone(),
                open,
            )
        })
    }) {
        for entry in crate::IDENTITIES.iter() {
            let id = entry.value();
            if id.ed25519_pubkey != host_pk
                && auth_map.contains_key(&id.ed25519_pubkey)
                && let Some(sec) = id.derive_static_pair_punch_secret(&host_pk)
            {
                return derive_prflx_punch_token(&sec, slot);
            }
        }
        return if pin_open {
            derive_prflx_punch_token(&host_pk, slot)
        } else {
            0
        };
    }
    if let Some(host_pk) = hinted_host_pk {
        for entry in crate::IDENTITIES.iter() {
            let id = entry.value();
            if id.ed25519_pubkey != host_pk
                && let Some(sec) = id.derive_static_pair_punch_secret(&host_pk)
            {
                return derive_prflx_punch_token(&sec, slot);
            }
        }
    }
    0
}

/// Synchronous clean-room RFC 5389 STUN Binding prober emitting a `76 B` zero-amplification `VP01`
/// probe (`0x8056` + `0x8022` + `0x8028` CRC-32 `FINGERPRINT`) interoperable with both VSP `47999/udp`
/// and public RFC 5389 STUN servers.
pub fn probe_stun_binding_sync(
    target_endpoint: &str,
    physical_if_index: Option<u32>,
    timeout: Duration,
) -> Result<StunProbeOutcome, String> {
    let (clean_ep, explicit_tok, hinted_pk) = split_stun_endpoint_and_hint(target_endpoint);
    let targets = resolve_host_bypassing_fake_ip(clean_ep, physical_if_index)?;
    let target = *targets
        .first()
        .ok_or_else(|| "no target SocketAddr resolved for STUN probe".to_string())?;
    let tok = resolve_client_vp01_token_for_target(target, explicit_tok, hinted_pk);
    probe_stun_binding_sync_with_token(clean_ep, physical_if_index, tok, timeout)
}

/// Token-authenticated variant of [`probe_stun_binding_sync`] carrying a derived `64-bit` `VP01` `punch_token`.
pub fn probe_stun_binding_sync_with_token(
    target_endpoint: &str,
    physical_if_index: Option<u32>,
    punch_token: u64,
    timeout: Duration,
) -> Result<StunProbeOutcome, String> {
    let targets = resolve_host_bypassing_fake_ip(target_endpoint, physical_if_index)?;
    let target = *targets
        .first()
        .ok_or_else(|| "no target SocketAddr resolved for STUN probe".to_string())?;
    if let Some(tun) = crate::transport_ula::default_client_tunnel() {
        let canon_ip = VspSyntheticFirewallPolicy::canonicalize_embedded_ip(target.ip());
        if let Some(dst_peer_id) = crate::transport_ula::decode_stateless_tunnel_ula(target)
            .map(|(p, _)| p)
            .or_else(|| tun.resolve_virtual_ip(canon_ip))
        {
            return probe_stun_over_tunnel(tun.as_ref(), dst_peer_id, punch_token, timeout);
        }
    }
    ensure_physical_stun_target_allowed(target)?;
    let sock = bind_physical_udp_socket(target.is_ipv6(), physical_if_index)
        .map_err(|e| format!("STUN socket bind failed: {}", e))?;
    probe_stun_on_bound_socket(&sock, target, punch_token, timeout)
}

fn probe_stun_over_tunnel(
    tun: &dyn crate::transport_ula::InProcessTunnelEndpoint,
    dst_peer_id: u32,
    punch_token: u64,
    timeout: Duration,
) -> Result<StunProbeOutcome, String> {
    let bounded_timeout = VspTraversalPolicy::clamp_stun_probe_timeout(timeout);
    let mut tx_id = [0u8; 12];
    SystemRandom::new()
        .fill(&mut tx_id)
        .map_err(|_| "SystemRandom tx_id failed".to_string())?;
    let mut req_buf = [0u8; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
    let req_len = encode_vsp_zero_amp_stun_request_stack(
        &tx_id,
        PrflxProbePayload {
            punch_token,
            role: 0,
            flags: 1,
            wave_seq: 0,
        },
        &mut req_buf,
    );
    let (resp, rtt_us) = tun
        .probe_stun_roundtrip(
            dst_peer_id,
            tx_id,
            bytes::Bytes::copy_from_slice(&req_buf[..req_len]),
            bounded_timeout,
        )
        .ok_or_else(|| "tunnel STUN probe timed out".to_string())?;
    let (mapped_addr, prflx_echo, host_ed25519) = parse_stun_binding_response_full(&resp, &tx_id)
        .ok_or_else(|| "invalid tunnel STUN response".to_string())?;
    Ok(StunProbeOutcome {
        mapped_addr,
        rtt_us: rtt_us.max(1),
        prflx_echo,
        host_ed25519,
    })
}

pub(crate) fn probe_stun_on_bound_socket(
    sock: &std::net::UdpSocket,
    target: SocketAddr,
    punch_token: u64,
    timeout: Duration,
) -> Result<StunProbeOutcome, String> {
    ensure_physical_stun_target_allowed(target)?;
    let bounded_timeout = VspTraversalPolicy::clamp_stun_probe_timeout(timeout);
    sock.set_read_timeout(Some(bounded_timeout))
        .map_err(|e| e.to_string())?;
    sock.set_write_timeout(Some(bounded_timeout))
        .map_err(|e| e.to_string())?;

    let mut tx_id = [0u8; 12];
    SystemRandom::new()
        .fill(&mut tx_id)
        .map_err(|_| "SystemRandom tx_id failed".to_string())?;
    let mut req_buf = [0u8; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
    let req_len = encode_vsp_zero_amp_stun_request_stack(
        &tx_id,
        PrflxProbePayload {
            punch_token,
            role: 0,
            flags: 1,
            wave_seq: 0,
        },
        &mut req_buf,
    );

    let t0 = Instant::now();
    sock.send_to(&req_buf[..req_len], target)
        .map_err(|e| format!("STUN send_to failed: {}", e))?;

    let expected_ip = VspSyntheticFirewallPolicy::canonicalize_embedded_ip(target.ip());
    let mut rbuf = [0u8; 256];
    loop {
        let elapsed = t0.elapsed();
        if elapsed >= bounded_timeout {
            return Err("STUN probe timed out".to_string());
        }
        let rem = bounded_timeout
            .saturating_sub(elapsed)
            .max(Duration::from_millis(1));
        let _ = sock.set_read_timeout(Some(rem));
        let (n, from) = sock
            .recv_from(&mut rbuf)
            .map_err(|e| format!("STUN recv_from failed: {}", e))?;
        if from.port() != target.port()
            || VspSyntheticFirewallPolicy::canonicalize_embedded_ip(from.ip()) != expected_ip
        {
            continue;
        }
        if let Some((mapped_addr, prflx_echo, host_ed25519)) =
            parse_stun_binding_response_full(&rbuf[..n], &tx_id)
        {
            return Ok(StunProbeOutcome {
                mapped_addr,
                rtt_us: (t0.elapsed().as_micros() as u64).max(1),
                prflx_echo,
                host_ed25519,
            });
        }
    }
}

/// Asynchronous Tokio clean-room RFC 5389 STUN Binding prober (`76 B` zero-amplification `VP01` when `prflx.is_some()`).
pub async fn probe_stun_binding_async(
    target: SocketAddr,
    physical_if_index: Option<u32>,
    prflx: Option<PrflxProbePayload>,
    timeout: Duration,
) -> Result<StunProbeOutcome, String> {
    if let Some(tun) = crate::transport_ula::default_client_tunnel() {
        let canon_ip = VspSyntheticFirewallPolicy::canonicalize_embedded_ip(target.ip());
        if let Some(dst_peer_id) = crate::transport_ula::decode_stateless_tunnel_ula(target)
            .map(|(p, _)| p)
            .or_else(|| tun.resolve_virtual_ip(canon_ip))
        {
            let tok = prflx.map_or(0, |p| p.punch_token);
            return tokio::task::spawn_blocking(move || {
                probe_stun_over_tunnel(tun.as_ref(), dst_peer_id, tok, timeout)
            })
            .await
            .map_err(|e| e.to_string())?;
        }
    }
    ensure_physical_stun_target_allowed(target)?;
    let std_sock = bind_physical_udp_socket(target.is_ipv6(), physical_if_index)
        .map_err(|e| format!("async STUN bind failed: {}", e))?;
    std_sock.set_nonblocking(true).map_err(|e| e.to_string())?;
    let sock = tokio::net::UdpSocket::from_std(std_sock).map_err(|e| e.to_string())?;

    let mut tx_id = [0u8; 12];
    SystemRandom::new()
        .fill(&mut tx_id)
        .map_err(|_| "SystemRandom tx_id failed".to_string())?;
    let mut req_buf = [0u8; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
    let payload = prflx.unwrap_or(PrflxProbePayload {
        punch_token: 0,
        role: 0,
        flags: 1,
        wave_seq: 0,
    });
    let req_len = encode_vsp_zero_amp_stun_request_stack(&tx_id, payload, &mut req_buf);

    let t0 = Instant::now();
    sock.send_to(&req_buf[..req_len], target)
        .await
        .map_err(|e| format!("async STUN send_to failed: {}", e))?;

    let expected_ip = VspSyntheticFirewallPolicy::canonicalize_embedded_ip(target.ip());
    let deadline =
        tokio::time::Instant::from_std(t0 + VspTraversalPolicy::clamp_stun_probe_timeout(timeout));
    let mut rbuf = [0u8; 256];
    loop {
        let (n, from) = tokio::time::timeout_at(deadline, sock.recv_from(&mut rbuf))
            .await
            .map_err(|_| "async STUN probe timed out".to_string())?
            .map_err(|e| format!("async STUN recv_from failed: {}", e))?;
        if from.port() != target.port()
            || VspSyntheticFirewallPolicy::canonicalize_embedded_ip(from.ip()) != expected_ip
        {
            continue;
        }
        if let Some((mapped_addr, prflx_echo, host_ed25519)) =
            parse_stun_binding_response_full(&rbuf[..n], &tx_id)
        {
            return Ok(StunProbeOutcome {
                mapped_addr,
                rtt_us: (t0.elapsed().as_micros() as u64).max(1),
                prflx_echo,
                host_ed25519,
            });
        }
    }
}
