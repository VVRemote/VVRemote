#pragma once

#include "host_video_encoder.h"
#include "frame_pacer.h"
#include "desktop_cadence.h"
#include "desktop_patch.h"
#include "video_engine_meter.h"

namespace vibe::host_daemon {
  // State retained across frame slots, owned by exactly one media session.
  struct DesktopStream {
    DisplayMode display_mode = DisplayMode::Mirror;
    bool stretch = false;
    HostScreenCapturer capturer;
    HostVideoEncoder encoder;
    HostEncoderSettings encoder_settings;
    CapturedDesktopFrame captured {};
    EncodedAccessUnit encoded {};
    video::FrameBudget budget;
    video::FramePacer pacer;
    uint32_t features = 0;
    uint32_t codec = 0;
    uint64_t reduced_full_damage = 0;
    uint64_t same_frame_skipped = 0, copy_bytes_saved = 0, multi_updates = 0, move_updates = 0;
    uint32_t frame_id = 1U;
    bool need_anchor = true;
    std::chrono::steady_clock::time_point last_idr {};
    uint32_t last_idr_frame = 0;
    uint64_t idrs = 0, video_frames = 0;
    bool gpu = true;
    uint32_t encode_failures = 0;
    video::DesktopCadence cadence;
    DesktopPatch patch;
    uint64_t patch_count = 0, refinements = 0, confirmed_patches = 0;
    std::chrono::steady_clock::time_point detail_pending_until {};
    bool waiting_patch = false, scroll_path = false;
    uint64_t patch_bytes = 0;
    video::VideoEngineMeter engine;
    bool meter_bound = false;
    bool idle = false;
    std::chrono::steady_clock::time_point last_report {};
    std::chrono::steady_clock::time_point next_scale_check {};
    bool force_virtual = false;
    bool display_bound = false;

    video::BudgetMetrics metrics() const {
      auto m = budget.metrics();
      m.active_fps = budget.next_rate(need_anchor);
      m.multi_updates = multi_updates;
      m.move_updates = move_updates;
      m.refinements = refinements;
      m.confirmed_patches = confirmed_patches;
      m.same_frame_skipped = same_frame_skipped;
      m.reduced_full_damage = reduced_full_damage;
      m.copy_bytes_saved = copy_bytes_saved;
      m.video_codec = codec;
      m.video_frames = video_frames;
      m.coded_width = encoder.configured_width();
      m.coded_height = encoder.configured_height();
      m.coalesced = cadence.coalesced();
      m.idrs = idrs;
      m.patch_count = patch_count;
      m.patch_bytes = patch_bytes;
      m.engine_cost_us = cadence.cost_us();
      m.video_fps_x100 = cadence.video_fps_x100();
      m.patch_fps_x100 = cadence.patch_fps_x100();
      if (const auto busy = cadence.busy_permille()) {
        m.engine_busy_permille = static_cast<int>(*busy);
      }
      m.idle = cadence.idle();
      m.motion = cadence.motion();
      return m;
    }
  };
}  // namespace vibe::host_daemon
