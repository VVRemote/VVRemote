#pragma once

#if defined(VIBE_HAS_X11)
#include "host_linux_wake.h"
#include "host_screen_capture.h"
#include "host_x11_display.h"

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstdlib>
#include <cstring>
#include <mutex>
#include <string>
#include <string_view>
#include <sys/ipc.h>
#include <sys/shm.h>
#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <X11/extensions/XShm.h>
#include <X11/extensions/Xdamage.h>
#include <X11/extensions/Xfixes.h>
#include <X11/extensions/Xrandr.h>

namespace vibe::host_daemon {

  class X11ScreenCapture {
    struct ErrorTrap {
      static inline std::mutex trap_mutex;
      static inline std::atomic<int> error_code {0};
      Display *dpy = nullptr;
      XErrorHandler prev = nullptr;
      std::unique_lock<std::mutex> guard;

      explicit ErrorTrap(Display *d) : dpy(d), guard(trap_mutex) {
        error_code.store(0, std::memory_order_relaxed);
        prev = XSetErrorHandler(&handler);
      }
      ~ErrorTrap() {
        if (dpy) XSync(dpy, False);
        XSetErrorHandler(prev);
      }
      static int handler(Display *, XErrorEvent *ev) {
        if (ev) error_code.store(ev->error_code, std::memory_order_relaxed);
        return 0;
      }
      bool check() {
        if (dpy) XSync(dpy, False);
        return error_code.load(std::memory_order_relaxed) != 0;
      }
    };

    Display *x_dpy_ = nullptr;
    std::chrono::steady_clock::time_point next_open_ {};
    video::LinuxFrameWake wake_ {};
    bool pending_change_ = true;
    DirtyRegions pending_regions_ {};
    DesktopRect pending_bounds_ {};
    bool have_frame_ = false;
    int last_mon_x_ = 0;
    int last_mon_y_ = 0;

    XImage *shm_image_ = nullptr;
    XShmSegmentInfo shm_info_ {};
    bool shm_attached_ = false;
    bool shm_checked_ = false;
    bool shm_supported_ = false;
    uint32_t shm_w_ = 0;
    uint32_t shm_h_ = 0;

    bool fixes_supported_ = false;
    int fixes_event_base_ = 0;
    int fixes_error_base_ = 0;
    bool damage_supported_ = false;
    int damage_event_base_ = 0;
    int damage_error_base_ = 0;
    Damage damage_ = None;
    Window damage_root_ = None;

    bool last_composite_cursor_ = false;
    bool had_cursor_ = false;
    int last_cursor_x_ = 0;
    int last_cursor_y_ = 0;
    unsigned long last_cursor_serial_ = 0;
    DesktopRect last_cursor_rect_ {};

    void destroy_shm() noexcept {
      if (shm_attached_ && x_dpy_) {
        ErrorTrap trap(x_dpy_);
        XShmDetach(x_dpy_, &shm_info_);
        (void) trap.check();
        shm_attached_ = false;
      }
      if (shm_image_) {
        XDestroyImage(shm_image_);
        shm_image_ = nullptr;
      }
      if (shm_info_.shmaddr && shm_info_.shmaddr != reinterpret_cast<char *>(-1)) {
        shmdt(shm_info_.shmaddr);
        shm_info_.shmaddr = nullptr;
      }
      if (shm_info_.shmid >= 0) {
        shmctl(shm_info_.shmid, IPC_RMID, nullptr);
        shm_info_.shmid = -1;
      }
      shm_w_ = shm_h_ = 0;
    }

    void destroy_damage() noexcept {
      if (damage_ != None && x_dpy_) {
        ErrorTrap trap(x_dpy_);
        XDamageDestroy(x_dpy_, damage_);
        (void) trap.check();
        damage_ = None;
      }
      damage_root_ = None;
      wake_.set_fd(-1);
      wake_.set_ready(false);
    }

    bool ensure_shm(Visual *visual, unsigned int depth, uint32_t w, uint32_t h) {
      if (!x_dpy_ || !visual) return false;
      const char *disable_shm = std::getenv("VIBE_X11_DISABLE_SHM");
      if (disable_shm && std::string_view(disable_shm) == "1") {
        destroy_shm();
        return false;
      }
      if (!shm_checked_) {
        shm_checked_ = true;
        shm_supported_ = XShmQueryExtension(x_dpy_) == True;
      }
      if (!shm_supported_) return false;
      if (shm_attached_ && shm_image_ && shm_w_ == w && shm_h_ == h) return true;

      destroy_shm();
      shm_info_ = {};
      shm_info_.shmid = -1;
      shm_image_ = XShmCreateImage(x_dpy_, visual, depth, ZPixmap, nullptr, &shm_info_, w, h);
      if (!shm_image_ || shm_image_->bytes_per_line <= 0 || shm_image_->height <= 0) {
        destroy_shm();
        return false;
      }
      const std::size_t seg_size =
        static_cast<std::size_t>(shm_image_->bytes_per_line) * static_cast<std::size_t>(shm_image_->height);
      shm_info_.shmid = shmget(IPC_PRIVATE, seg_size, IPC_CREAT | 0600);
      if (shm_info_.shmid < 0) {
        destroy_shm();
        return false;
      }
      shm_info_.shmaddr = static_cast<char *>(shmat(shm_info_.shmid, nullptr, 0));
      if (shm_info_.shmaddr == reinterpret_cast<char *>(-1)) {
        shm_info_.shmaddr = nullptr;
        destroy_shm();
        return false;
      }
      shm_image_->data = shm_info_.shmaddr;
      shm_info_.readOnly = False;

      bool attached_ok = false;
      {
        ErrorTrap trap(x_dpy_);
        const Status st = XShmAttach(x_dpy_, &shm_info_);
        attached_ok = (st != 0) && !trap.check();
      }
      // Mark segment for automatic removal on detach or process exit/crash.
      shmctl(shm_info_.shmid, IPC_RMID, nullptr);
      shm_info_.shmid = -1;

      if (!attached_ok) {
        destroy_shm();
        shm_supported_ = false;
        return false;
      }
      shm_attached_ = true;
      shm_w_ = w;
      shm_h_ = h;
      return true;
    }

    void ensure_damage(Window root) {
      if (!x_dpy_ || !damage_supported_ || !fixes_supported_) return;
      if (damage_ != None && damage_root_ == root) return;
      destroy_damage();
      ErrorTrap trap(x_dpy_);
      Damage d = XDamageCreate(x_dpy_, root, XDamageReportNonEmpty);
      if (d != None && !trap.check()) {
        damage_ = d;
        damage_root_ = root;
        wake_.set_fd(ConnectionNumber(x_dpy_));
      }
    }

    static void copy_rect_32(const XImage *img, uint8_t *dst_base, uint32_t dst_stride, DesktopRect r) noexcept {
      if (r.empty() || !img || !img->data) return;
      const std::size_t row_bytes = static_cast<std::size_t>(r.width()) * 4U;
      for (uint32_t y = r.top; y < r.bottom; ++y) {
        auto *dst = dst_base + static_cast<std::size_t>(y) * dst_stride + static_cast<std::size_t>(r.left) * 4U;
        const auto *src = img->data + static_cast<std::size_t>(y) * static_cast<std::size_t>(img->bytes_per_line) +
                          static_cast<std::size_t>(r.left) * 4U;
        std::memcpy(dst, src, row_bytes);
      }
    }

  public:
    ~X11ScreenCapture() {
      destroy_damage();
      destroy_shm();
      if (x_dpy_ != nullptr) {
        XCloseDisplay(x_dpy_);
        x_dpy_ = nullptr;
      }
    }

    [[nodiscard]] void *frame_ready_event() const noexcept {
      return wake_.fd() >= 0 ? const_cast<video::LinuxFrameWake *>(&wake_) : nullptr;
    }

    [[nodiscard]] bool owns_input(const CapturedDesktopFrame &frame) const noexcept {
      return x_dpy_ != nullptr && !frame.bgra_pixels.empty();
    }

    void committed() noexcept {
      pending_change_ = false;
      pending_regions_.clear();
      pending_bounds_ = {};
      wake_.set_ready(x_dpy_ != nullptr && XQLength(x_dpy_) > 0);
    }

    bool capture(uint32_t display_index, StreamViewport &viewport, std::string &backend_label,
                 CapturedDesktopFrame &out_frame, bool composite_cursor = false) {
      if (!x_dpy_ && std::chrono::steady_clock::now() >= next_open_) {
        next_open_ = std::chrono::steady_clock::now() + std::chrono::seconds(1);
        x_dpy_ = XOpenDisplay(nullptr);
        if (x_dpy_) {
          shm_checked_ = false;
          shm_supported_ = false;
          fixes_supported_ = XFixesQueryExtension(x_dpy_, &fixes_event_base_, &fixes_error_base_) == True;
          damage_supported_ = XDamageQueryExtension(x_dpy_, &damage_event_base_, &damage_error_base_) == True;
        }
      }
      if (x_dpy_ == nullptr) return false;

      const int screen = DefaultScreen(x_dpy_);
      const Window root = RootWindow(x_dpy_, screen);
      XWindowAttributes attrs {};
      if (!XGetWindowAttributes(x_dpy_, root, &attrs) || attrs.width < 2 || attrs.height < 2) return false;
      ensure_damage(root);

      StreamViewport mon {};
      if (!resolve_x11_monitor(x_dpy_, display_index, mon)) {
        mon.x = 0;
        mon.y = 0;
        mon.width = attrs.width;
        mon.height = attrs.height;
      }
      const int mon_x = std::clamp(mon.x, 0, std::max(0, attrs.width - 2));
      const int mon_y = std::clamp(mon.y, 0, std::max(0, attrs.height - 2));
      const uint32_t w = static_cast<uint32_t>(std::max(0, std::min(mon.width, attrs.width - mon_x))) & ~1U;
      const uint32_t h = static_cast<uint32_t>(std::max(0, std::min(mon.height, attrs.height - mon_y))) & ~1U;
      if (w < 2U || h < 2U) return false;

      viewport.x = mon_x;
      viewport.y = mon_y;
      viewport.width = static_cast<int>(w);
      viewport.height = static_cast<int>(h);

      const bool resized = !have_frame_ || w != out_frame.width || h != out_frame.height ||
                           mon_x != last_mon_x_ || mon_y != last_mon_y_;

      bool saw_damage = false;
      while (XPending(x_dpy_) > 0) {
        XEvent ev {};
        XNextEvent(x_dpy_, &ev);
        if (damage_supported_ && ev.type == damage_event_base_ + XDamageNotify) {
          saw_damage = true;
        }
      }

      const DesktopRect full_rect {0U, 0U, w, h};
      if (resized) {
        if (damage_ != None) XDamageSubtract(x_dpy_, damage_, None, None);
        pending_regions_.clear();
        pending_regions_.add(full_rect);
        pending_bounds_ = full_rect;
        pending_change_ = true;
      } else if (damage_ != None && saw_damage) {
        XserverRegion parts = XFixesCreateRegion(x_dpy_, nullptr, 0);
        XDamageSubtract(x_dpy_, damage_, None, parts);
        int nrects = 0;
        XRectangle *rects = XFixesFetchRegion(x_dpy_, parts, &nrects);
        if (rects && nrects > 0) {
          for (int i = 0; i < nrects; ++i) {
            const int x0 = std::max(mon_x, static_cast<int>(rects[i].x));
            const int y0 = std::max(mon_y, static_cast<int>(rects[i].y));
            const int x1 = std::min(mon_x + static_cast<int>(w), static_cast<int>(rects[i].x) + static_cast<int>(rects[i].width));
            const int y1 = std::min(mon_y + static_cast<int>(h), static_cast<int>(rects[i].y) + static_cast<int>(rects[i].height));
            if (x0 < x1 && y0 < y1) {
              const DesktopRect local {
                static_cast<uint32_t>(x0 - mon_x), static_cast<uint32_t>(y0 - mon_y),
                static_cast<uint32_t>(x1 - mon_x), static_cast<uint32_t>(y1 - mon_y)
              };
              pending_regions_.add(local);
              pending_bounds_.include(local);
              pending_change_ = true;
            }
          }
        }
        if (rects) XFree(rects);
        XFixesDestroyRegion(x_dpy_, parts);
      }

      XFixesCursorImage *cursor = (composite_cursor && fixes_supported_) ? XFixesGetCursorImage(x_dpy_) : nullptr;
      DesktopRect cur_rect {};
      if (cursor && cursor->width > 0 && cursor->height > 0) {
        const int cx0 = std::max(0, static_cast<int>(cursor->x) - mon_x - static_cast<int>(cursor->xhot));
        const int cy0 = std::max(0, static_cast<int>(cursor->y) - mon_y - static_cast<int>(cursor->yhot));
        const int cx1 = std::min(static_cast<int>(w),
                                 static_cast<int>(cursor->x) - mon_x - static_cast<int>(cursor->xhot) + static_cast<int>(cursor->width));
        const int cy1 = std::min(static_cast<int>(h),
                                 static_cast<int>(cursor->y) - mon_y - static_cast<int>(cursor->yhot) + static_cast<int>(cursor->height));
        if (cx0 < cx1 && cy0 < cy1) {
          cur_rect = {static_cast<uint32_t>(cx0), static_cast<uint32_t>(cy0),
                      static_cast<uint32_t>(cx1), static_cast<uint32_t>(cy1)};
        }
      }
      const bool cursor_changed =
        (composite_cursor != last_composite_cursor_) ||
        (composite_cursor && ((cursor != nullptr) != had_cursor_ ||
          (cursor && (cursor->x != last_cursor_x_ || cursor->y != last_cursor_y_ ||
                      cursor->cursor_serial != last_cursor_serial_))));
      if (cursor_changed) {
        const DesktopRect prev_clipped = last_cursor_rect_.intersection(full_rect);
        if (!prev_clipped.empty()) {
          pending_regions_.add(prev_clipped);
          pending_bounds_.include(prev_clipped);
        }
        if (!cur_rect.empty()) {
          pending_regions_.add(cur_rect);
          pending_bounds_.include(cur_rect);
        }
        if (pending_bounds_.empty()) {
          pending_regions_.add(full_rect);
          pending_bounds_ = full_rect;
        }
        pending_change_ = true;
      }

      if (damage_ != None && !resized && !pending_change_) {
        if (cursor) XFree(cursor);
        out_frame.source_changed = false;
        out_frame.regions.clear();
        out_frame.changed_bounds = {};
        out_frame.changed_permille = 0;
        out_frame.is_duplicate_idle = true;
        out_frame.backend_name = backend_label;
        XFlush(x_dpy_);
        wake_.set_ready(XQLength(x_dpy_) > 0);
        return true;
      }

      XImage *img = nullptr;
      bool used_shm = false;
      if (ensure_shm(attrs.visual, static_cast<unsigned int>(attrs.depth), w, h)) {
        ErrorTrap trap(x_dpy_);
        if (XShmGetImage(x_dpy_, root, shm_image_, mon_x, mon_y, AllPlanes) != 0 && !trap.check()) {
          img = shm_image_;
          used_shm = true;
        } else {
          destroy_shm();
        }
      }
      if (img == nullptr) {
        ErrorTrap trap(x_dpy_);
        img = XGetImage(x_dpy_, root, mon_x, mon_y, w, h, AllPlanes, ZPixmap);
        if (trap.check() && img) {
          XDestroyImage(img);
          img = nullptr;
        }
      }
      if (img == nullptr) {
        if (cursor) XFree(cursor);
        return false;
      }

      out_frame.source_changed = resized;
      out_frame.width = w;
      out_frame.height = h;
      out_frame.stride_bytes = w * 4U;
      out_frame.backend_name = backend_label = used_shm ? "x11-shm" : "x11-root";
      out_frame.bgra_pixels.resize(static_cast<std::size_t>(w) * h * 4U);

      if (damage_ != None) {
        if (!resized && img->bits_per_pixel == 32 && img->data != nullptr &&
            pending_regions_.complete && pending_regions_.count > 0) {
          for (uint32_t i = 0; i < pending_regions_.count; ++i) {
            copy_rect_32(img, out_frame.bgra_pixels.data(), out_frame.stride_bytes, pending_regions_.rects[i]);
          }
          if (last_composite_cursor_ && !last_cursor_rect_.empty()) {
            copy_rect_32(img, out_frame.bgra_pixels.data(), out_frame.stride_bytes,
                         last_cursor_rect_.intersection(full_rect));
          }
          if (composite_cursor && !cur_rect.empty()) {
            copy_rect_32(img, out_frame.bgra_pixels.data(), out_frame.stride_bytes, cur_rect);
          }
        } else if (img->bits_per_pixel == 32 && img->data != nullptr) {
          copy_rect_32(img, out_frame.bgra_pixels.data(), out_frame.stride_bytes, full_rect);
        } else {
          for (uint32_t y = 0; y < h; ++y) {
            uint8_t *dst = out_frame.bgra_pixels.data() + static_cast<std::size_t>(y) * out_frame.stride_bytes;
            for (uint32_t x = 0; x < w; ++x) {
              const unsigned long px = XGetPixel(img, static_cast<int>(x), static_cast<int>(y));
              dst[x * 4U + 0U] = static_cast<uint8_t>(px & 0xFFUL);
              dst[x * 4U + 1U] = static_cast<uint8_t>((px >> 8U) & 0xFFUL);
              dst[x * 4U + 2U] = static_cast<uint8_t>((px >> 16U) & 0xFFUL);
              dst[x * 4U + 3U] = 0xFFU;
            }
          }
        }
      } else {
        bool changed = resized || pending_change_;
        if (img->bits_per_pixel == 32 && img->data != nullptr) {
          uint32_t min_y = h, max_y = 0;
          for (uint32_t y = 0; y < h; ++y) {
            auto *row = out_frame.bgra_pixels.data() + static_cast<std::size_t>(y) * out_frame.stride_bytes;
            const auto *incoming = img->data + static_cast<std::size_t>(y) * static_cast<std::size_t>(img->bytes_per_line);
            if (resized || std::memcmp(row, incoming, out_frame.stride_bytes) != 0) {
              std::memcpy(row, incoming, out_frame.stride_bytes);
              changed = true;
              min_y = std::min(min_y, y);
              max_y = std::max(max_y, y + 1U);
            }
          }
          if (min_y < max_y) {
            const DesktopRect band {0U, min_y, w, max_y};
            pending_regions_.add(band);
            pending_bounds_.include(band);
          }
        } else {
          changed = true;
          pending_regions_.clear();
          pending_regions_.add(full_rect);
          pending_bounds_ = full_rect;
          for (uint32_t y = 0; y < h; ++y) {
            uint8_t *dst = out_frame.bgra_pixels.data() + static_cast<std::size_t>(y) * out_frame.stride_bytes;
            for (uint32_t x = 0; x < w; ++x) {
              const unsigned long px = XGetPixel(img, static_cast<int>(x), static_cast<int>(y));
              dst[x * 4U + 0U] = static_cast<uint8_t>(px & 0xFFUL);
              dst[x * 4U + 1U] = static_cast<uint8_t>((px >> 8U) & 0xFFUL);
              dst[x * 4U + 2U] = static_cast<uint8_t>((px >> 16U) & 0xFFUL);
              dst[x * 4U + 3U] = 0xFFU;
            }
          }
        }
        pending_change_ = changed;
      }

      if (composite_cursor && cursor) {
        for (int j = 0; j < cursor->height; ++j) {
          for (int i = 0; i < cursor->width; ++i) {
            const int x = static_cast<int>(cursor->x) - mon_x - static_cast<int>(cursor->xhot) + i;
            const int y = static_cast<int>(cursor->y) - mon_y - static_cast<int>(cursor->yhot) + j;
            if (x < 0 || y < 0 || x >= static_cast<int>(w) || y >= static_cast<int>(h)) continue;
            const uint32_t pixel = static_cast<uint32_t>(cursor->pixels[j * cursor->width + i]);
            auto *dst = out_frame.bgra_pixels.data() +
                        static_cast<std::size_t>(y) * out_frame.stride_bytes + static_cast<std::size_t>(x) * 4U;
            for (int k = 0; k < 3; ++k) {
              const auto color = ((pixel >> (k * 8)) & 255u) + dst[k] * (255u - (pixel >> 24)) / 255u;
              dst[k] = static_cast<uint8_t>(std::min(255u, color));
            }
          }
        }
        last_composite_cursor_ = true;
        had_cursor_ = true;
        last_cursor_x_ = cursor->x;
        last_cursor_y_ = cursor->y;
        last_cursor_serial_ = cursor->cursor_serial;
        last_cursor_rect_ = cur_rect;
      } else {
        last_composite_cursor_ = composite_cursor;
        had_cursor_ = false;
        last_cursor_rect_ = {};
      }
      if (cursor) XFree(cursor);
      if (!used_shm) XDestroyImage(img);

      have_frame_ = true;
      last_mon_x_ = mon_x;
      last_mon_y_ = mon_y;
      out_frame.regions = pending_regions_;
      out_frame.changed_bounds = pending_bounds_;
      if (pending_change_) {
        const uint64_t total = static_cast<uint64_t>(w) * h;
        const uint64_t area = pending_regions_.complete ? pending_regions_.area() : pending_bounds_.area();
        out_frame.changed_permille = area == 0U
          ? 1U
          : static_cast<uint32_t>(std::clamp<uint64_t>((area * 1000ULL + total - 1ULL) / total, 1ULL, 1000ULL));
      } else {
        out_frame.changed_permille = 0U;
      }
      out_frame.is_duplicate_idle = !pending_change_;
      XFlush(x_dpy_);
      wake_.set_ready(pending_change_ || XQLength(x_dpy_) > 0);
      return true;
    }
  };

}  // namespace vibe::host_daemon
#endif
