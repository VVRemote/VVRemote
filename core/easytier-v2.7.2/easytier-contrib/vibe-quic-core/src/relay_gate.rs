//! Single-UDP-Port Signaling vs. Media Split Relay Circuit Breaker driven purely by `TransportLinkClass`.
//!
//! Zero coupling to any overlay library's internal routing cost numbers inside the core state machine:
//! - `TransportLinkClass::DirectPhysical` / `TransportLinkClass::PunchedP2p` -> full bitrate allowed.
//! - `TransportLinkClass::MeteredRelay { ceiling_kbps }` -> trips (`0` video bytes sent + emits
//!   `NOTICE_RELAY_CIRCUIT_TRIPPED` once per relay transition) unless single-session relay is
//!   authorized, in which case bitrate is capped at `ceiling_kbps.unwrap_or(relay_max_bitrate_kbps)`
//!   (defaulting to `VspMigrationPolicy::DEFAULT_RELAY_CEILING_KBPS = 12,000 kbps`).

use std::num::NonZeroU32;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::net_policy::VspMigrationPolicy;
use crate::transport::TransportLinkClass;

pub const DEFAULT_RELAY_MAX_BITRATE_KBPS: u32 = VspMigrationPolicy::DEFAULT_RELAY_CEILING_KBPS;

/// Thin C-ABI boundary adapter converting legacy hop count (`0 = Direct`, `1 = P2P`, `>= 2 = MeteredRelay`)
/// into `TransportLinkClass` at the FFI boundary only.
#[inline]
pub fn link_class_from_legacy_hops(hops: u8) -> TransportLinkClass {
    match hops {
        0 => TransportLinkClass::DirectPhysical,
        1 => TransportLinkClass::PunchedP2p,
        _ => TransportLinkClass::MeteredRelay { ceiling_kbps: None },
    }
}

#[inline]
pub fn legacy_hops_indicator(link_class: TransportLinkClass) -> u32 {
    match link_class {
        TransportLinkClass::DirectPhysical => 0,
        TransportLinkClass::PunchedP2p => 1,
        TransportLinkClass::MeteredRelay { .. } => 2,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaGateVerdict {
    /// `DirectPhysical` or `PunchedP2p`: full bitrate allowed.
    AllowedDirectOrP2p,
    /// User authorized single-session metered relay: allowed with relay ceiling cap.
    AllowedRelayCapped { max_bitrate_kbps: u32 },
    /// `MeteredRelay` active without single-session relay authorization: `0` video bytes sent.
    BlockedRelayCircuitTripped { emit_client_notice: bool },
}

#[derive(Debug)]
pub struct RelayCircuitBreaker {
    link_class: RwLock<TransportLinkClass>,
    allow_single_session_relay: AtomicBool,
    relay_max_bitrate_kbps: AtomicU32,
    tripped_notice_latched: AtomicBool,
    dropped_video_shards: AtomicU32,
}

impl Default for RelayCircuitBreaker {
    fn default() -> Self {
        Self::new()
    }
}

impl RelayCircuitBreaker {
    pub fn new() -> Self {
        Self {
            link_class: RwLock::new(TransportLinkClass::DirectPhysical),
            allow_single_session_relay: AtomicBool::new(false),
            relay_max_bitrate_kbps: AtomicU32::new(DEFAULT_RELAY_MAX_BITRATE_KBPS),
            tripped_notice_latched: AtomicBool::new(false),
            dropped_video_shards: AtomicU32::new(0),
        }
    }

    /// Updates active `TransportLinkClass` and returns `true` iff the link class changed,
    /// indicating that `VibeGCC` and client `E2eBottleneckAnalyzer` must re-anchor baselines.
    pub fn update_link_class(&self, next_class: TransportLinkClass) -> bool {
        let mut guard = self.link_class.write().unwrap();
        let prev = *guard;
        *guard = next_class;
        drop(guard);

        if !matches!(next_class, TransportLinkClass::MeteredRelay { .. }) {
            self.tripped_notice_latched.store(false, Ordering::Release);
        }
        prev != next_class
    }

    #[inline]
    pub fn link_class(&self) -> TransportLinkClass {
        *self.link_class.read().unwrap()
    }

    #[inline]
    pub fn waiting_for_consent(&self) -> bool {
        !self.is_single_session_relay_allowed() && self.is_metered_relay()
    }

    #[inline]
    pub fn is_metered_relay(&self) -> bool {
        matches!(self.link_class(), TransportLinkClass::MeteredRelay { .. })
    }

    /// Configures session-scoped relay authorization (reset to `false` on session teardown).
    pub fn set_relay_policy(&self, allow_single_session: bool, max_relay_kbps: u32) {
        let clamped_cap = if max_relay_kbps == 0 {
            DEFAULT_RELAY_MAX_BITRATE_KBPS
        } else {
            max_relay_kbps.clamp(1_500, 250_000)
        };
        self.relay_max_bitrate_kbps
            .store(clamped_cap, Ordering::Release);
        self.allow_single_session_relay
            .store(allow_single_session, Ordering::Release);
        if allow_single_session {
            self.tripped_notice_latched.store(false, Ordering::Release);
        }
    }

    pub fn reset_session_authorization(&self) {
        self.allow_single_session_relay
            .store(false, Ordering::Release);
        self.tripped_notice_latched.store(false, Ordering::Release);
    }

    #[inline]
    pub fn is_single_session_relay_allowed(&self) -> bool {
        self.allow_single_session_relay.load(Ordering::Acquire)
    }

    #[inline]
    pub fn relay_max_bitrate_kbps(&self) -> u32 {
        self.relay_max_bitrate_kbps.load(Ordering::Acquire)
    }

    /// Computes effective relay bitrate ceiling when on `MeteredRelay`:
    /// `ceiling_kbps.map(NonZeroU32::get).unwrap_or(relay_max_bitrate_kbps)`.
    #[inline]
    pub fn effective_bitrate_cap_kbps(&self) -> Option<u32> {
        match self.link_class() {
            TransportLinkClass::DirectPhysical | TransportLinkClass::PunchedP2p => None,
            TransportLinkClass::MeteredRelay { ceiling_kbps } => {
                let policy_cap = self.relay_max_bitrate_kbps();
                Some(
                    ceiling_kbps
                        .map(NonZeroU32::get)
                        .map_or(policy_cap, |link_cap| link_cap.min(policy_cap)),
                )
            }
        }
    }

    #[inline]
    pub fn dropped_video_shards(&self) -> u32 {
        self.dropped_video_shards.load(Ordering::Relaxed)
    }

    /// Hot-path media gate evaluated prior to transmitting any `DGRAM_VIDEO_SHARD` or `VVF1` frame.
    #[inline]
    pub fn evaluate_media_send(&self) -> MediaGateVerdict {
        match self.link_class() {
            TransportLinkClass::DirectPhysical | TransportLinkClass::PunchedP2p => {
                MediaGateVerdict::AllowedDirectOrP2p
            }
            TransportLinkClass::MeteredRelay { ceiling_kbps } => {
                if self.allow_single_session_relay.load(Ordering::Relaxed) {
                    let policy_cap = self.relay_max_bitrate_kbps.load(Ordering::Relaxed);
                    let max_bitrate_kbps = ceiling_kbps
                        .map(NonZeroU32::get)
                        .map_or(policy_cap, |c| c.min(policy_cap));
                    return MediaGateVerdict::AllowedRelayCapped { max_bitrate_kbps };
                }
                self.dropped_video_shards.fetch_add(1, Ordering::Relaxed);
                let first_trip = self
                    .tripped_notice_latched
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
                    .is_ok();
                MediaGateVerdict::BlockedRelayCircuitTripped {
                    emit_client_notice: first_trip,
                }
            }
        }
    }
}
