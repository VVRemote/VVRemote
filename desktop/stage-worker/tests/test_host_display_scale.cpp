#include "host_display_scale.h"
#include "virtual_mode_change.h"
#include "virtual_display_start.h"
#if defined(_WIN32)
#include "win_virtual_mode.h"
#endif
#include "virtual_display_path.h"
#include "host_cursor.h"
#include <cstdio>
#include <climits>
using namespace vibe::host_daemon;

static bool virtual_startup() {
  using namespace std::chrono_literals;
  const auto t = std::chrono::steady_clock::now();
  using Step = VirtualDisplayStart::Step;
  using Isolation = VirtualDisplayStart::Isolation;
  VirtualDisplayStart state;
  VirtualOutput live {};
  const auto next = [&](int ms) {
    return state.inspect(t + ms * 1ms, true, live, 2560, 1600, 120);
  };
  // A late driver still gets an immediate attempt on first publication, even
  // if its GDI name is unknown. Only real configuration failures back off.
  for (int ms = 0; ms < 2700; ms += 25) {
    if (!state.isolation_due(t + ms * 1ms, true)) return false;
    state.isolation_result(t + ms * 1ms, Isolation::Unavailable);
  }
  if (!state.isolation_due(t+2700ms,true)) return false;
  state.isolation_result(t+2700ms,Isolation::Rejected);
  // A laptop, an external display and a new virtual target that cannot
  // reach its full size until the other paths have been detached.
  live = {L"virtual", {1920,0,1280,720}, 60, false, false, 3};
  if (next(2750) != Step::Wait || state.isolation_due(t+2750ms,true) ||
      !state.isolation_due(t+2800ms,true)) return false;
  state.isolation_result(t+2800ms,Isolation::Applied);
  live.cloned = true;
  if (next(2825) != Step::Wait || state.isolation_due(t+2825ms,true) ||
      !state.isolation_due(t+3000ms,true)) return false;
  state.isolation_result(t+3000ms,Isolation::AlreadySole);
  live = {L"virtual", {0,0,1280,720}, 60, true, false, 1};
  if (next(3080) != Step::SetMode || next(3105) != Step::Wait ||
      state.isolation_due(t+3105ms,true)) return false;
  live.area = {0,0,2560,1600};
  live.hz = 120;
  if (next(3130) != Step::Wait) return false;
  live.name = L"renamed";
  if (next(3180) != Step::Wait || next(3230) != Step::Ready) return false;
  VirtualDisplayStart failing;
  for (int i=0; i<6; ++i) {
    if (!failing.isolation_due(t+i*600ms,true)) return false;
    failing.isolation_result(t+i*600ms,Isolation::Rejected);
  }
  if (failing.isolation_due(t+3900ms,true)) return false;
  VirtualDisplayStart secondary;
  if (secondary.isolation_due(t,false) ||
      secondary.inspect(t,false,{},2560,1600,120) != Step::Wait ||
      secondary.inspect(t,false,live,2560,1600,120) != Step::Wait) return false;
  live.area.x = 1920;
  live.sole = false;
  live.monitors = 2;
  if (secondary.inspect(t+100ms,false,live,2560,1600,120) != Step::Wait ||
      secondary.inspect(t+150ms,false,live,2560,1600,120) != Step::Ready) return false;

  VirtualModeStability stable;
  using Check = VirtualModeStability::Step;
  const DisplaySize tablet {3200,2136}, saved {3840,2160}, game {2560,1440};
  stable.begin(t,tablet);
  if (stable.inspect(t+100ms,game,false,false)!=Check::Accept ||
      stable.inspect(t+250ms,saved,true,true)!=Check::Accept ||
      stable.inspect(t+500ms,tablet,false,false)!=Check::Accept) return false;
  // Independent restores re-arm even after the old three-second startup window.
  for (int n=0; n<10; ++n) {
    const auto at=t+10s+n*2s;
    if (stable.inspect(at,saved,true,false)!=Check::Verify ||
        stable.inspect(at+149ms,saved,true,false)!=Check::Verify ||
        stable.inspect(at+150ms,saved,true,false)!=Check::Repair) return false;
    stable.attempted(at+150ms);
    if (stable.stats().restored!=unsigned(n) || stable.stats().warning) return false;
    if (stable.inspect(at+500ms,tablet,false,false)!=Check::Accept ||
        stable.stats().restored!=unsigned(n+1) ||
        stable.inspect(at+1s,tablet,false,false)!=Check::Accept) return false;
  }
  // A transition, a different mode, or fullscreen takeover cancels the evidence.
  if (stable.inspect(t+1min,saved,true,false)!=Check::Verify ||
      stable.inspect(t+1min+150ms,game,false,false)!=Check::Accept ||
      stable.inspect(t+1min+300ms,saved,true,false)!=Check::Verify ||
      stable.inspect(t+1min+450ms,saved,true,true)!=Check::Accept ||
      stable.inspect(t+1min+600ms,saved,true,false)!=Check::Verify) return false;
  stable.interrupt();
  if (stable.inspect(t+1min+800ms,saved,true,false)!=Check::Verify ||
      stable.inspect(t+1min+950ms,tablet,false,false)!=Check::Accept) return false;

  // An external writer that immediately undoes every change must not
  // continuously flicker the screen, even when each first readback matches.
  stable.begin(t,tablet);
  for (int i=0; i<3; ++i) {
    const auto start=t+i*700ms;
    if (stable.inspect(start,saved,true,false)!=Check::Verify ||
        stable.inspect(start+160ms,saved,true,false)!=Check::Repair) return false;
    stable.attempted(start+160ms);
    stable.confirmed(start+160ms);
  }
  if (stable.inspect(t+2100ms,saved,true,false)!=Check::Verify ||
      stable.inspect(t+2260ms,saved,true,false)!=Check::Failed || stable.stats().attempts!=3 ||
      stable.inspect(t+3s,tablet,false,false)!=Check::Accept ||
      stable.inspect(t+4s,tablet,false,false)!=Check::Accept ||
      stable.inspect(t+5s,saved,true,false)!=Check::Verify ||
      stable.inspect(t+5200ms,saved,true,false)!=Check::Repair) return false;

  // Rejected writes: bounded retries, non-terminal warning, then a new
  // independent departure after a verified return to the requested size.
  stable.begin(t,tablet);
  auto at=t+3min;
  if (stable.inspect(at,saved,true,false)!=Check::Verify) return false;
  for (int i=0; i<3; ++i) {
    at=stable.next_check(at);
    if (stable.inspect(at,saved,true,false)!=Check::Repair) return false;
    stable.attempted(at);
    if (stable.inspect(at+100ms,saved,true,false)!=Check::Verify) return false;
  }
  for (int i=1;i<=120;++i)
    if (stable.inspect(at+i*1s,saved,true,false)!=Check::Failed) return false;
  if (stable.stats().attempts!=3 || stable.stats().exhausted!=1 ||
      stable.stats().restored || !stable.stats().warning) return false;
  if (stable.inspect(at+121s,tablet,false,false)!=Check::Accept || stable.stats().warning ||
      stable.inspect(at+122s,saved,true,false)!=Check::Verify ||
      stable.inspect(at+123s,saved,true,false)!=Check::Repair) return false;
#if defined(_WIN32)
  // A healthy stream cannot run the repair callback or query the
  // application/desktop checks. No real screen is touched by this test.
  VirtualModeMonitor monitor;
  monitor.begin(t,L"",3200,2136);
  StreamViewport live_area {0,0,3200,2136};
  auto check_at=t;
  unsigned queries=0;
  for (int i=0;i<10000;++i) {
    if (monitor.check(t+i*500ms,true,144,L"",live_area,check_at,
                      [&] { ++queries; return VirtualOutput{}; },
                      [&] { ++queries; return true; }) != Check::Accept) return false;
  }
  if (queries || monitor.stats().attempts) return false;
  VirtualTarget target {{4,5},7};
  DISPLAYCONFIG_MODE_INFO source {};
  DISPLAYCONFIG_PATH_INFO path {};
  path.sourceInfo.id = 11;
  path.sourceInfo.adapterId = target.adapter;
  path.targetInfo.adapterId = target.adapter;
  path.targetInfo.id = target.id;
  if (prepare_exclusive_path(path,source,target,2560,1600,120)) return false;
  path.targetInfo.targetAvailable = TRUE;
  path.targetInfo.adapterId.HighPart++;
  if (prepare_exclusive_path(path,source,target,2560,1600,120)) return false;
  path.targetInfo.adapterId = target.adapter;
  if (!prepare_exclusive_path(path,source,target,2560,1600,120) ||
      path.flags != DISPLAYCONFIG_PATH_ACTIVE || path.sourceInfo.modeInfoIdx != 0 ||
      path.targetInfo.modeInfoIdx != DISPLAYCONFIG_PATH_MODE_IDX_INVALID ||
      source.id != 11 || source.sourceMode.width != 2560 || source.sourceMode.height != 1600 ||
      source.sourceMode.position.x || source.sourceMode.position.y ||
      path.targetInfo.refreshRate.Numerator != 120) return false;
#endif
  return true;
}

// Fake only the CCD boundary. Exercise the same preflight, commit and
// readback ordering as the native capture loop without touching a monitor.
static bool virtual_modes() {
  for (bool exclusive : {true, false}) {
    VirtualOutput live {L"vdd", {exclusive ? 0 : 1920, 0, 1280, 720}, 60, exclusive, false, exclusive ? 1 : 2};
    VirtualOutput result;
    int tests = 0, writes = 0, pauses = 0;
    bool allow = true, rename = false, cancel = false, no_commit = false;
    auto run = [&](uint32_t width, uint32_t height, uint32_t hz, bool deferred = false) {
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
                                 change, [&]{return allow;}, [&]{++pauses;}, deferred);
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
    pauses = 0;
    if (run(1280,720,60,true) != ModeChange::Wait || pauses || writes != 35) return false;
    cancel = true;
    if (run(1280,720,60) != ModeChange::Cancelled || writes != 35) return false;
  }
  return true;
}

int main() {
  if (!virtual_startup()) return 98;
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
