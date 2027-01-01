#pragma once

#include "host_session_display.h"

namespace vibe::host_daemon {
  // Resolve every observation from the driver's adapter LUID and target ID.
  // A recycled GDI name alone is never proof that this is the same monitor.
  struct VirtualOutput {
    std::wstring name;
    StreamViewport area;
    uint32_t hz = 0;
    bool sole = false, cloned = false;
    int monitors = 0;

    bool ready(bool exclusive) const noexcept {
      if (name.empty() || cloned || area.width <= 0 || area.height <= 0) return false;
      if (exclusive) return sole && monitors == 1 && !area.x && !area.y;
      return !sole && (area.x || area.y);
    }

    bool matches(uint32_t w, uint32_t h, uint32_t fps) const noexcept {
      return area.width == int(w) && area.height == int(h) && hz > 1 &&
             (!fps || hz == fps || hz + 1 == fps || fps + 1 == hz);
    }
  };

  enum class ModeChange { Applied, Wait, Recreate, Cancelled };

  // All OS operations are on the display owner and outside the frame budget.
  // TEST never changes the desktop. Only write if the same output still owns
  // that source after TEST. Wait out transient CCD renames instead of unplugging.
  template<class Read, class Change, class Active, class Pause>
  ModeChange switch_virtual_mode(bool exclusive, uint32_t w, uint32_t h, uint32_t hz,
                                 VirtualOutput &observed, Read read, Change change,
                                 Active active, Pause pause, bool deferred_check = false) {
    if (!active()) return ModeChange::Cancelled;
    observed = read();
    if (!observed.ready(exclusive)) return ModeChange::Wait;
    if (observed.matches(w, h, hz)) return ModeChange::Applied;
    const auto device = observed.name;
    const bool size_change = observed.area.width != int(w) || observed.area.height != int(h);
    bool supported = change(device, true, hz);
    // Not every EDID advertises the requested timing at the new size.
    // Match the creation path's size-only fallback. A refresh-only request
    // must not be satisfied by simply reading back the unchanged mode.
    if (!supported && size_change) {
      if (!active()) return ModeChange::Cancelled;
      observed = read();
      if (device != observed.name || !observed.ready(exclusive)) return ModeChange::Wait;
      hz = 0;
      supported = change(device, true, hz);
    }
    if (!active()) return ModeChange::Cancelled;
    observed = read();
    if (device != observed.name || !observed.ready(exclusive)) return ModeChange::Wait;
    if (observed.matches(w, h, hz)) return ModeChange::Applied;
    if (!supported) return ModeChange::Recreate;
    const bool written = change(device, false, hz);
    // A successful mode call can precede the corresponding CCD update.
    for (int i = 0; i < 20; ++i) {
      if (!active()) return ModeChange::Cancelled;
      observed = read();
      if (observed.ready(exclusive) && observed.matches(w, h, hz)) return ModeChange::Applied;
      // Automatic repair uses the next topology check for delayed readback.
      if (deferred_check && written) return ModeChange::Wait;
      if (!written || i == 19) break;
      pause();
    }
    return observed.ready(exclusive) ? ModeChange::Recreate : ModeChange::Wait;
  }
}
