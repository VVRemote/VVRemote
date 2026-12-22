/**
 * @file src/vibe_abr/vibe_target_abr.cpp
 * @brief Implementation of Vibepollo Target-Max-Bitrate, Zero-Tax Dynamic FEC & LTR Coordinator (< 145 lines).
 */
#include "vibe_target_abr.h"

#include <algorithm>
#include <cmath>

namespace vibe::abr {

  namespace {
    std::atomic<bool> g_vsp_dynamic_fec_enabled {false};
    std::atomic<uint8_t> g_vsp_dynamic_fec_pct {0};
  }  // namespace

  TargetAbrCoordinator::TargetAbrCoordinator(
    uint32_t target_max_bitrate_kbps,
    uint32_t min_floor_bitrate_kbps,
    uint32_t fps_x100
  ) noexcept :
      target_max_bitrate_kbps_(
        std::max(
          target_max_bitrate_kbps,
          std::max(min_floor_bitrate_kbps, policy::kAbsoluteMinBitrateFloorKbps)
        )
      ),
      min_floor_bitrate_kbps_(std::max(min_floor_bitrate_kbps, policy::kAbsoluteMinBitrateFloorKbps)),
      fps_x100_(std::max(fps_x100, policy::kMinCoordinatorFpsX100)),
      last_applied_bitrate_kbps_(target_max_bitrate_kbps_) {
    // Do NOT mutate global `g_vsp_dynamic_fec_enabled` on construction: legacy Moonlight RTP/ENet
    // sessions in `stream.cpp` must retain their configured RS-FEC when no VSP client is active.
  }

  void TargetAbrCoordinator::set_target_max_bitrate(uint32_t new_max_kbps) noexcept {
    target_max_bitrate_kbps_ = std::max(new_max_kbps, min_floor_bitrate_kbps_);
  }

  uint32_t TargetAbrCoordinator::compute_tight_single_frame_vbv_bits(
    uint32_t bitrate_kbps,
    uint32_t fps_x100
  ) noexcept {
    const uint64_t safe_fps_x100 = std::max<uint64_t>(fps_x100, policy::kMinVbvFpsX100);
    const uint64_t bitrate_bps = static_cast<uint64_t>(bitrate_kbps) * 1000ULL;
    const uint64_t vbv_bits =
      (bitrate_bps * 100ULL * policy::kSingleFrameVbvHeadroomPct) / (safe_fps_x100 * 100ULL);
    return static_cast<uint32_t>(
      std::clamp<uint64_t>(vbv_bits, policy::kMinSingleFrameVbvBits, policy::kMaxSingleFrameVbvBits)
    );
  }

  int TargetAbrCoordinator::compute_frame_fec_percentage(
    int dynamic_fec_pct,
    std::size_t total_shards,
    std::size_t max_fec_blocks
  ) noexcept {
    if (dynamic_fec_pct <= 0 || total_shards == 0) {
      return 0;
    }
    const int clamped = std::clamp(dynamic_fec_pct, 0, policy::kMaxDynamicFecPct);
    const std::size_t max_total_rs_shards =
      policy::kMaxRsShardsPerBlock * std::max<std::size_t>(max_fec_blocks, 1U);
    if (total_shards >= max_total_rs_shards) {
      return 0;
    }
    const std::size_t max_feasible_pct = ((max_total_rs_shards * 100U) / total_shards) - 100U;
    return static_cast<int>(std::min<std::size_t>(static_cast<std::size_t>(clamped), max_feasible_pct));
  }

  EncoderReconfigureDirective TargetAbrCoordinator::evaluate(
    const VibeCAbrDecision &decision,
    uint64_t now_us
  ) noexcept {
    EncoderReconfigureDirective out {};
    const uint32_t clamped_target = std::clamp(
      decision.recommended_encoder_bitrate_kbps,
      min_floor_bitrate_kbps_,
      target_max_bitrate_kbps_
    );
    out.dynamic_fec_pct = decision.recommended_fec_pct;
    active_fec_pct_.store(out.dynamic_fec_pct, std::memory_order_relaxed);

    if (decision.recovery_kind == 1) {
      out.recovery_kind = RecoveryDirectiveKind::LtrDirectedPFrame;
      out.repair_ltr_slot = decision.repair_ltr_slot;
      out.repair_ltr_frame_id = decision.repair_ltr_frame_id;
    } else if (decision.recovery_kind == 2) {
      out.recovery_kind = RecoveryDirectiveKind::ColdStartIdr;
    } else if (decision.recovery_kind == 3) {
      out.recovery_kind = RecoveryDirectiveKind::IntraRefreshWave;
      out.repair_ltr_slot = decision.repair_ltr_slot;
    }

    const bool is_overusing = (decision.state == 2);
    const bool is_decrease = (clamped_target < last_applied_bitrate_kbps_);
    const uint32_t abs_diff = is_decrease ?
                                (last_applied_bitrate_kbps_ - clamped_target) :
                                (clamped_target - last_applied_bitrate_kbps_);
    const double rel_diff = last_applied_bitrate_kbps_ > 0 ?
                              static_cast<double>(abs_diff) / static_cast<double>(last_applied_bitrate_kbps_) :
                              1.0;

    const bool hit_ceiling =
      (clamped_target == target_max_bitrate_kbps_ && last_applied_bitrate_kbps_ != target_max_bitrate_kbps_);
    const bool due_for_ramp =
      (now_us >= last_reconfigure_ts_us_ + policy::kAbrRampHoldoffUs) &&
      (rel_diff >= policy::kAbrRampMinRelDelta || hit_ceiling);
    const bool immediate_cut =
      is_decrease && (is_overusing || rel_diff >= policy::kAbrImmediateCutRelDelta);

    if (immediate_cut || due_for_ramp) {
      out.update_bitrate = true;
      out.new_bitrate_kbps = clamped_target;
      out.single_frame_vbv_bits = compute_tight_single_frame_vbv_bits(clamped_target, fps_x100_);
      last_applied_bitrate_kbps_ = clamped_target;
      last_reconfigure_ts_us_ = now_us;
    }
    return out;
  }

  void set_session_dynamic_fec_active(bool active, uint8_t fec_pct) noexcept {
    g_vsp_dynamic_fec_enabled.store(active, std::memory_order_relaxed);
    g_vsp_dynamic_fec_pct.store(fec_pct, std::memory_order_relaxed);
  }

  int resolve_effective_stream_fec_percentage(int legacy_configured_fec_pct, std::size_t total_shards) noexcept {
    if (!g_vsp_dynamic_fec_enabled.load(std::memory_order_relaxed)) {
      return legacy_configured_fec_pct;
    }
    const int dyn_pct = static_cast<int>(g_vsp_dynamic_fec_pct.load(std::memory_order_relaxed));
    return TargetAbrCoordinator::compute_frame_fec_percentage(
      dyn_pct, total_shards, policy::kDefaultMaxFecBlocks
    );
  }

}  // namespace vibe::abr
