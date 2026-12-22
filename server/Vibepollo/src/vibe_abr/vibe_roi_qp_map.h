/**
 * @file src/vibe_abr/vibe_roi_qp_map.h
 * @brief Thin RAII C++23 Hardware Adapter delegating `DesktopIdleGate` (4-state Tail-ACK `0-FPS` sleep),
 *        `RoiQpMapBuilder` (Macroblock/CTU/Superblock `Delta QP`), and `SpsVuiLowLatencyParams`
 *        (`num_reorder_frames = 0` even under 2-slot/4-slot LTR) to `vibe-quic-core` Rust FFI (< 240 lines).
 *
 * Zero-Latency & `0-FPS` Desktop Idle Semantics:
 *  - **4-State Tail-Frame ACK `DesktopIdleGate`**:
 *    `Phase 0 (Active)` -> `Phase 1 (GraceCooldown)` -> `Phase 2 (TailConfirmHold)` -> `Phase 3 (DeepIdle0Fps)`.
 *    The host never drops to `0-FPS` deep sleep until the client explicitly confirms decoding the final
 *    settled desktop tail frame (`client_confirmed_tail`). If the tail frame is lost in flight, an SRTT-scaled
 *    PTO emits a single `LTR_REPAIR` re-transmission with `min_parity_shards >= 1`. Any dirty rectangle,
 *    cursor shape update, or incoming input/mic event immediately wakes the gate (`VSP_VIDEO_FLAG_DESKTOP_IDLE_WAKE`).
 *  - **SPS VUI `num_reorder_frames = 0` (Even With 2-Slot/4-Slot LTR)**:
 *    `compute_sps_vui_low_latency()` guarantees `bitstream_restriction_flag = 1`, `num_reorder_frames = 0`,
 *    and `max_dec_frame_buffering = clamp(active_ltr_slots, 0, 4) + 1` (`3` for 2-slot LTR) so hardware
 *    decoders (MediaCodec / VideoToolbox / D3D11VA) never allocate a B-frame reorder queue.
 */
#pragma once

#include <algorithm>
#include <cstdint>
#include <span>
#include <vector>

#include "../vibe_quic/vibe_quic_ffi.h"

namespace vibe::abr {

  struct DirtyRect {
    uint32_t left = 0;
    uint32_t top = 0;
    uint32_t right = 0;
    uint32_t bottom = 0;

    [[nodiscard]] constexpr bool is_empty() const noexcept {
      return right <= left || bottom <= top;
    }
  };

  struct DesktopPresentOutcome {
    bool should_encode_frame = true;
    bool entered_idle_sleep = false;
    bool woke_from_idle = false;
    bool force_ltr_repair_pto = false;
    uint8_t pto_ref_ltr_slot = 0;
    uint8_t min_parity_shards = 0;
    uint8_t extra_video_flags = 0;
  };

  /**
   * @brief Pure `constexpr` SSOT mirror of `vibe-quic-core` `SpsVuiLowLatencyParams::compute()`,
   *        enforcing `num_reorder_frames == 0` and `max_dec_frame_buffering == clamp(ltr, 0..4) + 1`.
   */
  [[nodiscard]] constexpr VibeCSpsVuiLowLatencyParams compute_sps_vui_low_latency_constexpr(
    uint32_t active_ltr_slots
  ) noexcept {
    const uint8_t clamped_ltr = static_cast<uint8_t>(std::min<uint32_t>(active_ltr_slots, 4U));
    return VibeCSpsVuiLowLatencyParams {
      1U,  // bitstream_restriction_flag
      1U,  // motion_vectors_over_pic_boundaries_flag
      0U,  // max_bytes_per_pic_denom
      0U,  // max_bits_per_mb_denom
      15U, // log2_max_mv_length_horizontal
      15U, // log2_max_mv_length_vertical
      0U,  // num_reorder_frames (ALWAYS 0, even with 2-slot or 4-slot LTR!)
      static_cast<uint8_t>(clamped_ltr + 1U),  // max_dec_frame_buffering
    };
  }
  static_assert(compute_sps_vui_low_latency_constexpr(0U).num_reorder_frames == 0U);
  static_assert(compute_sps_vui_low_latency_constexpr(0U).max_dec_frame_buffering == 1U);
  static_assert(compute_sps_vui_low_latency_constexpr(2U).num_reorder_frames == 0U);
  static_assert(compute_sps_vui_low_latency_constexpr(2U).max_dec_frame_buffering == 3U);

  /**
   * @brief RAII C++23 wrapper over `vibe-quic-core` Rust `DesktopIdleGate` (`vibe_idle_gate_*`).
   */
  class DesktopIdleGate {
  public:
    explicit DesktopIdleGate(uint32_t idle_grace_frames = 2, uint64_t frame_interval_us = 16667ULL) noexcept :
        frame_interval_us_(std::max<uint64_t>(frame_interval_us, 8000ULL)),
        handle_(vibe_idle_gate_create(std::max(idle_grace_frames, 1U) * frame_interval_us_)) {}

    ~DesktopIdleGate() noexcept {
      if (handle_ != 0) {
        vibe_idle_gate_destroy(handle_);
      }
    }

    DesktopIdleGate(const DesktopIdleGate &) = delete;
    DesktopIdleGate &operator=(const DesktopIdleGate &) = delete;

    DesktopIdleGate(DesktopIdleGate &&other) noexcept :
        frame_interval_us_(other.frame_interval_us_),
        synthetic_clock_us_(other.synthetic_clock_us_),
        next_frame_id_(other.next_frame_id_),
        last_phase_(other.last_phase_),
        handle_(other.handle_) {
      other.handle_ = 0;
    }

    DesktopPresentOutcome evaluate_present(
      std::span<const DirtyRect> dirty_rects,
      bool force_refresh_request = false,
      bool client_confirmed_tail = true,
      uint32_t client_last_decoded_frame_id = 0,
      uint64_t srtt_us = 20000ULL,
      uint8_t acked_ltr_slot = 0
    ) noexcept {
      uint32_t non_empty_count = 0;
      for (const auto &r : dirty_rects) {
        if (!r.is_empty()) {
          ++non_empty_count;
        }
      }
      synthetic_clock_us_ += frame_interval_us_;
      const uint32_t eff_acked_fid = client_confirmed_tail && client_last_decoded_frame_id == 0
                                       ? (next_frame_id_ > 0 ? next_frame_id_ - 1U : 0U)
                                       : client_last_decoded_frame_id;
      VibeCIdleGateDecision dec {};
      vibe_idle_gate_step(
        handle_,
        synthetic_clock_us_,
        non_empty_count,
        srtt_us,
        client_confirmed_tail ? 1U : 0U,
        eff_acked_fid,
        force_refresh_request ? 1U : 0U,
        1U,
        acked_ltr_slot,
        &dec
      );
      if (dec.should_encode_frame != 0) {
        vibe_idle_gate_notify_emitted(handle_, next_frame_id_++, non_empty_count > 0 ? 1U : 0U);
      }

      const bool now_sleeping = (dec.phase == 3U);
      const bool was_sleeping = (last_phase_ == 3U);
      last_phase_ = dec.phase;

      DesktopPresentOutcome out {};
      out.should_encode_frame = (dec.should_encode_frame != 0);
      out.entered_idle_sleep = (!was_sleeping && now_sleeping);
      out.woke_from_idle = (dec.wakeup_from_deep_sleep != 0);
      out.force_ltr_repair_pto = (dec.force_ltr_repair_pto != 0);
      out.pto_ref_ltr_slot = dec.pto_ref_ltr_slot;
      out.min_parity_shards = dec.min_parity_shards;
      out.extra_video_flags = out.woke_from_idle ? VSP_VIDEO_FLAG_DESKTOP_IDLE_WAKE : 0U;
      return out;
    }

    [[nodiscard]] constexpr bool is_sleeping() const noexcept {
      return last_phase_ == 3U;
    }

  private:
    uint64_t frame_interval_us_ = 16667ULL;
    uint64_t synthetic_clock_us_ = 100000ULL;
    uint32_t next_frame_id_ = 1U;
    uint8_t last_phase_ = 0U;
    uint64_t handle_ = 0;
  };

  /**
   * @brief Zero-copy adapter delegating cursor-foveated / dirty-rect `Delta QP` grids (`16x16` H.264 MB,
   *        `32x32` HEVC CTU, `64x64` AV1 Superblock) and SPS VUI low-latency parameters to `vibe-quic-core`.
   */
  class RoiQpMapBuilder {
  public:
    [[nodiscard]] static constexpr uint32_t block_size_for_codec(uint32_t codec_id) noexcept {
      return codec_id == 3U ? 64U : (codec_id == 2U ? 32U : 16U);
    }

    static std::vector<int8_t> build_delta_qp_grid(
      uint32_t frame_width,
      uint32_t frame_height,
      uint32_t codec_id,
      int32_t cursor_x,
      int32_t cursor_y,
      bool cursor_active,
      std::span<const DirtyRect> dirty_rects,
      uint32_t cursor_radius_px = 144U
    ) {
      const uint32_t blk = block_size_for_codec(codec_id);
      const uint32_t cols = (std::max(frame_width, blk) + blk - 1U) / blk;
      const uint32_t rows = (std::max(frame_height, blk) + blk - 1U) / blk;
      std::vector<int8_t> grid(static_cast<std::size_t>(cols) * rows, 2);

      std::vector<VibeCRoiDirtyRect> ffi_rects;
      ffi_rects.reserve(dirty_rects.size());
      for (const auto &r : dirty_rects) {
        if (!r.is_empty()) {
          ffi_rects.push_back(VibeCRoiDirtyRect {r.left, r.top, r.right - r.left, r.bottom - r.top});
        }
      }
      vibe_build_roi_qp_map(
        frame_width,
        frame_height,
        blk,
        cursor_active ? 1U : 0U,
        cursor_x,
        cursor_y,
        cursor_radius_px,
        ffi_rects.empty() ? nullptr : ffi_rects.data(),
        ffi_rects.size(),
        grid.data(),
        grid.size()
      );
      return grid;
    }

    [[nodiscard]] static VibeCSpsVuiLowLatencyParams compute_sps_vui_low_latency(
      uint32_t active_ltr_slots
    ) noexcept {
      VibeCSpsVuiLowLatencyParams out = compute_sps_vui_low_latency_constexpr(active_ltr_slots);
      if (vibe_compute_sps_vui_low_latency(active_ltr_slots, &out) != 0) {
        out = compute_sps_vui_low_latency_constexpr(active_ltr_slots);
      }
      // Post-condition invariant: B-frames are prohibited across VSP/1; `num_reorder_frames` is strictly 0!
      out.bitstream_restriction_flag = 1U;
      out.num_reorder_frames = 0U;
      out.max_dec_frame_buffering =
        static_cast<uint8_t>(std::max<uint8_t>(1U, std::min<uint32_t>(active_ltr_slots, 4U) + 1U));
      return out;
    }
  };

}  // namespace vibe::abr
