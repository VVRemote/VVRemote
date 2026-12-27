#include "host_display_scale.h"
#include "host_cursor.h"
#include <cstdio>
#include <climits>
using namespace vibe::host_daemon;

int main() {
  // Recovery may restore the old percentage only on the same, unmodified
  // physical target. A recycled GDI name or virtual output cannot confirm it.
  using Action = ScaleRecovery::Action;
  constexpr ScaleRecovery override_ {125,175};
  constexpr DisplayScaleRange at_175 {-2,1,4};
  static_assert(override_.action(at_175,true) == Action::Restore);
  static_assert(override_.action(at_175,false) == Action::Keep);
  static_assert(override_.action({-2,0,4},true) == Action::Discard);
  static_assert(override_.action({-2,-1,4},true) == Action::Discard);
  static_assert(override_.action({-2,7,4},true) == Action::Keep);
  static_assert(ScaleRecovery{450,175}.action(at_175,true) == Action::Keep);

  StreamViewport source {0,0,2560,1440};
  source.fit(2560,1440);
  if (source.needs_source_rebind({0,0,2560,1440},true) ||
      source.needs_source_rebind({},true) || source.needs_source_rebind({1,0,2560,1440},true)) return 71;
  if (!source.needs_source_rebind({0,0,1920,1080},true)) return 72;
  const StreamViewport secondary {-2560,0,2560,1440};
  if (!secondary.needs_source_rebind({3840,0,2560,1440},false) ||
      secondary.needs_source_rebind({0,0,2560,1440},false)) return 73;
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
#else
  HostDisplayScale primary({}, false);
  if (!primary.request(0, 0, state)) return 3;
  const auto original = state.current;
  std::printf("POSIX scale: current %u%%, original %u%%, maximum %u%%, output %u\n",
              original, state.original, state.maximum, state.output);
  if (state.virtual_display != 0 || state.output == 0) return 4;
  if (state.maximum < 100 || state.maximum > 500) return 5;
  if (original < 100 || original > state.maximum || state.original != original) return 6;
  if (primary.request(100, state.output + 1, state) || state.current != original) return 7;
  if (!primary.request(-1, state.output, state) || state.current != original) return 8;
  HostSessionDisplay display;
  if (display.configure(DisplayMode::Mirror, 640, 480, 60)) {
    DisplayScaleSnapshot session_scale {};
    if (!display.display_scale(0, 0, session_scale) || session_scale.output == 0 ||
        session_scale.current < 100 || session_scale.current > session_scale.maximum) return 9;
    display.release();
  }
#endif
  return 0;
}
