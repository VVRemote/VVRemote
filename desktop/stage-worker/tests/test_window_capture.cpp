/**
 * @file desktop/stage-worker/tests/test_window_capture.cpp
 * @brief Cross-platform unit tests for single-window WGC capture eligibility filtering,
 *        exact/fuzzy title & HWND resolution, CapturePolicy window-mode enforcement,
 *        and StreamViewport scoped input mapping across window move/resize.
 */
#include "capture_policy.h"
#include "host_window_capture.h"

#include <chrono>
#include <cstdio>
#include <vector>

#define CHECK(cond) do { \
  if (!(cond)) { \
    std::fprintf(stderr, "Window capture test failed at line %d: %s\n", __LINE__, #cond); \
    return 1; \
  } \
} while (false)

int main() {
  using namespace vibe::host_daemon;

  // 1. Eligibility filtering: hidden, minimized, cloaked, tool, owned, untitled, and zero-area windows are skipped.
  {
    CapturableWindow base {};
    base.hwnd = 0x1001;
    base.title = "Visual Studio Code";
    base.width = 1280;
    base.height = 720;
    CHECK(is_window_capturable(base));

    auto hidden = base; hidden.visible = false;
    CHECK(!is_window_capturable(hidden));

    auto minimized = base; minimized.minimized = true;
    CHECK(!is_window_capturable(minimized));

    auto cloaked = base; cloaked.cloaked = true;
    CHECK(!is_window_capturable(cloaked));

    auto tool = base; tool.tool_window = true;
    CHECK(!is_window_capturable(tool));

    auto owned = base; owned.has_owner = true;
    CHECK(!is_window_capturable(owned));

    auto untitled = base; untitled.title = "   ";
    CHECK(!is_window_capturable(untitled));

    auto zero_w = base; zero_w.width = 0;
    CHECK(!is_window_capturable(zero_w));

    auto zero_hwnd = base; zero_hwnd.hwnd = 0;
    CHECK(!is_window_capturable(zero_hwnd));
  }

  // 2. Resolution order: explicit HWND -> exact title -> case-insensitive exact -> fuzzy substring.
  {
    std::vector<CapturableWindow> windows {
      CapturableWindow { .hwnd = 0x1001, .title = "Hidden Editor", .width = 800, .height = 600, .visible = false },
      CapturableWindow { .hwnd = 0x1002, .title = "Minimized Code", .width = 800, .height = 600, .minimized = true },
      CapturableWindow { .hwnd = 0x1003, .title = "Cloaked Code", .width = 800, .height = 600, .cloaked = true },
      CapturableWindow { .hwnd = 0x2001, .title = "Project - Visual Studio Code - Workspace", .width = 1440, .height = 900 },
      CapturableWindow { .hwnd = 0x2002, .title = "Visual Studio Code", .width = 1280, .height = 720 },
      CapturableWindow { .hwnd = 0x2003, .title = "Blender 4.3", .width = 1920, .height = 1080 },
    };

    // Explicit HWND wins even if title differs.
    const auto by_hwnd = resolve_target_window(windows, 0x2003, "Visual Studio Code");
    CHECK(by_hwnd.has_value() && by_hwnd->hwnd == 0x2003);

    // Explicit HWND that is minimized/cloaked/missing falls back to title when title is non-empty.
    const auto stale_hwnd_with_title = resolve_target_window(windows, 0x1002, "Blender 4.3");
    CHECK(stale_hwnd_with_title.has_value() && stale_hwnd_with_title->hwnd == 0x2003);

    // Explicit HWND that is missing and no title returns nullopt.
    CHECK(!resolve_target_window(windows, 0x9999, "").has_value());

    // Exact title match beats longer fuzzy match.
    const auto exact = resolve_target_window(windows, 0, "Visual Studio Code");
    CHECK(exact.has_value() && exact->hwnd == 0x2002);

    // Case-insensitive exact match.
    const auto ci_exact = resolve_target_window(windows, 0, "visual studio code");
    CHECK(ci_exact.has_value() && ci_exact->hwnd == 0x2002);

    // Fuzzy substring match prefers earliest match position, then shortest title.
    const auto fuzzy = resolve_target_window(windows, 0, "studio code");
    CHECK(fuzzy.has_value() && fuzzy->hwnd == 0x2002);

    const auto fuzzy_blender = resolve_target_window(windows, 0, "blender");
    CHECK(fuzzy_blender.has_value() && fuzzy_blender->hwnd == 0x2003);

    // Filtered windows are never resolved by title.
    CHECK(!resolve_target_window(windows, 0, "Hidden Editor").has_value());
    CHECK(!resolve_target_window(windows, 0, "Cloaked Code").has_value());
  }

  // 3. HWND parser and hex formatter.
  {
    CHECK(parse_window_hwnd_value("4660") == 4660U);
    CHECK(parse_window_hwnd_value("0x1234") == 0x1234U);
    CHECK(parse_window_hwnd_value("  0X1a2B  ") == 0x1A2BU);
    CHECK(parse_window_hwnd_value("not-a-handle") == 0U);
    CHECK(parse_window_hwnd_value("") == 0U);
    CHECK(format_window_hwnd_hex(0x1234U) == "0x1234");
  }

  // 4. CapturePolicy: single-window mode always forces WGC on Ordinary desktop, never falls back to DDA,
  //    and preserves DesktopState::System boundary.
  {
    CapturePolicy policy;
    const auto t0 = std::chrono::steady_clock::now();
    StreamCaptureOptions opts {};
    opts.target_mode = CaptureTargetMode::Window;
    opts.preference = CapturePreference::Dda;
    opts.fps = 240;
    opts.experiments = vibe::video::experiment::move_rect;
    opts.allow_system = true;

    CHECK(parse_capture_target_mode("window") == CaptureTargetMode::Window);
    CHECK(parse_capture_target_mode("monitor") == CaptureTargetMode::Monitor);
    CHECK(parse_capture_target_mode("other") == CaptureTargetMode::Monitor);

    // Even after wgc_failed() and a System->Ordinary hold window, Window mode must remain WGC.
    policy.wgc_failed();
    CHECK(policy.select(DesktopState::Ordinary, opts, t0) == CaptureSource::Wgc);
    CHECK(policy.select(DesktopState::System, opts, t0) == CaptureSource::Dda);
    CHECK(policy.select(DesktopState::Ordinary, opts, t0 + std::chrono::milliseconds(100)) == CaptureSource::Wgc);

    opts.allow_system = false;
    CHECK(policy.select(DesktopState::System, opts, t0) == CaptureSource::Blocked);
  }

  // 5. StreamViewport scoped input mapping across window move and resize.
  {
    StreamViewport vp {200, 100, 800, 600};
    vp.fit(1920, 1080, false);
    // Center of stream maps to center of window.
    CHECK(vp.pixel_x(0.5f) == 200 + 400);
    CHECK(vp.pixel_y(0.5f) == 100 + 300);
    // Clamped edges stay inside window bounds.
    CHECK(vp.pixel_x(0.0f) == 200);
    CHECK(vp.pixel_x(1.0f) == 200 + 799);
    CHECK(vp.pixel_y(0.0f) == 100);
    CHECK(vp.pixel_y(1.0f) == 100 + 599);

    // After moving and resizing the window:
    StreamViewport moved {500, 250, 1000, 500};
    moved.fit(1920, 1080, false);
    CHECK(moved != vp);
    CHECK(moved.pixel_x(0.0f) == 500);
    CHECK(moved.pixel_x(1.0f) == 500 + 999);
    CHECK(moved.pixel_y(0.0f) == 250);
    CHECK(moved.pixel_y(1.0f) == 250 + 499);
  }

  std::printf("window capture unit tests passed\n");
  return 0;
}
