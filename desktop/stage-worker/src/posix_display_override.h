/**
 * @file desktop/stage-worker/src/posix_display_override.h
 * @brief Linux XRandR and macOS CoreGraphics physical display mode override
 *        and crash-recovery implementation for `HostSessionDisplay`.
 */
#pragma once

#include "host_session_display.h"
#include "posix_display_recovery.h"

#include <atomic>
#include <cmath>
#include <cstdlib>
#include <mutex>
#include <vector>

#if defined(__APPLE__)
  #include <CoreFoundation/CoreFoundation.h>
  #include <CoreGraphics/CoreGraphics.h>
  #include <unistd.h>
#elif defined(VIBE_HAS_X11)
  #include <X11/Xlib.h>
  #include <X11/extensions/Xrandr.h>
  #include <unistd.h>
#endif

namespace vibe::host_daemon::posix_display {

#if defined(__APPLE__)
  namespace detail {
    inline std::mutex &override_mutex() noexcept {
      static std::mutex mu;
      return mu;
    }
    inline CGDirectDisplayID &active_display() noexcept {
      static CGDirectDisplayID id = 0;
      return id;
    }
    inline CGDisplayModeRef &active_original_mode() noexcept {
      static CGDisplayModeRef mode = nullptr;
      return mode;
    }
    inline std::atomic<bool> &atexit_registered() noexcept {
      static std::atomic<bool> registered {false};
      return registered;
    }

    inline void restore_mac_mode_atexit() noexcept {
      std::lock_guard<std::mutex> lock(override_mutex());
      if (active_display() && active_original_mode()) {
        (void) CGDisplaySetDisplayMode(active_display(), active_original_mode(), nullptr);
        CGDisplayModeRelease(active_original_mode());
        active_original_mode() = nullptr;
        active_display() = 0;
        clear_posix_display_recovery();
      }
    }

    inline CFArrayRef copy_all_mac_modes(CGDirectDisplayID id) noexcept {
      const void *keys[1] {kCGDisplayShowDuplicateLowResolutionModes};
      const void *vals[1] {kCFBooleanTrue};
      CFDictionaryRef opts = CFDictionaryCreate(
        kCFAllocatorDefault, keys, vals, 1,
        &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks
      );
      CFArrayRef modes = CGDisplayCopyAllDisplayModes(id, opts);
      if (opts) CFRelease(opts);
      return modes;
    }
  }  // namespace detail

  struct MacPhysicalOverride {
    CGDirectDisplayID display_id = 0;
    CGDisplayModeRef original_mode = nullptr;
    bool applied = false;

    bool resize(CGDirectDisplayID id, uint32_t width, uint32_t height, uint32_t target_fps,
                StreamViewport &area) {
      if (!id || !CGDisplayIsActive(id)) return false;
      CGDisplayModeRef current = CGDisplayCopyDisplayMode(id);
      if (!current) return false;
      const auto cur_w = CGDisplayModeGetPixelWidth(current);
      const auto cur_h = CGDisplayModeGetPixelHeight(current);
      const double cur_hz = CGDisplayModeGetRefreshRate(current);

      CFArrayRef modes = detail::copy_all_mac_modes(id);
      if (!modes) {
        CGDisplayModeRelease(current);
        return false;
      }
      const CFIndex count = CFArrayGetCount(modes);
      std::vector<PosixDisplayModeCandidate> candidates;
      std::vector<CGDisplayModeRef> mode_refs;
      candidates.reserve(static_cast<std::size_t>(count));
      mode_refs.reserve(static_cast<std::size_t>(count));
      for (CFIndex i = 0; i < count; ++i) {
        auto *m = reinterpret_cast<CGDisplayModeRef>(const_cast<void *>(CFArrayGetValueAtIndex(modes, i)));
        if (!m || !CGDisplayModeIsUsableForDesktopGUI(m)) continue;
        const auto mw = CGDisplayModeGetPixelWidth(m);
        const auto mh = CGDisplayModeGetPixelHeight(m);
        const double mhz = CGDisplayModeGetRefreshRate(m);
        candidates.push_back(PosixDisplayModeCandidate {
          static_cast<uint64_t>(i),
          static_cast<uint32_t>(mw),
          static_cast<uint32_t>(mh),
          mhz >= 1.0 && mhz <= 1000.0 ? static_cast<uint32_t>(std::lround(mhz * 100.0)) : 0U,
        });
        mode_refs.push_back(m);
      }
      const std::size_t idx = select_exact_posix_display_mode(candidates, width, height, target_fps);
      if (idx >= mode_refs.size()) {
        CFRelease(modes);
        CGDisplayModeRelease(current);
        return false;
      }

      PosixDisplayRecoveryRecord rec {};
      rec.pid = static_cast<int64_t>(::getpid());
      rec.display_id = static_cast<uint32_t>(id);
      rec.pixel_w = static_cast<uint32_t>(cur_w);
      rec.pixel_h = static_cast<uint32_t>(cur_h);
      rec.refresh_x100 = cur_hz >= 1.0 && cur_hz <= 1000.0 ? static_cast<uint32_t>(std::lround(cur_hz * 100.0)) : 0U;
      (void) save_posix_display_recovery(rec);

      const CGError err = CGDisplaySetDisplayMode(id, mode_refs[idx], nullptr);
      CFRelease(modes);
      if (err != kCGErrorSuccess) {
        clear_posix_display_recovery();
        CGDisplayModeRelease(current);
        return false;
      }

      display_id = id;
      original_mode = current;
      applied = true;
      {
        std::lock_guard<std::mutex> lock(detail::override_mutex());
        if (detail::active_original_mode()) CGDisplayModeRelease(detail::active_original_mode());
        detail::active_display() = id;
        detail::active_original_mode() = CGDisplayModeRetain(original_mode);
        if (!detail::atexit_registered().exchange(true, std::memory_order_acq_rel)) {
          std::atexit(&detail::restore_mac_mode_atexit);
        }
      }

      area.x = 0;
      area.y = 0;
      area.width = int(width);
      area.height = int(height);
      return true;
    }

    ~MacPhysicalOverride() {
      if (!applied) return;
      if (display_id && original_mode) {
        (void) CGDisplaySetDisplayMode(display_id, original_mode, nullptr);
      }
      if (original_mode) {
        CGDisplayModeRelease(original_mode);
        original_mode = nullptr;
      }
      {
        std::lock_guard<std::mutex> lock(detail::override_mutex());
        if (detail::active_original_mode()) {
          CGDisplayModeRelease(detail::active_original_mode());
          detail::active_original_mode() = nullptr;
        }
        detail::active_display() = 0;
      }
      clear_posix_display_recovery();
      applied = false;
    }
  };

  inline void recover_interrupted_mode() noexcept {
    PosixDisplayRecoveryRecord rec {};
    if (!load_posix_display_recovery(rec) || !posix_recovery_owner_exited(rec.pid)) return;
    if (rec.display_id && CGDisplayIsActive(rec.display_id)) {
      if (CFArrayRef modes = detail::copy_all_mac_modes(rec.display_id)) {
        const CFIndex count = CFArrayGetCount(modes);
        std::vector<PosixDisplayModeCandidate> candidates;
        std::vector<CGDisplayModeRef> mode_refs;
        for (CFIndex i = 0; i < count; ++i) {
          auto *m = reinterpret_cast<CGDisplayModeRef>(const_cast<void *>(CFArrayGetValueAtIndex(modes, i)));
          if (!m || !CGDisplayModeIsUsableForDesktopGUI(m)) continue;
          const double hz = CGDisplayModeGetRefreshRate(m);
          candidates.push_back(PosixDisplayModeCandidate {
            static_cast<uint64_t>(i),
            static_cast<uint32_t>(CGDisplayModeGetPixelWidth(m)),
            static_cast<uint32_t>(CGDisplayModeGetPixelHeight(m)),
            hz >= 1.0 && hz <= 1000.0 ? static_cast<uint32_t>(std::lround(hz * 100.0)) : 0U,
          });
          mode_refs.push_back(m);
        }
        const std::size_t idx = select_exact_posix_display_mode(
          candidates, rec.pixel_w, rec.pixel_h, (rec.refresh_x100 + 50U) / 100U);
        if (idx < mode_refs.size()) {
          (void) CGDisplaySetDisplayMode(rec.display_id, mode_refs[idx], nullptr);
        }
        CFRelease(modes);
      }
    }
    clear_posix_display_recovery();
  }

#elif defined(VIBE_HAS_X11)
  namespace detail {
    struct X11SavedOverride {
      RRCrtc crtc = None;
      RRMode mode = None;
      int x = 0, y = 0;
      Rotation rotation = RR_Rotate_0;
      int screen_w = 0, screen_h = 0, screen_mm_w = 0, screen_mm_h = 0;
      std::vector<RROutput> outputs;
      bool sole_active_crtc = false;
    };

    inline std::mutex &override_mutex() noexcept {
      static std::mutex mu;
      return mu;
    }
    inline X11SavedOverride &active_override() noexcept {
      static X11SavedOverride saved {};
      return saved;
    }
    inline bool &has_active_override() noexcept {
      static bool active = false;
      return active;
    }
    inline std::atomic<bool> &atexit_registered() noexcept {
      static std::atomic<bool> registered {false};
      return registered;
    }

    inline uint32_t xrandr_mode_refresh_x100(const XRRModeInfo &mode) noexcept {
      if (!mode.hTotal || !mode.vTotal) return 0U;
      double hz = double(mode.dotClock) / double(mode.hTotal) / double(mode.vTotal);
      if (mode.modeFlags & RR_Interlace) hz *= 2.0;
      if (mode.modeFlags & RR_DoubleScan) hz /= 2.0;
      return (hz >= 1.0 && hz <= 1000.0) ? static_cast<uint32_t>(std::lround(hz * 100.0)) : 0U;
    }

    inline bool apply_xrandr_restore(const X11SavedOverride &saved) noexcept {
      if (saved.crtc == None || saved.mode == None || saved.outputs.empty()) return false;
      Display *d = XOpenDisplay(nullptr);
      if (!d) return false;
      const int screen = DefaultScreen(d);
      const Window root = DefaultRootWindow(d);
      XRRScreenResources *res = XRRGetScreenResourcesCurrent(d, root);
      if (!res) res = XRRGetScreenResources(d, root);
      if (!res) {
        XCloseDisplay(d);
        return false;
      }
      const int cur_w = DisplayWidth(d, screen);
      const int cur_h = DisplayHeight(d, screen);
      int min_w = 0, min_h = 0, max_w = 0, max_h = 0;
      const bool has_range = XRRGetScreenSizeRange(d, root, &min_w, &min_h, &max_w, &max_h) != 0;
      XGrabServer(d);
      if (has_range && saved.screen_w > 0 && saved.screen_h > 0 &&
          (saved.screen_w > cur_w || saved.screen_h > cur_h) &&
          saved.screen_w >= min_w && saved.screen_w <= max_w &&
          saved.screen_h >= min_h && saved.screen_h <= max_h) {
        XRRSetScreenSize(d, root, saved.screen_w, saved.screen_h,
                         std::max(1, saved.screen_mm_w), std::max(1, saved.screen_mm_h));
      }
      std::vector<RROutput> outs = saved.outputs;
      const Status st = XRRSetCrtcConfig(
        d, res, saved.crtc, CurrentTime, saved.x, saved.y, saved.mode, saved.rotation,
        outs.data(), static_cast<int>(outs.size())
      );
      if (st == RRSetConfigSuccess && saved.sole_active_crtc && has_range &&
          saved.screen_w >= min_w && saved.screen_w <= max_w &&
          saved.screen_h >= min_h && saved.screen_h <= max_h) {
        XRRSetScreenSize(d, root, saved.screen_w, saved.screen_h,
                         std::max(1, saved.screen_mm_w), std::max(1, saved.screen_mm_h));
      }
      XUngrabServer(d);
      XSync(d, False);
      XRRFreeScreenResources(res);
      XCloseDisplay(d);
      return st == RRSetConfigSuccess;
    }

    inline void restore_x11_mode_atexit() noexcept {
      std::lock_guard<std::mutex> lock(override_mutex());
      if (has_active_override()) {
        (void) apply_xrandr_restore(active_override());
        has_active_override() = false;
        active_override() = {};
        clear_posix_display_recovery();
      }
    }
  }  // namespace detail

  struct X11PhysicalOverride {
    detail::X11SavedOverride saved {};
    bool applied = false;

    bool resize(uint32_t width, uint32_t height, uint32_t target_fps, StreamViewport &area) {
      Display *d = XOpenDisplay(nullptr);
      if (!d) return false;
      int major = 0, minor = 0;
      if (!XRRQueryVersion(d, &major, &minor) || major < 1 || (major == 1 && minor < 2)) {
        XCloseDisplay(d);
        return false;
      }
      const int screen = DefaultScreen(d);
      const Window root = DefaultRootWindow(d);
      XRRScreenResources *res = (major > 1 || minor >= 3)
        ? XRRGetScreenResourcesCurrent(d, root)
        : XRRGetScreenResources(d, root);
      if (!res) {
        XCloseDisplay(d);
        return false;
      }

      const RROutput primary = (major > 1 || minor >= 3) ? XRRGetOutputPrimary(d, root) : None;
      RROutput chosen_output = None;
      RRCrtc chosen_crtc = None;
      XRROutputInfo *chosen_out_info = nullptr;
      XRRCrtcInfo *chosen_crtc_info = nullptr;
      int active_crtcs = 0;

      for (int i = 0; i < res->ncrtc; ++i) {
        if (auto *ci = XRRGetCrtcInfo(d, res, res->crtcs[i])) {
          if (ci->mode != None && ci->noutput > 0) ++active_crtcs;
          XRRFreeCrtcInfo(ci);
        }
      }

      for (int i = 0; i < res->noutput; ++i) {
        const RROutput out = res->outputs[i];
        XRROutputInfo *oi = XRRGetOutputInfo(d, res, out);
        if (!oi) continue;
        if (oi->connection == RR_Connected && oi->crtc != None) {
          XRRCrtcInfo *ci = XRRGetCrtcInfo(d, res, oi->crtc);
          if (ci && ci->mode != None) {
            const bool is_primary = (primary != None && out == primary);
            if (!chosen_out_info || is_primary) {
              if (chosen_out_info) XRRFreeOutputInfo(chosen_out_info);
              if (chosen_crtc_info) XRRFreeCrtcInfo(chosen_crtc_info);
              chosen_output = out;
              chosen_crtc = oi->crtc;
              chosen_out_info = oi;
              chosen_crtc_info = ci;
              if (is_primary) break;
              continue;
            }
          }
          if (ci) XRRFreeCrtcInfo(ci);
        }
        XRRFreeOutputInfo(oi);
      }

      if (!chosen_out_info || !chosen_crtc_info || chosen_output == None || chosen_crtc == None) {
        if (chosen_out_info) XRRFreeOutputInfo(chosen_out_info);
        if (chosen_crtc_info) XRRFreeCrtcInfo(chosen_crtc_info);
        XRRFreeScreenResources(res);
        XCloseDisplay(d);
        return false;
      }

      std::vector<PosixDisplayModeCandidate> candidates;
      candidates.reserve(static_cast<std::size_t>(chosen_out_info->nmode));
      for (int i = 0; i < chosen_out_info->nmode; ++i) {
        const RRMode mid = chosen_out_info->modes[i];
        for (int m = 0; m < res->nmode; ++m) {
          if (res->modes[m].id == mid) {
            candidates.push_back(PosixDisplayModeCandidate {
              static_cast<uint64_t>(mid),
              res->modes[m].width,
              res->modes[m].height,
              detail::xrandr_mode_refresh_x100(res->modes[m]),
            });
            break;
          }
        }
      }
      const std::size_t idx = select_exact_posix_display_mode(candidates, width, height, target_fps);
      if (idx >= candidates.size()) {
        XRRFreeOutputInfo(chosen_out_info);
        XRRFreeCrtcInfo(chosen_crtc_info);
        XRRFreeScreenResources(res);
        XCloseDisplay(d);
        return false;
      }

      const RRMode target_mode = static_cast<RRMode>(candidates[idx].id);
      saved.crtc = chosen_crtc;
      saved.mode = chosen_crtc_info->mode;
      saved.x = chosen_crtc_info->x;
      saved.y = chosen_crtc_info->y;
      saved.rotation = chosen_crtc_info->rotation;
      saved.screen_w = DisplayWidth(d, screen);
      saved.screen_h = DisplayHeight(d, screen);
      saved.screen_mm_w = DisplayWidthMM(d, screen);
      saved.screen_mm_h = DisplayHeightMM(d, screen);
      saved.sole_active_crtc = (active_crtcs <= 1);
      saved.outputs.assign(chosen_crtc_info->outputs, chosen_crtc_info->outputs + chosen_crtc_info->noutput);

      PosixDisplayRecoveryRecord rec {};
      rec.pid = static_cast<int64_t>(::getpid());
      rec.crtc = static_cast<uint64_t>(saved.crtc);
      rec.mode_id = static_cast<uint64_t>(saved.mode);
      rec.x = saved.x;
      rec.y = saved.y;
      rec.rotation = static_cast<uint32_t>(saved.rotation);
      rec.screen_w = saved.screen_w;
      rec.screen_h = saved.screen_h;
      rec.screen_mm_w = saved.screen_mm_w;
      rec.screen_mm_h = saved.screen_mm_h;
      for (RROutput o : saved.outputs) rec.outputs.push_back(static_cast<uint64_t>(o));
      (void) save_posix_display_recovery(rec);

      int min_w = 0, min_h = 0, max_w = 0, max_h = 0;
      const bool has_range = XRRGetScreenSizeRange(d, root, &min_w, &min_h, &max_w, &max_h) != 0;
      const int req_screen_w = std::max(saved.x + int(width), saved.sole_active_crtc ? int(width) : saved.screen_w);
      const int req_screen_h = std::max(saved.y + int(height), saved.sole_active_crtc ? int(height) : saved.screen_h);
      const int target_mm_w = saved.screen_w > 0
        ? std::max(1, int(std::lround(double(saved.screen_mm_w) * double(req_screen_w) / double(saved.screen_w))))
        : std::max(1, saved.screen_mm_w);
      const int target_mm_h = saved.screen_h > 0
        ? std::max(1, int(std::lround(double(saved.screen_mm_h) * double(req_screen_h) / double(saved.screen_h))))
        : std::max(1, saved.screen_mm_h);

      XGrabServer(d);
      if (has_range && (req_screen_w > saved.screen_w || req_screen_h > saved.screen_h) &&
          req_screen_w >= min_w && req_screen_w <= max_w &&
          req_screen_h >= min_h && req_screen_h <= max_h) {
        XRRSetScreenSize(d, root, req_screen_w, req_screen_h, target_mm_w, target_mm_h);
      }
      const Status st = XRRSetCrtcConfig(
        d, res, saved.crtc, CurrentTime, saved.x, saved.y, target_mode, saved.rotation,
        saved.outputs.data(), static_cast<int>(saved.outputs.size())
      );
      if (st == RRSetConfigSuccess && saved.sole_active_crtc && has_range &&
          req_screen_w >= min_w && req_screen_w <= max_w &&
          req_screen_h >= min_h && req_screen_h <= max_h &&
          (req_screen_w != saved.screen_w || req_screen_h != saved.screen_h)) {
        XRRSetScreenSize(d, root, req_screen_w, req_screen_h, target_mm_w, target_mm_h);
      }
      XUngrabServer(d);
      XSync(d, False);

      XRRFreeOutputInfo(chosen_out_info);
      XRRFreeCrtcInfo(chosen_crtc_info);
      XRRFreeScreenResources(res);
      XCloseDisplay(d);

      if (st != RRSetConfigSuccess) {
        clear_posix_display_recovery();
        return false;
      }

      applied = true;
      {
        std::lock_guard<std::mutex> lock(detail::override_mutex());
        detail::active_override() = saved;
        detail::has_active_override() = true;
        if (!detail::atexit_registered().exchange(true, std::memory_order_acq_rel)) {
          std::atexit(&detail::restore_x11_mode_atexit);
        }
      }

      area.x = saved.x;
      area.y = saved.y;
      area.width = int(width);
      area.height = int(height);
      return true;
    }

    ~X11PhysicalOverride() {
      if (!applied) return;
      (void) detail::apply_xrandr_restore(saved);
      {
        std::lock_guard<std::mutex> lock(detail::override_mutex());
        detail::has_active_override() = false;
        detail::active_override() = {};
      }
      clear_posix_display_recovery();
      applied = false;
    }
  };

  inline void recover_interrupted_mode() noexcept {
    PosixDisplayRecoveryRecord rec {};
    if (!load_posix_display_recovery(rec) || !posix_recovery_owner_exited(rec.pid)) return;
    detail::X11SavedOverride saved {};
    saved.crtc = static_cast<RRCrtc>(rec.crtc);
    saved.mode = static_cast<RRMode>(rec.mode_id);
    saved.x = rec.x;
    saved.y = rec.y;
    saved.rotation = static_cast<Rotation>(rec.rotation);
    saved.screen_w = rec.screen_w;
    saved.screen_h = rec.screen_h;
    saved.screen_mm_w = rec.screen_mm_w;
    saved.screen_mm_h = rec.screen_mm_h;
    saved.sole_active_crtc = true;
    for (uint64_t o : rec.outputs) saved.outputs.push_back(static_cast<RROutput>(o));
    (void) detail::apply_xrandr_restore(saved);
    clear_posix_display_recovery();
  }
#else
  inline void recover_interrupted_mode() noexcept {}
#endif

}  // namespace vibe::host_daemon::posix_display
