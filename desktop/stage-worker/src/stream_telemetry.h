#pragma once

#include <nlohmann/json.hpp>
#include "frame_budget.h"

namespace vibe::host_daemon {
  inline nlohmann::json frame_metrics(const video::BudgetMetrics &m, uint32_t capture_us,
                                      uint32_t encode_us) {
    // Only report times measured here. Network transit and the client's
    // display clock are not visible from this endpoint.
    return {
        {"capture_dur_us", capture_us},
        {"encode_dur_us", encode_us},
        {"host_processing_us", capture_us + encode_us},
        {"requested_fps", m.requested_fps},
        {"active_fps", m.active_fps},
        {"frame_budget_us", m.last_budget_us},
        {"last_frame_work_us", m.last_work_us},
        {"peak_admitted_permille", m.peak_accepted_permille},
        {"budget_misses", m.missed},
        {"video_saved_in_slot", m.video_saved_in_slot},
        {"peak_video_overrun_us", m.peak_video_overrun_us},
        {"deferred_encodes", m.deferred_encodes},
        {"frames_admitted", m.admitted},
        {"idle_skipped", m.idle_skipped},
        {"keyframes", m.idrs},
        {"coalesced", m.coalesced},
        {"lan_patch_count", m.patch_count},
        {"lan_patch_bytes", m.patch_bytes},
        {"same_frame_skipped", m.same_frame_skipped},
        {"reduced_full_damage", m.reduced_full_damage},
        {"copy_bytes_saved", m.copy_bytes_saved},
        {"multi_updates", m.multi_updates},
        {"move_updates", m.move_updates},
        {"refinements", m.refinements},
        {"confirmed_patches", m.confirmed_patches},
        {"video_codec", m.video_codec},
        {"video_frames", m.video_frames},
        {"coded_width", m.coded_width},
        {"coded_height", m.coded_height},
        {"desktop_idle", int(m.idle)},
        {"large_motion", int(m.motion)},
        {"engine_cost_us", m.engine_cost_us},
        {"video_engine_permille", m.engine_busy_permille},
        {"video_fps_x100", m.video_fps_x100},
        {"patch_fps_x100", m.patch_fps_x100},
    };
  }
} // namespace vibe::host_daemon
