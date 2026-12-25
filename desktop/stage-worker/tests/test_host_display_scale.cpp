#include "host_display_scale.h"
#include "host_cursor.h"
#include <cstdio>
#include <climits>
using namespace vibe::host_daemon;

int main() {
  for (bool stretch : {false, true}) {
    StreamViewport v {-3840, 400, 3840, 2160};
    v.fit(3200, 2136, stretch);
    int32_t u = 0, t = 0;
    if (project_cursor(v, 0, 400, u, t) || project_cursor(v, -100, 399, u, t)) return 81;
    for (const int x : {-3840, -2000, -1}) {
      for (const int y : {400, 1522, 2559}) {
        if (!project_cursor(v, x, y, u, t) || v.pixel_x(u / 65535.f) != x ||
            v.pixel_y(t / 65535.f) != y) return 82;
      }
    }
  }
  static_assert(DisplayScaleRange{-4, 2, 5}.percent() == 250);
  static_assert(DisplayScaleRange{-4, 2, 5}.limit() == 400);
  static_assert(DisplayScaleRange{-3, -3, 5}.percent() == 100);
  static_assert(!DisplayScaleRange{-1, 4, 1}.valid());
  static_assert(!DisplayScaleRange{INT_MIN, 0, INT_MAX}.valid());
  int relative = 0;
  const DisplayScaleRange range {-4, 2, 5};
  if (!range.relative(125, relative) || relative != -3 || !range.relative(300, relative)
      || relative != 3 || range.relative(275, relative) || range.relative(500, relative)) return 1;
  HostDisplayScale unavailable(L"VVRemote non-existent display", true);
  DisplayScaleSnapshot state {};
  if (unavailable.request(0, 0, state) || state.output != 0) return 2;
#if defined(_WIN32)
  // Safe even on a developer desktop. Never issue a real change from CTest.
  // Below the driver's minimum size: exercise a failed private output without
  // creating a virtual display, changing a mode or touching the active scale.
  HostSessionDisplay display;
  for (bool stretch : {false, true}) {
    display.configure(DisplayMode::Exclusive, 160, 90, 60, stretch, {}, true);
    if (display.capture_ready() || display.is_exclusive() || display.is_virtual()) return 91;
    if (display.viewport().width || display.viewport().height) return 92;
    if (display.display_scale(0, 0, state)) return 93;
  }
  if (!display.configure(DisplayMode::Mirror, 160, 90, 60) || !display.capture_ready()) return 94;
  display.release();
  HostDisplayScale primary({}, false);
  if (primary.request(0, 0, state)) {
    const auto original = state.current;
    std::printf("Current %u%%, original %u%%, maximum %u%%\n", original, state.original, state.maximum);
    if (state.virtual_display || state.original != original || state.output == 0) return 3;
    if (primary.request(100, state.output+1, state) || state.current != original) return 4;
    if (primary.request(101, state.output, state) || state.current != original) return 5;
    if (!primary.request(-1, state.output, state) || state.current != original) return 6;
  }
#endif
  return 0;
}
