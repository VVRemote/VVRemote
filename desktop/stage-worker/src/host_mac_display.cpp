#if defined(__APPLE__)
  #include "host_unix_display.h"

  #include <CoreGraphics/CoreGraphics.h>

namespace vibe::host_daemon::unix_display {
  namespace {
    Mode describe(CGDisplayModeRef m) {
      const auto w = CGDisplayModeGetPixelWidth(m), h = CGDisplayModeGetPixelHeight(m);
      const auto points_w = CGDisplayModeGetWidth(m), points_h = CGDisplayModeGetHeight(m);
      if (w < 2 || h < 2 || w > INT32_MAX || h > INT32_MAX || !points_w || !points_h) {
        return {};
      }
      const auto hz = CGDisplayModeGetRefreshRate(m);
      // ScreenCaptureKit consumes backing pixels. The logical desktop in
      // Quartz points can differ, even when the scanout size stays the same.
      const auto scale = 100 * w / points_w;
      const bool exact = scale * points_w == 100 * w && scale * points_h == 100 * h;
      return {uint32_t(CGDisplayModeGetIODisplayModeID(m)), uint32_t(w), uint32_t(h), hz >= 1 && hz <= 1000 ? uint32_t(std::lround(hz * 100)) : 0U, exact ? uint32_t(scale) : 0U};
    }

    template<class F>
    bool visit_modes(CGDirectDisplayID id, F visit) {
      const void *key = kCGDisplayShowDuplicateLowResolutionModes;
      const void *value = kCFBooleanTrue;
      auto options = CFDictionaryCreate(nullptr, &key, &value, 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
      if (!options) {
        return false;
      }
      auto modes = CGDisplayCopyAllDisplayModes(id, options);
      CFRelease(options);
      if (!modes) {
        return false;
      }
      bool done = false;
      for (CFIndex i = 0; !done && i < CFArrayGetCount(modes); ++i) {
        auto m = static_cast<CGDisplayModeRef>(const_cast<void *>(CFArrayGetValueAtIndex(modes, i)));
        if (m && CGDisplayModeIsUsableForDesktopGUI(m)) {
          done = visit(m, describe(m));
        }
      }
      CFRelease(modes);
      return done;
    }
  }  // namespace

  std::vector<Output> enumerate(bool include_modes) {
    // The current Mac input and capture backends both use the main display.
    const auto id = CGMainDisplayID();
    if (!id || !CGDisplayIsActive(id)) {
      return {};
    }
    auto live = CGDisplayCopyDisplayMode(id);
    if (!live) {
      return {};
    }
    Output out;
    out.mode = describe(live);
    CGDisplayModeRelease(live);
    if (!out.valid()) {
      return {};
    }
    out.id = id;
    out.name = std::to_string(id);
    out.primary = true;
    out.rotation = uint32_t(CGDisplayRotation(id));
    if (include_modes && !CGDisplayIsInMirrorSet(id) && !CGDisplayIsAsleep(id)) {
      visit_modes(id, [&](CGDisplayModeRef, Mode mode) {
        if (mode.width && mode.height) {
          out.choices.push_back(mode);
        }
        return false;
      });
      // Never apply a mode we have no means to restore.
      if (std::find(out.choices.begin(), out.choices.end(), out.mode) == out.choices.end()) {
        out.choices.clear();
      }
      out.scalable = !out.choices.empty();
    }
    return {std::move(out)};
  }

  bool apply(const Output &expected, const Output &desired) {
    if (!expected.same_target(desired) || !expected.matches(read(expected.name, false)) ||
        CGDisplayIsInMirrorSet(expected.id) || CGDisplayIsAsleep(expected.id)) {
      return false;
    }
    return visit_modes(expected.id, [&](CGDisplayModeRef m, Mode mode) {
      return mode == desired.mode && CGDisplaySetDisplayMode(expected.id, m, nullptr) == kCGErrorSuccess;
    });
  }
}  // namespace vibe::host_daemon::unix_display
#endif
