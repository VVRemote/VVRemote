#pragma once

#include "host_display_diagnostics.h"
#include "virtual_mode_stability.h"
#include "host_gpu_catalog.h"
#include "stream_telemetry.h"
#include <chrono>
#include <mutex>

namespace vibe::host_daemon {
  struct MediaCounters {
    uint64_t source_changes = 0, encode_failures = 0, recovery_requests = 0;
    uint64_t display_rebinds = 0, capture_failures = 0, late_frames = 0, send_failures = 0;
    ModeRecoveryStats mode {};
    uint64_t driver_failures = 0, selected_adapter = 0, capture_adapter = 0, encoder_adapter = 0;
    uint32_t recreates = 0, directive_kbps = 0;
    unsigned render_request = 0;
    uint32_t compare_us = 0, map_us = 0, scroll_us = 0;
    uint64_t motion_fast_frames = 0, combined_snapshots = 0, late_starts = 0;
    uint32_t wake_late_us = 0;
    bool virtual_display = false, gpu_input = false;
  };

  // The media loop keeps its latest measurements only. The desktop app
  // explicitly starts/stops sampling them. No IO, enumeration or JSON per frame.
  class HostMediaDebug {
    using Clock = std::chrono::steady_clock;
    struct Sample {
      Clock::time_point at {};
      uint64_t id = 0;
      uint32_t capture_us = 0, encode_us = 0;
      video::BudgetMetrics budget {};
      MediaCounters events {};
      std::string backend, encoder;
    };
    mutable std::mutex lock_;
    Sample last_ {};
    bool running_ = false;
    uint64_t frames_ = 0;
    std::string probe_;

    static nlohmann::json sample(const Sample &s) {
      const auto &b = s.budget;
      const auto &e = s.events;
      return {
        {"sample_id",s.id},{"age_ms",std::chrono::duration_cast<std::chrono::milliseconds>(Clock::now()-s.at).count()},
        {"capture_us",s.capture_us},{"encode_us",s.encode_us},
        {"damage_compare_us",e.compare_us},{"damage_map_us",e.map_us},
        {"wake_late_us",e.wake_late_us},{"late_starts",e.late_starts},{"combined_snapshots",e.combined_snapshots},
        {"scroll_check_us",e.scroll_us},{"motion_fast_frames",e.motion_fast_frames},
        {"requested_fps",b.requested_fps},{"active_fps",b.active_fps},{"codec",b.video_codec},
        {"width",b.coded_width},{"height",b.coded_height},{"video_frames",b.video_frames},
        {"keyframes",b.idrs},{"patches",b.patch_count},{"budget_misses",b.missed},
        {"video_saved_in_slot",b.video_saved_in_slot},{"peak_video_overrun_us",b.peak_video_overrun_us},
        {"requested_width",e.mode.requested.width},{"requested_height",e.mode.requested.height},
        {"observed_width",e.mode.observed.width},{"observed_height",e.mode.observed.height},
        {"mismatch_width",e.mode.last_mismatch.width},{"mismatch_height",e.mode.last_mismatch.height},
        {"mode_attempts",e.mode.attempts},{"mode_restored",e.mode.restored},
        {"mode_exhausted",e.mode.exhausted},{"mode_yielded",e.mode.yielded},
        {"mode_change_ms",e.mode.last_change_ms},{"mode_repair_ms",e.mode.last_repair_ms},
        {"mode_warning",unsigned(e.mode.warning)},
        {"source_changes",e.source_changes},{"encode_failures",e.encode_failures},
        {"recovery_requests",e.recovery_requests},{"display_rebinds",e.display_rebinds},
        {"capture_failures",e.capture_failures},{"late_frames",e.late_frames},
        {"send_failures",e.send_failures},{"directive_kbps",e.directive_kbps},
        {"driver_failures",e.driver_failures},{"recreates",e.recreates},
        {"virtual_display",unsigned(e.virtual_display)},{"gpu_input",unsigned(e.gpu_input)}
      };
    }

  public:
    void probed(const std::string &name) {
      std::lock_guard guard(lock_);
      probe_ = name;
    }

    void stop() {
      std::lock_guard guard(lock_);
      running_ = false;
    }

    void record(uint32_t capture, uint32_t encode, const std::string &backend, const std::string &encoder,
                const video::BudgetMetrics &budget, const MediaCounters &events, bool sent) {
      std::lock_guard guard(lock_);
      running_ = true;
      if (sent) ++frames_;
      last_.at = Clock::now();
      ++last_.id;
      last_.capture_us = capture;
      last_.encode_us = encode;
      last_.budget = budget;
      last_.events = events;
      last_.backend = backend;
      last_.encoder = encoder;
    }

    std::pair<std::string, std::string> backends() const {
      std::lock_guard guard(lock_);
      if (!running_) return {"standby", probe_.empty() ? "standby" : probe_};
      return {last_.backend, last_.encoder.empty() ? probe_ : last_.encoder};
    }

    nlohmann::json telemetry(bool active) const {
      Sample s;
      uint64_t count;
      {
        std::lock_guard guard(lock_);
        count = frames_;
        if (active && running_) s = last_;
      }
      auto data = frame_metrics(s.budget, s.capture_us, s.encode_us);
      data["frames_encoded"] = count;
      return data;
    }

    nlohmann::json diagnostics(const HostGpus &gpus, const std::string &preference, bool full) const {
      Sample s;
      bool active;
      {
        std::lock_guard guard(lock_);
        active = running_;
        s = last_;
      }
      const auto name = [&](uint64_t id) -> std::string {
        for (const auto &gpu : gpus) if (id && gpu.luid == id) return gpu.name;
        return "unknown";
      };
      const auto *requested = find_gpu(gpus, preference);
      if (!active) s = {};
      nlohmann::json result {
        {"schema",1},{"active",active},
        {"requested_gpu",requested ? requested->name : preference == "auto" ? "auto" : "unavailable"},
        {"selected_gpu",name(s.events.selected_adapter)},{"capture_gpu",name(s.events.capture_adapter)},
        {"render_request",s.events.render_request},
        {"encoder_gpu",name(s.events.encoder_adapter)},
        {"encoder",active ? s.encoder : "standby"},{"capture_backend",active ? s.backend : "standby"},
        {"samples",nlohmann::json::array()}
      };
      if (active && s.id) result["samples"].push_back(sample(s));
      if (full) {
        auto &list = result["gpus"] = nlohmann::json::array();
        for (const auto &gpu : gpus) {
          list.push_back({{"name",gpu.name},{"vendor_id",gpu.vendor_id},
                          {"device_id",gpu.device_id},{"dedicated_mb",gpu.dedicated_mb}});
        }
        result["system"] = display_diagnostics();
      }
      return result;
    }
  };
}
