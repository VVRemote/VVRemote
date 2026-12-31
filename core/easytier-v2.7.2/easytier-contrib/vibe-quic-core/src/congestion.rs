//! VSP/1 v1.2 Transport Congestion, RFC 8298 / RFC 9330 / draft-ietf-ccwg-rfc8298bis-screamv2 `SCReAMv2` Dynamic Pacing Slack
//! (`1.35x` steady direct -> `1.10x` overuse/ECN-CE/clamp), Scavenger Residual-Bandwidth Coupling,
//! Track-A `VVF1` Video Uni-Stream BDP Exemption, Unified RFC 8899 DPLPMTUD (`1,200..=1,452 B`),
//! Dual-Gate Post-Migration Unclamp, and 5G CGNAT Keep-Alive.

use std::any::Any;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use quinn::{EndpointConfig, MtuDiscoveryConfig, TransportConfig, VarInt};
use quinn_proto::RttEstimator;
use quinn_proto::congestion::{Controller, ControllerFactory};

use crate::net_policy::{VspMigrationPolicy, VspMtuPolicy, VspScreamPacingPolicy};

#[cfg(test)]
mod tests;

pub const QUIC_MIN_SAFE_MTU: u16 = VspMtuPolicy::QUIC_MIN_SAFE_MTU;
pub const QUIC_MAX_DPLPMTUD_UPPER_BOUND: u16 = VspMtuPolicy::QUIC_MAX_DPLPMTUD_UPPER_BOUND;
pub const QUIC_OVERLAY_DPLPMTUD_UPPER_BOUND: u16 = VspMtuPolicy::QUIC_OVERLAY_DPLPMTUD_UPPER_BOUND;
pub const VSP_QUIC_CID_LEN: usize = VspMtuPolicy::VSP_QUIC_CID_LEN;
pub const MAX_CONCURRENT_UNI_STREAMS: u32 = 256;
pub(crate) const DATAGRAM_TX_BYTES: usize = 4 * 1024 * 1024;
pub const MIN_CWND_BYTES: u64 = 64 * 1024;
pub const MAX_CWND_BYTES: u64 = 16 * 1024 * 1024;
pub const UNI_VIDEO_STREAM_RECV_WINDOW_BYTES: u32 = 4 * 1024 * 1024;
pub const CONN_STREAM_WINDOW_BYTES: u32 = 16 * 1024 * 1024;

const DEFAULT_INIT_BITRATE_KBPS: u64 = 50_000;
const VIDEO_ACTIVITY_DECAY_NS: u64 = 150_000_000;
const BULK_HEADROOM_LEASE_NS: u64 = 250_000_000;
const VIDEO_RATE_WINDOW_NS: u64 = 100_000_000;
pub const MIGRATION_UNVALIDATED_CAP_KBPS: u64 = VspMigrationPolicy::MIGRATION_UNVERIFIED_CLAMP_KBPS;
pub const MIGRATION_VERIFIED_CREDIT_MIN_BYTES: u64 =
    VspMigrationPolicy::MIGRATION_VERIFIED_CREDIT_BYTES;
const POST_HANDOVER_MIN_FLOOR_SRTT_US: u64 = VspMigrationPolicy::POST_HANDOVER_MIN_FLOOR_SRTT_US;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathMtuClass {
    DirectLan,
    OverlayTunnel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepAliveTier {
    ActiveStream,
    ForegroundPresence,
}

pub struct ActiveUniVideoCwndGuard {
    pacing: Arc<SharedGccPacingHandle>,
    lease_until_ns: u64,
}

impl ActiveUniVideoCwndGuard {
    // During a write the guard itself elevates CWND. Only FIN commits the
    // remaining serialization time. Dropping an unfinished write must not
    // clear an overlapping frame's lease or extend it past its own deadline.
    pub(crate) fn finished(self) -> ActiveUniVideoTailAckGuard {
        self.pacing.video_uni_cwnd_lease_until_ns
            .fetch_max(self.lease_until_ns, Ordering::AcqRel);
        self.pacing.enter_video_uni_tail_ack()
    }
}

impl Drop for ActiveUniVideoCwndGuard {
    fn drop(&mut self) {
        self.pacing.active_video_uni_streams.fetch_sub(1, Ordering::AcqRel);
    }
}

pub struct ActiveUniVideoTailAckGuard {
    pacing: Arc<SharedGccPacingHandle>,
}

impl Drop for ActiveUniVideoTailAckGuard {
    fn drop(&mut self) {
        self.pacing.active_video_uni_tail_acks.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Debug, Default)]
struct MigrationGate {
    started: Option<Instant>,
    owner: Option<Arc<()>>,
    feedback: bool,
    credit: u64,
}

/// Lock-free steady-state pacing. Only migration transitions and their first
/// ACKs serialize proof updates, so an old proof cannot clear a newer clamp.
/// Shared between
/// `VibeGccController`, `ServerQuicVideoChannel`, and `quinn`'s `VibePacedCeilingController`.
#[derive(Debug)]
pub struct SharedGccPacingHandle {
    boot_mono: Instant,
    target_kbps: AtomicU64,
    measured_video_kbps: AtomicU64,
    last_video_send_ns: AtomicU64,
    window_start_ns: AtomicU64,
    window_accum_bytes: AtomicU64,
    bulk_active_until_ns: AtomicU64,
    file_backoff_until_ns: AtomicU64,
    next_file_chunk: tokio::sync::Mutex<Option<tokio::time::Instant>>,
    migration_epoch_gen: AtomicU64,
    migration_clamp_active: AtomicBool,
    migration_path_validated: AtomicBool,
    migration: Mutex<MigrationGate>,
    video_uni_cwnd_lease_until_ns: AtomicU64,
    active_video_uni_streams: AtomicU32,
    active_video_uni_tail_acks: AtomicU32,
    scream_pacing_slack_x100: AtomicU16,
    transport_congestion_events: AtomicU64,
    desktop_idle: AtomicBool,
}

impl Default for SharedGccPacingHandle {
    fn default() -> Self {
        Self::new(DEFAULT_INIT_BITRATE_KBPS as u32)
    }
}

impl SharedGccPacingHandle {
    pub fn new(initial_kbps: u32) -> Self {
        Self {
            boot_mono: Instant::now(),
            target_kbps: AtomicU64::new((initial_kbps.max(2_000)) as u64),
            measured_video_kbps: AtomicU64::new(0),
            last_video_send_ns: AtomicU64::new(0),
            window_start_ns: AtomicU64::new(0),
            window_accum_bytes: AtomicU64::new(0),
            bulk_active_until_ns: AtomicU64::new(0),
            file_backoff_until_ns: AtomicU64::new(0),
            next_file_chunk: tokio::sync::Mutex::new(None),
            migration_epoch_gen: AtomicU64::new(0),
            migration_clamp_active: AtomicBool::new(false),
            migration_path_validated: AtomicBool::new(false),
            migration: Mutex::new(MigrationGate::default()),
            video_uni_cwnd_lease_until_ns: AtomicU64::new(0),
            active_video_uni_streams: AtomicU32::new(0),
            active_video_uni_tail_acks: AtomicU32::new(0),
            scream_pacing_slack_x100: AtomicU16::new(
                VspScreamPacingPolicy::STEADY_DIRECT_PACING_SLACK_X100,
            ),
            transport_congestion_events: AtomicU64::new(0),
            desktop_idle: AtomicBool::new(false),
        }
    }

    #[inline]
    fn now_ns(&self) -> u64 {
        (self.boot_mono.elapsed().as_nanos() as u64).max(1)
    }

    #[inline]
    pub fn migration_generation(&self) -> u64 {
        self.migration_epoch_gen.load(Ordering::Acquire)
    }

    /// Returns the active `SCReAMv2` pacing burst slack (`135` = `1.35x` steady direct; `110` = `1.10x` on clamp/overuse).
    #[inline]
    pub fn pacing_burst_slack_x100(&self) -> u16 {
        if self.is_migration_clamp_active() {
            VspScreamPacingPolicy::TIGHT_OVERUSE_OR_CLAMP_SLACK_X100
        } else {
            self.scream_pacing_slack_x100.load(Ordering::Acquire)
        }
    }

    #[inline]
    pub fn set_pacing_burst_slack_x100(&self, slack_x100: u16) {
        self.scream_pacing_slack_x100
            .store(slack_x100.clamp(100, 150), Ordering::Release);
    }

    /// Computes the `SCReAMv2` burst-slack-adjusted transmitter pacing ceiling (`kbps`).
    #[inline]
    pub fn effective_paced_ceiling_kbps(&self) -> u64 {
        let enc_kbps = u64::from(self.effective_encoder_bitrate_kbps());
        (enc_kbps.saturating_mul(u64::from(self.pacing_burst_slack_x100()))) / 100
    }

    #[inline]
    pub fn note_transport_congestion_event(&self) {
        self.transport_congestion_events.fetch_add(1, Ordering::AcqRel);
        self.file_backoff_until_ns.fetch_max(
            self.now_ns().saturating_add(BULK_HEADROOM_LEASE_NS), Ordering::Release,
        );
        self.scream_pacing_slack_x100.store(
            VspScreamPacingPolicy::TIGHT_OVERUSE_OR_CLAMP_SLACK_X100,
            Ordering::Release,
        );
    }

    #[inline]
    pub fn transport_congestion_events(&self) -> u64 {
        self.transport_congestion_events.load(Ordering::Acquire)
    }

    #[inline]
    pub fn enter_video_uni_stream(self: &Arc<Self>) -> ActiveUniVideoCwndGuard {
        self.active_video_uni_streams.fetch_add(1, Ordering::AcqRel);
        ActiveUniVideoCwndGuard { pacing: self.clone(), lease_until_ns: 0 }
    }

    #[inline]
    pub(crate) fn enter_video_write(self: &Arc<Self>, bytes: usize) -> ActiveUniVideoCwndGuard {
        let mut guard = self.enter_video_uni_stream();
        guard.lease_until_ns = self.serialization_deadline(bytes);
        guard
    }

    #[inline]
    pub fn enter_video_uni_tail_ack(self: &Arc<Self>) -> ActiveUniVideoTailAckGuard {
        self.active_video_uni_tail_acks.fetch_add(1, Ordering::AcqRel);
        ActiveUniVideoTailAckGuard { pacing: self.clone() }
    }

    #[inline]
    pub fn active_video_uni_stream_count(&self) -> u32 {
        self.active_video_uni_streams.load(Ordering::Acquire)
    }

    #[inline]
    pub fn is_video_uni_tail_ack_pending(&self) -> bool {
        self.active_video_uni_tail_acks.load(Ordering::Acquire) > 0
    }

    #[inline]
    fn serialization_deadline(&self, wire_bytes: usize) -> u64 {
        let eff_kbps = self.effective_paced_ceiling_kbps().max(2_000);
        let ser_ns = ((wire_bytes as u64).saturating_mul(8_000_000) / eff_kbps)
            .clamp(2_000_000, 180_000_000);
        self.now_ns().saturating_add(ser_ns)
    }

    #[inline]
    pub fn arm_video_uni_serialization_lease(&self, wire_bytes: usize) {
        self.video_uni_cwnd_lease_until_ns
            .fetch_max(self.serialization_deadline(wire_bytes), Ordering::AcqRel);
    }

    #[inline]
    pub fn is_video_uni_cwnd_elevated(&self) -> bool {
        if self.active_video_uni_streams.load(Ordering::Acquire) > 0 {
            return true;
        }
        let until = self.video_uni_cwnd_lease_until_ns.load(Ordering::Acquire);
        until != 0 && self.now_ns() <= until
    }

    #[inline]
    pub fn update_recommended_kbps(&self, kbps: u32) {
        self.target_kbps.store((kbps.max(2_000)) as u64, Ordering::Relaxed);
    }

    #[inline]
    pub fn recommended_kbps(&self) -> u64 {
        self.target_kbps.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn set_desktop_idle(&self, idle: bool) {
        self.desktop_idle.store(idle, Ordering::Release);
        if idle {
            self.measured_video_kbps.store(0, Ordering::Relaxed);
        }
    }

    #[inline]
    pub fn is_desktop_idle(&self) -> bool {
        self.desktop_idle.load(Ordering::Acquire)
    }

    pub fn record_video_bytes_sent(&self, bytes: usize) {
        if bytes == 0 {
            return;
        }
        let now = self.now_ns();
        self.last_video_send_ns.store(now, Ordering::Relaxed);
        let win_start = self.window_start_ns.load(Ordering::Relaxed);
        if win_start == 0 {
            self.window_start_ns.store(now, Ordering::Relaxed);
            self.window_accum_bytes.store(bytes as u64, Ordering::Relaxed);
            return;
        }
        let prev_bytes =
            self.window_accum_bytes.fetch_add(bytes as u64, Ordering::Relaxed) + (bytes as u64);
        let elapsed_ns = now.saturating_sub(win_start);
        if elapsed_ns >= VIDEO_RATE_WINDOW_NS
            && self
                .window_start_ns
                .compare_exchange(win_start, now, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
        {
            self.window_accum_bytes.store(0, Ordering::Relaxed);
            let sample_kbps = prev_bytes.saturating_mul(8_000_000) / elapsed_ns.max(1);
            let old = self.measured_video_kbps.load(Ordering::Relaxed);
            let smoothed = if old == 0 { sample_kbps } else { (old * 3 + sample_kbps * 5) / 8 };
            self.measured_video_kbps.store(smoothed, Ordering::Relaxed);
        }
    }

    #[inline]
    pub fn set_measured_video_kbps(&self, video_kbps: u32) {
        let now = self.now_ns();
        self.last_video_send_ns
            .store(if video_kbps > 0 { now } else { 0 }, Ordering::Relaxed);
        self.measured_video_kbps.store(video_kbps as u64, Ordering::Relaxed);
    }

    #[inline]
    pub fn notify_bulk_stream_activity(&self, bytes: usize) {
        if bytes >= 4096 {
            self.bulk_active_until_ns
                .store(self.now_ns().saturating_add(BULK_HEADROOM_LEASE_NS), Ordering::Release);
        }
    }

    #[inline]
    pub fn is_bulk_stream_active(&self) -> bool {
        let until = self.bulk_active_until_ns.load(Ordering::Acquire);
        until != 0 && self.now_ns() <= until
    }

    fn residual_kbps(target: u64, video: u64) -> u64 {
        target.saturating_sub(video).max((target * 12 / 100).max(1_000))
    }

    // Never borrow the temporary IDR window for a file. A sender without
    // outgoing video still backs off briefly on local QUIC loss/ECN.
    fn file_budget_kbps(&self) -> Option<u64> {
        let target = self.recommended_kbps();
        let video = self.effective_video_kbps();
        if self.is_migration_clamp_active() {
            return Some(Self::residual_kbps(target.min(MIGRATION_UNVALIDATED_CAP_KBPS), target));
        }
        if self.is_video_uni_cwnd_elevated() || self.is_video_uni_tail_ack_pending()
            || self.now_ns() <= self.file_backoff_until_ns.load(Ordering::Acquire)
            || (video > 0 && self.pacing_burst_slack_x100()
                <= VspScreamPacingPolicy::TIGHT_OVERUSE_OR_CLAMP_SLACK_X100)
        {
            return Some(Self::residual_kbps(target, target));
        }
        (video > 0).then(|| Self::residual_kbps(target, video))
    }

    // The path CWND includes media. Enforce the residual separately, once
    // across all file workers. Only the timer is serialized, never QUIC I/O.
    pub(crate) async fn wait_for_file_budget(&self, mut bytes: usize) {
        use tokio::time::{Instant, sleep_until};

        // Let the existing frame encoder reject oversized payloads immediately.
        if bytes > crate::protocol::MAX_CONTROL_FRAME_BYTES {
            return;
        }
        let yield_until = Instant::now() + Duration::from_millis(16);
        while bytes > 0 {
            let mut next = self.next_file_chunk.lock().await;
            loop {
                let Some(kbps) = self.file_budget_kbps() else {
                    *next = None;
                    return;
                };
                let now = Instant::now();
                if let Some(due) = *next && due > now {
                    sleep_until(due.min(now + Duration::from_millis(50))).await;
                    continue;
                }
                if now < yield_until && self.is_video_uni_cwnd_elevated() {
                    sleep_until(yield_until.min(now + Duration::from_millis(4))).await;
                    continue;
                }
                let n = bytes.min(crate::file_transfer::FILE_CHUNK_BYTES);
                *next = Some(now + Duration::from_nanos((n as u64 * 8_000_000).div_ceil(kbps)));
                bytes -= n;
                break;
            }
        }
    }

    #[inline]
    pub fn effective_video_kbps(&self) -> u64 {
        if self.is_desktop_idle() {
            return 0;
        }
        let last_ns = self.last_video_send_ns.load(Ordering::Relaxed);
        if last_ns == 0 || self.now_ns().saturating_sub(last_ns) > VIDEO_ACTIVITY_DECAY_NS {
            return 0;
        }
        self.measured_video_kbps.load(Ordering::Relaxed)
    }

    /// `[P0-2]` Enters `18,000 kbps` post-migration clamp + `1.10x` tight `SCReAMv2` pacing slack.
    #[inline]
    pub fn enter_migration_unvalidated_clamp(&self, _stale_pre_handover_srtt_us: u64) {
        self.begin_migration(None);
    }

    pub(crate) fn enter_connection_migration(&self, conn: &quinn::Connection) {
        // Quinn clones the active path controller. Status, file and clipboard
        // connections share our pacing handle but never this controller token.
        let owner = conn.congestion_state().into_any()
            .downcast::<VibePacedCeilingController>()
            .map(|ctrl| ctrl.path_token.clone())
            .unwrap_or_default();
        self.begin_migration(Some(owner));
    }

    fn begin_migration(&self, owner: Option<Arc<()>>) {
        let mut gate = self.migration.lock().unwrap();
        *gate = MigrationGate { started: Some(Instant::now()), owner, ..Default::default() };
        self.migration_clamp_active.store(true, Ordering::Release);
        self.migration_path_validated.store(false, Ordering::Release);
        self.scream_pacing_slack_x100.store(
            VspScreamPacingPolicy::TIGHT_OVERUSE_OR_CLAMP_SLACK_X100,
            Ordering::Release,
        );
        self.migration_epoch_gen.fetch_add(1, Ordering::AcqRel);
    }

    #[inline]
    fn update_gate(&self, generation: u64, update: impl FnOnce(&mut MigrationGate)) -> bool {
        if !self.is_migration_clamp_active() { return false; }
        let mut gate = self.migration.lock().unwrap();
        if self.migration_generation() != generation || !self.is_migration_clamp_active() {
            return false;
        }
        update(&mut gate);
        if gate.credit >= MIGRATION_VERIFIED_CREDIT_MIN_BYTES {
            self.migration_path_validated.store(true, Ordering::Release);
        }
        if !gate.feedback || !self.migration_path_validated.load(Ordering::Acquire) { return false; }
        self.scream_pacing_slack_x100.store(
            VspScreamPacingPolicy::STEADY_DIRECT_PACING_SLACK_X100, Ordering::Release,
        );
        self.migration_clamp_active.store(false, Ordering::Release);
        true
    }

    #[inline]
    pub fn mark_migration_path_validated(&self) -> bool {
        self.mark_validated_for_generation(self.migration_generation())
    }

    pub(crate) fn mark_validated_for_generation(&self, generation: u64) -> bool {
        self.update_gate(generation, |_| self.migration_path_validated.store(true, Ordering::Release))
    }

    #[inline]
    pub fn note_post_migration_feedback_confirmed(&self) -> bool {
        self.note_feedback_for_generation(self.migration_generation())
    }

    pub(crate) fn note_feedback_for_generation(&self, generation: u64) -> bool {
        self.update_gate(generation, |gate| gate.feedback = true)
    }

    #[inline]
    pub fn is_migration_path_validated(&self) -> bool {
        !self.migration_clamp_active.load(Ordering::Acquire)
            || self.migration_path_validated.load(Ordering::Acquire)
    }

    #[inline]
    pub fn note_migration_probe_credit(&self, probe_bytes: usize) {
        self.update_gate(self.migration_generation(), |gate| {
            gate.credit = gate.credit.saturating_add(probe_bytes as u64);
        });
    }

    #[inline]
    pub fn clear_migration_unvalidated_clamp(&self) {
        self.update_gate(self.migration_generation(), |gate| {
            gate.feedback = true;
            gate.credit = MIGRATION_VERIFIED_CREDIT_MIN_BYTES;
        });
    }

    #[inline]
    pub fn is_migration_clamp_active(&self) -> bool {
        self.migration_clamp_active.load(Ordering::Acquire)
    }

    #[inline]
    pub fn effective_encoder_bitrate_kbps(&self) -> u32 {
        let base = self.recommended_kbps();
        let mut adjusted = if self.is_bulk_stream_active() && !self.is_desktop_idle() {
            (base * 88 / 100).max(2_000)
        } else {
            base
        };
        if self.is_migration_clamp_active() {
            adjusted = adjusted.min(MIGRATION_UNVALIDATED_CAP_KBPS);
        }
        adjusted as u32
    }

    #[inline]
    pub fn connection_window(&self, srtt_us: u64) -> u64 {
        let residual = self.compute_scavenger_cwnd_bytes(srtt_us);
        if self.effective_video_kbps() == 0 || self.is_migration_clamp_active() {
            return residual;
        }
        // Quinn charges both media DATAGRAMs and stream packets against
        // the same path window. The residual is for background work only.
        let rate = self.recommended_kbps();
        let bdp = rate.saturating_mul(srtt_us.clamp(8_000,300_000)) / 8000;
        residual.max(bdp * 115 / 100 + 32 * 1024).min(MAX_CWND_BYTES)
    }

    #[inline]
    pub fn compute_scavenger_cwnd_bytes(&self, srtt_us: u64) -> u64 {
        let gcc_kbps = if self.is_migration_clamp_active() {
            self.recommended_kbps().min(MIGRATION_UNVALIDATED_CAP_KBPS)
        } else {
            self.recommended_kbps()
        };
        let eff_rtt_us = srtt_us.clamp(8_000, 300_000);
        if self.is_video_uni_cwnd_elevated() {
            let paced_kbps = self.effective_paced_ceiling_kbps();
            let video_bdp = (paced_kbps.saturating_mul(eff_rtt_us) * 3 / 2) / 8_000 + 128 * 1024;
            return video_bdp.clamp(128 * 1024, MAX_CWND_BYTES);
        }
        if self.is_video_uni_tail_ack_pending() {
            return (gcc_kbps.saturating_mul(eff_rtt_us) / 8_000 + 64 * 1024)
                .clamp(96 * 1024, MAX_CWND_BYTES);
        }
        let video_kbps = self.effective_video_kbps();
        let raw_cwnd = if video_kbps == 0 {
            (gcc_kbps.saturating_mul(eff_rtt_us) * 2) / 8_000 + 64 * 1024
        } else {
            let residual_kbps = Self::residual_kbps(gcc_kbps, video_kbps);
            (residual_kbps.saturating_mul(eff_rtt_us) * 115 / 100) / 8_000 + 32 * 1024
        };
        raw_cwnd.clamp(MIN_CWND_BYTES, MAX_CWND_BYTES)
    }
}

#[derive(Debug, Clone)]
struct WindowBackoff {
    began: Instant,
    until: Instant,
    ceiling: u64,
    persistent: bool,
}

#[derive(Debug, Clone)]
pub struct VibePacedCeilingController {
    pacing: Arc<SharedGccPacingHandle>,
    path_token: Arc<()>,
    current_mtu: u16,
    srtt_us: u64,
    window_bytes: u64,
    observed_migration_gen: u64,
    migration_start: Option<Instant>,
    backoff: Option<WindowBackoff>,
}

impl VibePacedCeilingController {
    pub fn new(pacing: Arc<SharedGccPacingHandle>, current_mtu: u16) -> Self {
        let cur_gen = pacing.migration_generation();
        let migration_start = pacing.migration.lock().unwrap().started;
        let mut ctrl = Self {
            pacing,
            path_token: Arc::new(()),
            current_mtu: current_mtu.max(QUIC_MIN_SAFE_MTU),
            srtt_us: POST_HANDOVER_MIN_FLOOR_SRTT_US,
            window_bytes: 256 * 1024,
            observed_migration_gen: cur_gen,
            migration_start,
            backoff: None,
        };
        ctrl.recompute_window();
        ctrl
    }

    #[inline]
    pub fn current_srtt_us(&self) -> u64 {
        self.srtt_us
    }

    #[inline]
    fn recompute_window(&mut self) {
        self.window_bytes = self.pacing.connection_window(self.srtt_us);
    }

    fn sync_epoch(&mut self) {
        let cur_gen = self.pacing.migration_generation();
        if cur_gen != self.observed_migration_gen {
            self.observed_migration_gen = cur_gen;
            self.migration_start = self.pacing.migration.lock().unwrap().started;
            self.backoff = None;
            self.srtt_us = POST_HANDOVER_MIN_FLOOR_SRTT_US;
            self.recompute_window();
        }
    }

    fn acknowledge(&mut self, now: Instant, sent: Instant, bytes: u64, rtt: Duration) {
        self.sync_epoch();
        if bytes == 0 || sent >= now || self.migration_start.is_some_and(|start| sent <= start) {
            return;
        }
        self.srtt_us = (rtt.as_micros() as u64).max(1_000);
        if self.pacing.is_migration_clamp_active() {
            self.srtt_us = self.srtt_us.max(POST_HANDOVER_MIN_FLOOR_SRTT_US);
            if !self.pacing.is_migration_path_validated() {
                self.pacing.update_gate(self.observed_migration_gen, |gate| {
                    if gate.owner.as_ref().is_some_and(|owner| !Arc::ptr_eq(owner, &self.path_token)) {
                        return;
                    }
                    gate.credit = gate.credit.saturating_add(bytes);
                });
            }
        }
        if self.backoff.as_ref().is_some_and(|b| sent > b.began && now >= b.until) {
            self.backoff = None;
        }
        self.recompute_window();
    }
}

impl Controller for VibePacedCeilingController {
    fn on_ack(&mut self, now: Instant, sent: Instant, bytes: u64, _app_lim: bool, rtt: &RttEstimator) {
        self.acknowledge(now, sent, bytes, rtt.get());
    }

    fn on_congestion_event(&mut self, now: Instant, sent: Instant, persistent: bool, _lost: u64) {
        self.sync_epoch();
        if self.migration_start.is_some_and(|start| sent <= start) { return; }
        self.pacing.note_transport_congestion_event();
        if self.backoff.as_ref().is_some_and(|b| sent <= b.began && (!persistent || b.persistent)) {
            return;
        }
        self.recompute_window();
        let num = if persistent { 70 } else { 85 };
        let reduced = (self.window_bytes * num / 100).max(MIN_CWND_BYTES);
        self.backoff = Some(WindowBackoff {
            began: now,
            until: now + Duration::from_micros(self.srtt_us.clamp(40_000, 300_000)),
            ceiling: self.backoff.as_ref().map_or(reduced, |prior| prior.ceiling.min(reduced)),
            persistent,
        });
    }

    fn on_mtu_update(&mut self, new_mtu: u16) {
        self.current_mtu = new_mtu.max(QUIC_MIN_SAFE_MTU);
    }

    fn window(&self) -> u64 {
        let window = if self.pacing.is_video_uni_cwnd_elevated() || self.pacing.is_migration_clamp_active() {
            self.pacing.connection_window(self.srtt_us)
        } else {
            self.window_bytes
        };
        self.backoff.as_ref().map_or(window, |b| window.min(b.ceiling))
    }

    fn clone_box(&self) -> Box<dyn Controller> {
        Box::new(self.clone())
    }

    fn initial_window(&self) -> u64 {
        self.pacing.connection_window(self.srtt_us)
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

#[derive(Debug, Clone)]
pub struct VibePacedCeilingFactory {
    pacing: Arc<SharedGccPacingHandle>,
}

impl VibePacedCeilingFactory {
    pub fn new(pacing: Arc<SharedGccPacingHandle>) -> Self {
        Self { pacing }
    }
}

impl ControllerFactory for VibePacedCeilingFactory {
    fn build(self: Arc<Self>, _now: Instant, current_mtu: u16) -> Box<dyn Controller> {
        Box::new(VibePacedCeilingController::new(self.pacing.clone(), current_mtu))
    }
}

pub fn build_vsp_transport_config(
    mtu_hint: PathMtuClass,
    keep_alive: KeepAliveTier,
    pacing: Arc<SharedGccPacingHandle>,
) -> Arc<TransportConfig> {
    let pmtud_upper = match mtu_hint {
        PathMtuClass::DirectLan => QUIC_MAX_DPLPMTUD_UPPER_BOUND,
        PathMtuClass::OverlayTunnel => QUIC_OVERLAY_DPLPMTUD_UPPER_BOUND,
    };
    let mut tc = TransportConfig::default();
    tc.max_concurrent_bidi_streams(VarInt::from_u32(64));
    tc.max_concurrent_uni_streams(VarInt::from_u32(MAX_CONCURRENT_UNI_STREAMS));
    tc.stream_receive_window(VarInt::from_u32(UNI_VIDEO_STREAM_RECV_WINDOW_BYTES));
    tc.receive_window(VarInt::from_u32(CONN_STREAM_WINDOW_BYTES));
    tc.send_window(u64::from(CONN_STREAM_WINDOW_BYTES));
    tc.datagram_receive_buffer_size(Some(4 * 1024 * 1024));
    tc.datagram_send_buffer_size(DATAGRAM_TX_BYTES);
    tc.congestion_controller_factory(Arc::new(VibePacedCeilingFactory::new(pacing)));
    tc.initial_mtu(QUIC_MIN_SAFE_MTU);
    tc.min_mtu(QUIC_MIN_SAFE_MTU);
    let mut pmtud = MtuDiscoveryConfig::default();
    pmtud.upper_bound(pmtud_upper);
    tc.mtu_discovery_config(Some(pmtud));

    let (ping_secs, idle_secs) = match keep_alive {
        KeepAliveTier::ActiveStream => (
            VspMigrationPolicy::ACTIVE_STREAM_KEEPALIVE_SECS,
            VspMigrationPolicy::ACTIVE_STREAM_MAX_IDLE_SECS,
        ),
        KeepAliveTier::ForegroundPresence => (
            VspMigrationPolicy::FOREGROUND_PRESENCE_KEEPALIVE_SECS,
            VspMigrationPolicy::FOREGROUND_PRESENCE_MAX_IDLE_SECS,
        ),
    };
    tc.keep_alive_interval(Some(Duration::from_secs(ping_secs)));
    if let Ok(idle) = Duration::from_secs(idle_secs).try_into() {
        tc.max_idle_timeout(Some(idle));
    }
    Arc::new(tc)
}

pub fn build_vsp_endpoint_config(mtu_hint: PathMtuClass) -> EndpointConfig {
    let pmtud_upper = match mtu_hint {
        PathMtuClass::DirectLan => QUIC_MAX_DPLPMTUD_UPPER_BOUND,
        PathMtuClass::OverlayTunnel => QUIC_OVERLAY_DPLPMTUD_UPPER_BOUND,
    };
    let mut cfg = EndpointConfig::default();
    let _ = cfg.max_udp_payload_size(pmtud_upper);
    cfg.cid_generator(|| Box::new(quinn_proto::RandomConnectionIdGenerator::new(VSP_QUIC_CID_LEN)));
    cfg
}
