/**
 * @file desktop/stage-worker/src/stage_live_window.h
 * @brief Native Thread-0 SDL2 hardware-accelerated streaming window, full keyboard/mouse/wheel/IME/gamepad
 *        input pump, 48 kHz Opus audio output, and single-SwapChain Dear ImGui Stitch HUD overlay.
 */
#pragma once

#include <cstdint>
#include <functional>
#include "frame_budget.h"

#include "imgui_stage_hud.h"
#include "stage_ffmpeg_decoder.h"
#include "vsp_stream_transport.h"

namespace vibe::stage {

  /**
   * @brief Runs the live Thread-0 streaming window & event loop until user disconnect (`Ctrl+Alt+Shift+Q`
   *        or window close), remote session teardown, or `max_live_ticks` (when `> 0` in automated tests).
   */
  int run_live_stage_session_window(
    const StageLaunchConfig &launch_cfg,
    VspStreamTransport &transport,
    ImGuiStageHud &hud,
    StageFfmpegVideoDecoder &video_decoder,
    volatile bool &terminate_flag,
    const std::function<void()> &on_first_present,
    video::BudgetMetrics &metrics,
    uint64_t max_live_ticks = 0U
  );

}  // namespace vibe::stage
