#pragma once
#include "performance_features.h"
#include <algorithm>
#include <chrono>
#include <cstdint>
#include <string>
#include <string_view>

namespace vibe::host_daemon {
  enum class CapturePreference : uint8_t { Auto, Dda, Wgc };
  enum class CaptureTargetMode : uint8_t { Monitor = 0, Window = 1 };
  enum class DesktopState : uint8_t { Ordinary, System, Inaccessible };
  enum class CaptureSource : uint8_t { Blocked, Dda, Wgc };

  inline CapturePreference parse_capture_preference(std::string_view value) noexcept {
    if (value == "ddx" || value == "dxgi" || value == "dda") return CapturePreference::Dda;
    if (value == "wgc") return CapturePreference::Wgc;
    return CapturePreference::Auto;
  }

  inline CaptureTargetMode parse_capture_target_mode(std::string_view value) noexcept {
    if (value == "window") return CaptureTargetMode::Window;
    return CaptureTargetMode::Monitor;
  }

  // CPU wall time inside capture, including any synchronization with the driver.
  struct DamageTiming {
    uint32_t compare_us = 0, map_us = 0, scroll_us = 0;
    bool conservative = false;
  };

  struct StreamCaptureOptions {
    CapturePreference preference = CapturePreference::Auto;
    uint32_t fps = 60;
    bool allow_gpu = true;
    bool allow_system = false;
    uint32_t experiments = 0;
    bool may_coalesce = false;
    bool find_scroll = false;
    bool composite_cursor = false;
    bool recheck_idle_source = false;
    CaptureTargetMode target_mode = CaptureTargetMode::Monitor;
    uint64_t target_window_hwnd = 0;
    std::string target_window_title;
    bool sustained_motion = false;
#if defined(_WIN32)
    class HostVideoEncoder *snapshot_encoder = nullptr;
#endif
  };

  // A temporary GDI picture can be taken while Windows is still switching
  // monitors. Only a desktop present from DDA ends this startup period.
  class DdaStartup {
    using Time = std::chrono::steady_clock::time_point;
    using Ms = std::chrono::milliseconds;
    Time next_ {};
    Ms interval_ {100};

  public:
    enum class Action { Wait, Reuse, Sample };

    Action pending(Time now, bool has_sample) noexcept {
      if (next_ == Time {}) next_ = now + Ms{40};
      if (now < next_) return has_sample ? Action::Reuse : Action::Wait;
      next_ = now + interval_;
      interval_ = std::min(interval_ * 2, Ms{500});
      return Action::Sample;
    }
  };

  // A desktop handoff can briefly leave DDA without an output. Retry only
  // that output and never replace it with a previous desktop or a GDI frame.
  class SystemCaptureRetry {
    using Time = std::chrono::steady_clock::time_point;
    using Ms = std::chrono::milliseconds;
    Time retry_at_ {};
    Time first_frame_deadline_ {};
    Ms backoff_ {50};

  public:
    bool ready(Time now) const noexcept { return now >= retry_at_; }

    bool failed(Time now, bool lost) noexcept {
      if (!lost) {
        if (first_frame_deadline_ == Time {}) first_frame_deadline_ = now + Ms{750};
        if (now < first_frame_deadline_) return false;
      }
      first_frame_deadline_ = {};
      retry_at_ = now + backoff_;
      backoff_ = std::min(backoff_ * 2, Ms{500});
      return true;
    }
  };

  class CapturePolicy {
    using Time = std::chrono::steady_clock::time_point;
    Time hold_until_ {};
    Time next_recheck_ {};
    bool wgc_failed_ = false;
    bool dda_failed_ = false;
    bool normal_ = true;

  public:
    void wgc_failed() noexcept { wgc_failed_ = true; }
    void dda_failed() noexcept { dda_failed_ = true; }

    // A repair received on a silent desktop may otherwise just encode the
    // same stale texture. Never recycle on normal idle ticks or fresh frames.
    bool recheck_idle(const StreamCaptureOptions &options, bool duplicate,
                      bool masked, Time now) noexcept {
      if (!options.recheck_idle_source || !duplicate || !normal_ || masked || now < next_recheck_)
        return false;
      next_recheck_ = now + std::chrono::seconds(5);
      return true;
    }

    // A switch changes sources even if the selected API itself stays DDA.
    // The owner invalidates all old frame storage on a desktop change.
    CaptureSource select(DesktopState desktop, const StreamCaptureOptions &options, Time now) noexcept {
      if (desktop != DesktopState::Ordinary) {
        normal_ = false;
        return desktop == DesktopState::System && options.allow_system
          ? CaptureSource::Dda : CaptureSource::Blocked;
      }
      if (!normal_) {
        normal_ = true;
        wgc_failed_ = dda_failed_ = false;
        hold_until_ = now + std::chrono::milliseconds(750);
      }
      // Single-window capture is strictly WGC-only so private desktop
      // content can never leak through a silent DDA or GDI fallback.
      if (options.target_mode == CaptureTargetMode::Window) {
        return CaptureSource::Wgc;
      }
      if (options.preference == CapturePreference::Dda || wgc_failed_ || now < hold_until_)
        return CaptureSource::Dda;
      // At high refresh, DDA's short acquisition path leaves more room
      // for conversion and encoding. A missing output may still support WGC.
      // Only DDA exposes copyable source/destination pairs. Respect an
      // explicit WGC request and retain the existing failed-DDA fallback.
      if (options.preference == CapturePreference::Auto && !dda_failed_ &&
          (options.fps >= 120 || (options.experiments & video::experiment::move_rect)))
        return CaptureSource::Dda;
      return CaptureSource::Wgc;
    }
  };
}  // namespace vibe::host_daemon
