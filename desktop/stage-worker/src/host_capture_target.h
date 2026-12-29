#pragma once

#include "host_session_display.h"
#include <string_view>

namespace vibe::host_daemon {

  // Borrowed only for one capture. The display owner binds a new capturer
  // after a target or mode change, including when Windows reuses DISPLAYn.
  struct WindowsCaptureTarget {
    std::wstring_view name;
    const StreamViewport &area;
    bool virtual_only;

    [[nodiscard]] constexpr bool valid() const noexcept {
      return !virtual_only || (!name.empty() && area.width > 0 && area.height > 0);
    }

    [[nodiscard]] constexpr bool matches(std::wstring_view device, int left, int top,
                                         int right, int bottom) const noexcept {
      if (!valid() || (!name.empty() && device != name)) return false;
      return !virtual_only || (left == area.x && top == area.y &&
        int64_t(right) - left == area.width && int64_t(bottom) - top == area.height);
    }

    [[nodiscard]] constexpr bool accepts_frame(uint32_t w, uint32_t h) const noexcept {
      return !virtual_only || (valid() && w == uint32_t(area.width) && h == uint32_t(area.height));
    }

    enum class Output { Preferred, Primary, FirstAttached, Auto, None };

    [[nodiscard]] constexpr Output broker_output(bool preferred, bool preferred_primary,
                                                 bool primary, bool first_attached) const noexcept {
      if (virtual_only) return valid() && preferred ? Output::Preferred : Output::None;
      if (preferred && (preferred_primary || !primary)) return Output::Preferred;
      if (primary) return Output::Primary;
      return first_attached ? Output::FirstAttached : Output::Auto;
    }
  };
}
