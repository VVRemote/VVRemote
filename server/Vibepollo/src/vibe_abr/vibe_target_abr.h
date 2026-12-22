/**
 * @file src/vibe_abr/vibe_target_abr.h
 * @brief Vibepollo Target-Max-Bitrate, Zero-Tax Dynamic FEC, Tight Single-Frame VBV & 4-Slot LTR Coordinator (< 120 lines).
 *
 * ABR, Migration Unclamp & Loss-Recovery Architecture:
 *  - **Dual-Gate Post-Migration Unclamp**: `vibe-quic-core` clamps `recommended_encoder_bitrate_kbps`
 *    during NAT rebind / Wi-Fi -> Cellular path migration and unclamps toward `target_max_bitrate_kbps`
 *    only after BOTH (Gate 1) AEAD-authenticated QUIC path validation succeeds AND (Gate 2) clean
 *    `DGRAM_TRANSPORT_FEEDBACK` arrival confirms zero queueing overuse (`0.48` 6-step `240 ms` concave ramp).
 *  - **Asymmetric Encoder Hysteresis**: `evaluate()` applies downward congestion cuts (`state == 2`
 *    Overusing or `>= 4.0%` drop) in `0 ms`, while coalescing upward ramps to `40 ms` (`>= 3.5%` step
 *    or ceiling snap) so NVENC/AMF/VAAPI rate controllers never thrash every frame.
 *  - **Directed LTR P-Frame Repair (`LtrDirectedPFrame`)**: Instead of multi-frame IDR keyframe spikes,
 *    loss recovery invalidates reference frames `(repair_ltr_frame_id + 1 .. frame_nr]` and predicts
 *    directly from the last client-ACKed pinned LTR slot (`0..3`).
 *  - **Tight `1.15x` Single-Frame VBV**: Caps encoder VBV buffer at `1.15 * (bitrate / fps)` bits so a
 *    complex scene change never spills across multiple refresh intervals.
 */
#pragma once

#include <atomic>
#include <cstdint>
#include <optional>
#include <utility>

#include "../vibe_quic/vibe_quic_ffi.h"
#include "../vsp_network_policy.h"

namespace vibe::abr {

  enum class RecoveryDirectiveKind : uint8_t {
    None = 0,
    LtrDirectedPFrame = 1,
    ColdStartIdr = 2,
    IntraRefreshWave = 3,
  };

  struct EncoderReconfigureDirective {
    bool update_bitrate = false;
    uint32_t new_bitrate_kbps = 0;
    uint32_t single_frame_vbv_bits = 0;
    uint8_t dynamic_fec_pct = 0;
    RecoveryDirectiveKind recovery_kind = RecoveryDirectiveKind::None;
    uint8_t repair_ltr_slot = 0;
    uint32_t repair_ltr_frame_id = 0;
  };

  class TargetAbrCoordinator {
  public:
    TargetAbrCoordinator(
      uint32_t target_max_bitrate_kbps,
      uint32_t min_floor_bitrate_kbps,
      uint32_t fps_x100
    ) noexcept;

    void set_target_max_bitrate(uint32_t new_max_kbps) noexcept;

    /**
     * @brief Evaluates a `VibeCAbrDecision` (`44 B` C-ABI) from `vibe_server_poll_abr_decision()`.
     */
    EncoderReconfigureDirective evaluate(const VibeCAbrDecision &decision, uint64_t now_us) noexcept;

    /**
     * @brief Computes tight single-frame VBV buffer size in bits (`1.15x` single-frame budget,
     *        clamped to `[64 kbit, 120 Mbit]`).
     */
    static uint32_t compute_tight_single_frame_vbv_bits(uint32_t bitrate_kbps, uint32_t fps_x100) noexcept;

    /**
     * @brief Computes effective RS-FEC percentage for `total_shards` across `max_fec_blocks` (`255`
     *        RS shards/block limit): `0%` parity tax on clean links, smoothly bounded on jumbo frames.
     */
    static int compute_frame_fec_percentage(
      int dynamic_fec_pct,
      std::size_t total_shards,
      std::size_t max_fec_blocks = policy::kDefaultMaxFecBlocks
    ) noexcept;

    [[nodiscard]] uint32_t applied_bitrate_kbps() const noexcept {
      return last_applied_bitrate_kbps_;
    }

    [[nodiscard]] uint8_t active_fec_pct() const noexcept {
      return active_fec_pct_.load(std::memory_order_relaxed);
    }

  private:
    uint32_t target_max_bitrate_kbps_;
    uint32_t min_floor_bitrate_kbps_;
    uint32_t fps_x100_;
    uint32_t last_applied_bitrate_kbps_;
    uint64_t last_reconfigure_ts_us_ = 0;
    std::atomic<uint8_t> active_fec_pct_ {0};
  };

  /**
   * @brief Publishes the active VSP session's Zero-Tax Dynamic FEC override for `stream.cpp`.
   *        Must remain `active = false` whenever no VSP client is connected so legacy Moonlight
   *        RTP/ENet streams retain their configured static `fec_percentage`.
   */
  void set_session_dynamic_fec_active(bool active, uint8_t fec_pct = 0) noexcept;
  int resolve_effective_stream_fec_percentage(int legacy_configured_fec_pct, std::size_t total_shards) noexcept;

}  // namespace vibe::abr
