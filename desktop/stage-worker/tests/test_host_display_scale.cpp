#include "host_display_scale.h"
#include "virtual_mode_change.h"
#include "host_cursor.h"
#include <cstdio>
#include <climits>
using namespace vibe::host_daemon;

// Fake only the CCD boundary. Exercise the same preflight, commit and
// readback ordering as the native capture loop without touching a monitor.
static bool virtual_modes() {
  for (bool exclusive : {true, false}) {
    VirtualOutput live {L"vdd", {exclusive ? 0 : 1920, 0, 1280, 720}, 60, exclusive, false, exclusive ? 1 : 2};
    VirtualOutput result;
    int tests = 0, writes = 0, pauses = 0;
    bool allow = true, rename = false, cancel = false, no_commit = false;
    auto run = [&](uint32_t width, uint32_t height, uint32_t hz) {
      auto change = [&](const std::wstring &name, bool test, uint32_t frequency) {
        if (name != live.name) return false;
        if (test) {
          ++tests;
          if (rename) live.name = L"rebound";
          if (cancel) allow = false;
          return width != 998 && (width != 1600 || frequency == 0);
        }
        ++writes;
        if (!no_commit) {
          live.area.width = int(width);
          live.area.height = int(height);
          live.hz = frequency ? frequency - 1 : 60;
        }
        return true;
      };
      return switch_virtual_mode(exclusive, width, height, hz, result, [&]{return live;},
                                 change, [&]{return allow;}, [&]{++pauses;});
    };
    if (run(1280,720,60) != ModeChange::Applied || writes || tests) return false;
    if (run(2560,1600,120) != ModeChange::Applied || writes != 1 || result.area.height != 1600) return false;
    for (int i=0; i<30; ++i) {
      const auto w = i % 2 ? 2560 : 1280, h = i % 2 ? 1600 : 720;
      if (run(w,h,120) != ModeChange::Applied || !result.matches(w,h,120)) return false;
      if (run(w,h,120) != ModeChange::Applied || writes != i+2) return false;
    }
    if (run(2560,1600,144) != ModeChange::Applied || writes != 32) return false;
    live.cloned = true;
    if (run(1280,720,60) != ModeChange::Wait || tests != 32) return false;
    live.cloned = false;
    live.sole = !exclusive;
    if (run(1280,720,60) != ModeChange::Wait || writes != 32) return false;
    live.sole = exclusive;
    rename = true;
    if (run(1280,720,60) != ModeChange::Wait || writes != 32) return false;
    rename = false;
    if (run(998,720,60) != ModeChange::Recreate || writes != 32) return false;
    if (run(1600,900,120) != ModeChange::Applied || result.hz != 60 || writes != 33) return false;
    if (run(1600,900,120) != ModeChange::Recreate || writes != 33) return false;
    no_commit = true;
    if (run(1280,720,60) != ModeChange::Recreate || !pauses || writes != 34) return false;
    cancel = true;
    if (run(1280,720,60) != ModeChange::Cancelled || writes != 34) return false;
  }
  return true;
}

int main() {
  if (!virtual_modes()) return 97;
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
  // Never turn a failed ordinary virtual request into a successful mirror.
  for (auto intent : {DisplayMode::Exclusive, DisplayMode::Extend}) {
    for (bool stretch : {false, true}) {
      display.configure(intent, 160, 90, 60, stretch);
      if (display.capture_ready() || display.is_virtual() || display.display_scale(0, 0, state)) return 95;
      if (display.viewport().width || display.viewport().height) return 96;
    }
    display.release();
  }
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
