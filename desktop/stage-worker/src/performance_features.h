#pragma once

#include <array>
#include <cstdint>

namespace vibe::video {

  // Stable bits shared by the per-session policy, capability negotiation and
  // telemetry. Local-only optimizations never require a new client.
  namespace experiment {
    inline constexpr uint32_t parallel_damage = 1u << 0;
    inline constexpr uint32_t frame_reuse = 1u << 1;
    inline constexpr uint32_t fused_color = 1u << 2;
    inline constexpr uint32_t multi_rect = 1u << 3;
    inline constexpr uint32_t codec_auto = 1u << 4;
    inline constexpr uint32_t move_rect = 1u << 5;
    inline constexpr uint32_t detail_refine = 1u << 6;
    inline constexpr uint32_t fixed_center = 1u << 7;
    inline constexpr uint32_t all = 0xffu;
    inline constexpr std::array<const char *, 8> keys {
        "vsp_perf_parallel_damage", "vsp_perf_frame_reuse",  "vsp_perf_fused_color",
        "vsp_perf_multi_rect",      "vsp_perf_codec_auto",   "vsp_perf_move_rect",
        "vsp_perf_detail_refine",   "vsp_perf_fixed_center",
    };
  } // namespace experiment

} // namespace vibe::video
