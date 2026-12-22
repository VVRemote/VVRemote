#pragma once
#include "performance_features.h"
#include <chrono>
#include <cstdint>
#include <string_view>

namespace vibe::host_daemon {
  enum class CapturePreference : uint8_t { Auto, Dda, Wgc };
  enum class DesktopState : uint8_t { Ordinary, System, Inaccessible };
  enum class CaptureSource : uint8_t { Blocked, Dda, Wgc };

  inline CapturePreference parse_capture_preference(std::string_view value) noexcept {
    if (value == "ddx" || value == "dxgi" || value == "dda") return CapturePreference::Dda;
    if (value == "wgc") return CapturePreference::Wgc;
    return CapturePreference::Auto;
  }

  struct StreamCaptureOptions {
    CapturePreference preference = CapturePreference::Auto;
    uint32_t fps = 60;
    bool allow_gpu = true;
    bool allow_system = false;
    uint32_t experiments = 0;
    bool may_coalesce = false;
    bool find_scroll = false;
    bool composite_cursor = false;
  };

  class CapturePolicy {
    using Time = std::chrono::steady_clock::time_point;
    Time hold_until_ {};
    bool wgc_failed_ = false;
    bool dda_failed_ = false;
    bool normal_ = true;

  public:
    void wgc_failed() noexcept { wgc_failed_ = true; }
    void dda_failed() noexcept { dda_failed_ = true; }

    // A switch changes sources even if the selected API itself stays DDA.
    // The owner invalidates all old frame storage on a desktop change.
    CaptureSource select(DesktopState desktop, StreamCaptureOptions options, Time now) noexcept {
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
