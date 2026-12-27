#include "host_cursor.h"

#include "host_cursor_bitmap.h"
#include "src/vibe_quic/vibe_quic_ffi.h"
#if defined(_WIN32)
  #include "host_win_session.h"
  #include "src/platform/windows/winlogon_broker_client.h"

  #include <atomic>
  #include <future>
  #include <mutex>
  #include <thread>
  #include <vector>
  #include <windows.h>
#elif defined(VIBE_HAS_X11)
  #include <array>
  #include <chrono>
  #include <cstdint>
  #include <vector>
  #include <X11/extensions/Xfixes.h>
  #include <X11/Xlib.h>
#endif

#if !defined(__APPLE__)  // AppKit implementation in host_cursor_macos.mm
namespace vibe::host_daemon {
  #if defined(_WIN32)
  namespace {
    constexpr UINT refresh_cursor = WM_APP + 52;
    constexpr UINT bind_cursor = WM_APP + 53;
    constexpr UINT injected_cursor = WM_APP + 54;
    using Meta = std::array<int32_t, 11>;

    // Coalesce raw mouse wakes and accessibility changes. Never consume or
    // record the raw input payload, clicks or keyboard input.
    thread_local bool pending = false;

    void CALLBACK changed(HWINEVENTHOOK, DWORD, HWND, LONG object, LONG, DWORD, DWORD) {
      if (object == static_cast<LONG>(OBJID_CURSOR) && !pending) {
        pending = PostThreadMessageW(GetCurrentThreadId(), refresh_cursor, 0, 0) != 0;
      }
    }

    int standard_cursor(HCURSOR cursor) {
      static const std::array<HCURSOR, 9> known {{LoadCursorW(nullptr, MAKEINTRESOURCEW(32512)), LoadCursorW(nullptr, MAKEINTRESOURCEW(32513)), LoadCursorW(nullptr, MAKEINTRESOURCEW(32649)), LoadCursorW(nullptr, MAKEINTRESOURCEW(32515)), LoadCursorW(nullptr, MAKEINTRESOURCEW(32644)), LoadCursorW(nullptr, MAKEINTRESOURCEW(32645)), LoadCursorW(nullptr, MAKEINTRESOURCEW(32642)), LoadCursorW(nullptr, MAKEINTRESOURCEW(32643)), LoadCursorW(nullptr, MAKEINTRESOURCEW(32514))}};
      for (size_t i = 0; i < known.size(); ++i) {
        if (cursor == known[i]) {
          return static_cast<int>(i + 1);
        }
      }
      return 11;
    }

  }  // namespace

  struct HostCursor::Impl {
    struct Target {
      uint64_t server = 0, session = 0;
      StreamViewport viewport {};
    };

    std::mutex lock;
    Target target {};
    std::thread thread;
    DWORD id = 0;
    Meta last {};
    HCURSOR shape = nullptr;
    unsigned dpi = 0;
    ULONGLONG next_dpi_check = 0;
    std::atomic<ULONGLONG> sampled_at {0};
    std::atomic<bool> input_queued {false};
    std::vector<uint8_t> rgba;

    Impl() {
      std::promise<DWORD> ready;
      auto result = ready.get_future();
      thread = std::thread([this, ready = std::move(ready)]() mutable {
        MSG msg {};
        PeekMessageW(&msg, nullptr, 0, 0, PM_NOREMOVE);
        HWND wake = CreateWindowExW(0, L"STATIC", L"", 0, 0, 0, 0, 0, HWND_MESSAGE, nullptr, GetModuleHandleW(nullptr), nullptr);
        bool raw = false;
        const auto mouse_wakes = [&](bool on) {
          if (!wake || raw == on) {
            return;
          }
          RAWINPUTDEVICE device {1, 2, static_cast<DWORD>(on ? RIDEV_INPUTSINK : RIDEV_REMOVE), on ? wake : nullptr};
          if (RegisterRawInputDevices(&device, 1, sizeof(device))) {
            raw = on;
          }
        };
        ready.set_value(GetCurrentThreadId());
        Target current {};
        HWINEVENTHOOK hook = nullptr;
        while (GetMessageW(&msg, nullptr, 0, 0) > 0) {
          if (msg.message == bind_cursor) {
            {
              std::lock_guard guard(lock);
              current = target;
            }
            mouse_wakes(current.session != 0);
            if (current.session && !hook) {
              hook = SetWinEventHook(EVENT_OBJECT_SHOW, EVENT_OBJECT_NAMECHANGE, nullptr, changed, 0, 0, WINEVENT_OUTOFCONTEXT);
            }
            if (!current.session && hook) {
              UnhookWinEvent(hook);
              hook = nullptr;
            }
            shape = nullptr;
            next_dpi_check = 0;
            last = {};
          } else if (msg.message == WM_INPUT && msg.hwnd == wake) {
            DispatchMessageW(&msg);
            if (current.session && !pending) {
              pending = PostThreadMessageW(GetCurrentThreadId(), refresh_cursor, 0, 0) != 0;
            }
            continue;
          } else if (msg.message == injected_cursor) {
            input_queued.store(false, std::memory_order_release);
          } else if (msg.message == refresh_cursor) {
            pending = false;
          } else {
            DispatchMessageW(&msg);
            continue;
          }
          if (current.session && current.viewport.content_w > 0) {
            sample(current);
          }
        }
        mouse_wakes(false);
        if (wake) {
          DestroyWindow(wake);
        }
        if (hook) {
          UnhookWinEvent(hook);
        }
      });
      id = result.get();
    }

    ~Impl() {
      PostThreadMessageW(id, WM_QUIT, 0, 0);
      thread.join();
    }

    void sample(const Target &t) {
      sampled_at.store(GetTickCount64(), std::memory_order_relaxed);
      CURSORINFO c {};
      c.cbSize = sizeof(c);
      Meta next {};
      rgba.clear();
      POINT pos {};
      bool valid = false;
      bool from_winlogon_broker = false;
      if (!win_session::is_current_session_wts_active() &&
          platf::winlogon_broker::WinlogonBrokerClient::instance().latest_winlogon_cursor_pos(pos)) {
        from_winlogon_broker = true;
      } else if (GetPhysicalCursorPos(&pos)) {
        valid = GetCursorInfo(&c) != FALSE;
      } else if (platf::winlogon_broker::WinlogonBrokerClient::instance().latest_winlogon_cursor_pos(pos)) {
        from_winlogon_broker = true;
      } else {
        return;
      }
      // An unreadable or transiently null HCURSOR is not a hide instruction.
      const bool hidden = !from_winlogon_broker && valid &&
                          ((c.flags & CURSOR_SHOWING) == 0 || (c.flags & CURSOR_SUPPRESSED));
      if (!hidden && project_cursor(t.viewport, pos.x, pos.y, next[9], next[10])) {
        if (!valid || !c.hCursor) {
          c.hCursor = shape ? shape : LoadCursorW(nullptr, MAKEINTRESOURCEW(32512));
        }
        auto now = GetTickCount64();
        if (now >= next_dpi_check) {
          unsigned current = cursor_dpi(pos);
          if (dpi != current) {
            shape = nullptr;
          }
          dpi = current;
          next_dpi_check = now + 400;
        }
        if (shape == c.hCursor && last[2]) {
          std::copy_n(last.begin(), 9, next.begin());
        } else {
          next[1] = standard_cursor(c.hCursor);
          next[2] = 1;
          // Confirm stock images before requesting a controller-side vector.
          // The shared handle is only a fallback when pixel extraction fails.
          if (!custom_cursor(c.hCursor, next, rgba, dpi, CursorTarget::Overlay)) {
            rgba.clear();
            std::fill(next.begin() + 3, next.begin() + 9, 0);
            if (next[1] == 11) {
              next[1] = 1;
            }
          }
        }
      } else {
        next[1] = 10;
        c.hCursor = nullptr;
      }
      if (next == last) {
        return;
      }
      if (vibe_server_cursor_event(t.server, t.session, next.data(), rgba.data(), rgba.size()) == 0) {
        shape = c.hCursor;
        last = next;
      }
    }
  };
  #elif defined(VIBE_HAS_X11)
  struct HostCursor::Impl {
    Display *display = nullptr;
    uint64_t attached = 0;
    unsigned long serial = 0;
    std::array<int32_t, 11> last {};
    std::vector<uint8_t> pixels;
    std::chrono::steady_clock::time_point due {};

    ~Impl() {
      if (display) {
        XCloseDisplay(display);
      }
    }

    void sample(uint64_t handle, uint64_t session, const StreamViewport &v) {
      if (!session || !handle) {
        attached = 0;
        return;
      }
      const auto now = std::chrono::steady_clock::now();
      if (attached == session && now < due) {
        return;
      }
      if (session != attached) {
        attached = session;
        last = {};
        serial = 0;
      }
      due = now + std::chrono::milliseconds(12);
      if (!display) {
        display = XOpenDisplay(nullptr);
        int first, error;
        if (!display || !XFixesQueryExtension(display, &first, &error)) {
          if (display) {
            XCloseDisplay(display);
          }
          display = nullptr;
          due = now + std::chrono::seconds(3);
          return;
        }
      }
      auto *shape = XFixesGetCursorImage(display);
      if (!shape) {
        return;
      }
      std::array<int32_t, 11> info {};
      info[1] = 10;
      pixels.clear();
      if (project_cursor(v, shape->x, shape->y, info[9], info[10])) {
        info[1] = 1;
        info[2] = 1;
        if (last[2] && serial == shape->cursor_serial) {
          std::copy_n(last.begin(), 9, info.begin());
        } else if (shape->width && shape->height && shape->width <= 128 && shape->height <= 128) {
          info[1] = 11;
          info[3] = shape->xhot;
          info[4] = shape->yhot;
          info[5] = shape->width;
          info[6] = shape->height;
          info[7] = int32_t(shape->cursor_serial);
          pixels.reserve(size_t(shape->width) * shape->height * 4);
          bool visible = false;
          for (size_t i = 0; i < size_t(shape->width) * shape->height; ++i) {
            const uint32_t argb = uint32_t(shape->pixels[i]);
            const auto a = argb >> 24;
            visible |= a != 0;
            for (int shift : {16, 8, 0}) {
              pixels.push_back(uint8_t(a ? std::min(255u, ((argb >> shift) & 255u) * 255u / a) : 0));
            }
            pixels.push_back(static_cast<uint8_t>(a));
          }
          if (!visible) {
            info = {};
            info[1] = 10;
            pixels.clear();
          }
        }
      }
      auto id = shape->cursor_serial;
      XFree(shape);
      if (info != last && vibe_server_cursor_event(handle, session, info.data(), pixels.data(), pixels.size()) == 0) {
        last = info;
        serial = id;
      }
    }
  };
  #else
  struct HostCursor::Impl {};
  #endif

  HostCursor::HostCursor():
      impl_(std::make_unique<Impl>()) {}

  HostCursor::~HostCursor() = default;

  void HostCursor::attach(uint64_t handle, uint64_t session, const StreamViewport &v, bool input_changed) {
  #if defined(_WIN32)
    std::lock_guard guard(impl_->lock);
    auto &t = impl_->target;
    if (t.server == handle && t.session == session && t.viewport == v) {
      // SendInput is not a physical HID source. Sample after an injected
      // change too, and catch a late WM_SETCURSOR even if the app missed
      // the accessibility event. Unchanged samples send no cursor packet.
      if (!session || v.content_w <= 0) {
        return;
      }
      const auto last = impl_->sampled_at.load(std::memory_order_relaxed);
      if ((input_changed || GetTickCount64() - last >= 120) &&
          !impl_->input_queued.exchange(true, std::memory_order_acq_rel) &&
          !PostThreadMessageW(impl_->id, injected_cursor, 0, 0)) {
        impl_->input_queued.store(false, std::memory_order_release);
      }
      return;
    }
    t = {handle, session, v};
    PostThreadMessageW(impl_->id, bind_cursor, 0, 0);
  #elif defined(VIBE_HAS_X11)
    (void) input_changed;
    impl_->sample(handle, session, v);
  #else
    (void) handle;
    (void) session;
    (void) v;
    (void) input_changed;
  #endif
  }
}  // namespace vibe::host_daemon
#endif
