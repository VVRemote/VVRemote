// All Win32 handles and event callbacks belong to the curtain's message thread.
#pragma once

#include <atomic>
#include <windows.h>
#include <wtsapi32.h>

namespace platf::privacy_curtain {
  class CurtainOverlay {
  public:
    static constexpr UINT kApply = WM_APP + 1;

    CurtainOverlay(const std::atomic<bool> &requested, std::atomic<bool> &visible, const std::atomic<bool> &locked) noexcept:
        requested_(requested),
        visible_(visible),
        locked_(locked) {}

    template<class Dismiss>
    void run(Dismiss dismiss) noexcept {
      WNDCLASSEXW wc {sizeof(wc)};
      wc.lpfnWndProc = window_proc;
      wc.hInstance = GetModuleHandleW(nullptr);
      wc.hbrBackground = static_cast<HBRUSH>(GetStockObject(BLACK_BRUSH));
      wc.lpszClassName = kClass;
      if (!RegisterClassExW(&wc) && GetLastError() != ERROR_CLASS_ALREADY_EXISTS) {
        return;
      }

      current_ = this;
      MSG msg {};
      while (GetMessageW(&msg, nullptr, 0, 0) > 0) {
        if (!msg.hwnd && msg.message == WM_HOTKEY && msg.wParam == kHotkey && registered_) {
          hide();
          dismiss();
        } else if (!msg.hwnd && msg.message == kApply) {
          // Commands can arrive late, particularly after a hotkey or a wake.
          apply();
        } else if (!msg.hwnd && msg.message == WM_TIMER && timer_ && msg.wParam == timer_) {
          apply();
        } else {
          TranslateMessage(&msg);
          DispatchMessageW(&msg);
        }
      }
      destroy();
      current_ = nullptr;
    }

  private:
    static constexpr wchar_t kClass[] = L"VibepolloPrivacyCurtainV1";
    static constexpr int kHotkey = 0x5650;
    static constexpr UINT kRefresh = WM_APP + 2;
    static constexpr UINT kRaise = SWP_NOACTIVATE | SWP_NOOWNERZORDER;
    static inline thread_local CurtainOverlay *current_ = nullptr;

    const std::atomic<bool> &requested_;
    std::atomic<bool> &visible_;
    const std::atomic<bool> &locked_;
    HWND hwnd_ = nullptr;
    UINT_PTR timer_ = 0;
    bool registered_ = false;
    bool sessions_ = false;
    bool watching_ = false;
    bool ending_ = false;
    bool queued_ = false;
    bool revalidate_ = false;
    HWINEVENTHOOK hooks_[5] {};

    void schedule(bool revalidate) noexcept {
      if (!hwnd_ || ending_) {
        return;
      }
      revalidate_ |= revalidate;
      if (!queued_) {
        queued_ = PostMessageW(hwnd_, kRefresh, 0, 0) != FALSE;
      }
    }

    static void CALLBACK changed(HWINEVENTHOOK, DWORD event, HWND window, LONG object, LONG child, DWORD, DWORD) noexcept {
      auto *self = current_;
      if (!self || !self->hwnd_ || window == self->hwnd_ || self->queued_) {
        return;
      }
      // IME events can refer to the text input control, and REORDER to its parent.
      if (event == EVENT_OBJECT_SHOW && (object != OBJID_WINDOW || child != CHILDID_SELF)) {
        return;
      }
      self->schedule(false);
    }

    void watch() noexcept {
      if (watching_) {
        return;
      }
      watching_ = true;
      // Include notifications from other threads of this process (file transfers).
      constexpr DWORD events[] = {EVENT_SYSTEM_FOREGROUND, EVENT_OBJECT_SHOW, EVENT_OBJECT_REORDER, EVENT_OBJECT_UNCLOAKED, EVENT_OBJECT_IME_SHOW};
      for (int i = 0; i < 5; ++i) {
        hooks_[i] = SetWinEventHook(events[i], events[i] == EVENT_OBJECT_IME_SHOW ? EVENT_OBJECT_IME_CHANGE : events[i], nullptr, changed, 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNTHREAD);
      }
      sessions_ = WTSRegisterSessionNotification(hwnd_, NOTIFY_FOR_THIS_SESSION) != FALSE;
    }

    void unwatch() noexcept {
      for (auto &hook : hooks_) {
        if (hook) {
          UnhookWinEvent(hook);
        }
        hook = nullptr;
      }
      if (sessions_) {
        WTSUnRegisterSessionNotification(hwnd_);
      }
      sessions_ = watching_ = false;
      queued_ = revalidate_ = false;
    }

    static LRESULT CALLBACK window_proc(HWND window, UINT msg, WPARAM wp, LPARAM lp) noexcept {
      auto *self = current_;
      if (!self || window != self->hwnd_) {
        return DefWindowProcW(window, msg, wp, lp);
      }
      switch (msg) {
        case kRefresh:
          self->queued_ = false;
          if (self->revalidate_) {
            self->revalidate_ = false;
            self->apply();
          } else if (self->requested_.load(std::memory_order_acquire) && !self->ending_) {
            self->restore_order();
          }
          return 0;
        case WM_DISPLAYCHANGE:
        case WM_DPICHANGED:
        case WM_DWMCOMPOSITIONCHANGED:
          self->schedule(true);
          return 0;
        case WM_POWERBROADCAST:
          if (wp == PBT_APMRESUMEAUTOMATIC || wp == PBT_APMRESUMESUSPEND) {
            self->schedule(true);
          }
          return TRUE;
        case WM_WTSSESSION_CHANGE:
          if (wp == WTS_SESSION_LOGOFF) {
            self->end_session();
          } else if (wp == WTS_SESSION_LOCK || wp == WTS_CONSOLE_DISCONNECT || wp == WTS_REMOTE_DISCONNECT) {
            self->visible_.store(false, std::memory_order_release);
          } else if (wp == WTS_SESSION_UNLOCK || wp == WTS_CONSOLE_CONNECT || wp == WTS_REMOTE_CONNECT) {
            self->schedule(true);
          }
          return 0;
        case WM_ENDSESSION:
          if (wp) {
            self->end_session();
          }
          return 0;
        case WM_CLOSE:
          // Only an explicit local override or a session transition can dismiss the curtain.
          return 0;
        case WM_NCDESTROY:
          RemovePropW(window, L"VVRemote.CurtainMode");
          self->unwatch();
          self->hwnd_ = nullptr;
          self->visible_.store(false, std::memory_order_release);
          break;
      }
      return DefWindowProcW(window, msg, wp, lp);
    }

    void end_session() noexcept {
      ending_ = true;
      destroy();
    }

    void destroy() noexcept {
      hide();
      if (hwnd_) {
        DestroyWindow(hwnd_);
      }
    }

    void hide() noexcept {
      if (timer_) {
        KillTimer(nullptr, timer_);
      }
      timer_ = 0;
      if (hwnd_) {
        // Keep the same hidden HWND until the session ends. A rapid off/on
        // must not strand a queued WM_ENDSESSION on a discarded window.
        if (IsWindowVisible(hwnd_)) {
          ShowWindow(hwnd_, SW_HIDE);
        }
        if (watching_) {
          unwatch();
        }
      }
      if (registered_) {
        UnregisterHotKey(nullptr, kHotkey);
      }
      registered_ = false;
      visible_.store(false, std::memory_order_release);
    }

    void restore_order() noexcept {
      if (!IsWindowVisible(hwnd_)) {
        return;
      }
      bool covered = !(GetWindowLongPtrW(hwnd_, GWL_EXSTYLE) & WS_EX_TOPMOST);
      // Skip hidden system windows. Never activate, hide or edit another window.
      auto w = GetWindow(hwnd_, GW_HWNDPREV);
      // Bound traversal even if unrelated windows are being reordered concurrently.
      for (int i = 0; w && w != hwnd_ && !covered && i < 128; ++i, w = GetWindow(w, GW_HWNDPREV)) {
        if (IsWindowVisible(w) && (GetWindowLongPtrW(w, GWL_EXSTYLE) & WS_EX_TOPMOST)) {
          wchar_t cls[64] {};
          // The two verified curtains overlap briefly while the host restarts.
          covered = !GetClassNameW(w, cls, 64) || lstrcmpW(cls, kClass) != 0 || !GetPropW(w, L"VVRemote.CurtainMode");
        }
      }
      if (covered) {
        SetWindowPos(hwnd_, HWND_TOPMOST, 0, 0, 0, 0, kRaise | SWP_NOMOVE | SWP_NOSIZE);
      }
    }

    void apply() noexcept {
      if (!requested_.load(std::memory_order_acquire) || ending_) {
        hide();
        return;
      }
      if (!registered_) {
        registered_ = RegisterHotKey(nullptr, kHotkey, kEmergencyHotkeyModifiers | kEmergencyHotkeyModNoRepeat, kEmergencyHotkeyVkP) != FALSE;
      }
      // Even when capture exclusion isn't supported, allow a local escape from an exclusive display.
      if (!query_nt_wda_exclude_from_capture_supported()) {
        return;
      }
      // A missed WinEvent or a sleeping DWM must recover without polling the encoder.
      if (!timer_) {
        timer_ = SetTimer(nullptr, 0, 1000, nullptr);
      }
      if (!hwnd_) {
        hwnd_ = CreateWindowExW(
          WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
          kClass,
          L"",
          WS_POPUP,
          0,
          0,
          0,
          0,
          nullptr,
          nullptr,
          GetModuleHandleW(nullptr),
          nullptr
        );
        if (!hwnd_) {
          return;
        }
        if (!SetLayeredWindowAttributes(hwnd_, 0, 255, LWA_ALPHA)) {
          DestroyWindow(hwnd_);
          return;
        }
      }
      SetPropW(hwnd_, L"VVRemote.CurtainMode", reinterpret_cast<HANDLE>(static_cast<UINT_PTR>(locked_.load() ? 2 : 1)));
      watch();
      DWORD affinity = 0;
      if (!GetWindowDisplayAffinity(hwnd_, &affinity) || affinity != kWdaExcludeFromCapture) {
        // Never let a black monitor-only window enter the stream during recovery.
        ShowWindow(hwnd_, SW_HIDE);
        visible_.store(false, std::memory_order_release);
        if (!SetWindowDisplayAffinity(hwnd_, kWdaExcludeFromCapture) ||
            !GetWindowDisplayAffinity(hwnd_, &affinity) || affinity != kWdaExcludeFromCapture) {
          return;
        }
      }
      const int x = GetSystemMetrics(SM_XVIRTUALSCREEN), y = GetSystemMetrics(SM_YVIRTUALSCREEN);
      const int w = GetSystemMetrics(SM_CXVIRTUALSCREEN), h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
      RECT rc {};
      if (!requested_.load(std::memory_order_acquire) || ending_) {
        return;
      }
      if (w < 1 || h < 1) {
        visible_.store(false, std::memory_order_release);
        return;
      }
      if (!IsWindowVisible(hwnd_) || !GetWindowRect(hwnd_, &rc) ||
          rc.left != x || rc.top != y || rc.right != x + w || rc.bottom != y + h) {
        const bool shown = SetWindowPos(hwnd_, HWND_TOPMOST, x, y, w, h, kRaise | SWP_SHOWWINDOW) &&
                           IsWindowVisible(hwnd_);
        visible_.store(shown, std::memory_order_release);
      } else {
        restore_order();
        visible_.store(true, std::memory_order_release);
      }
    }
  };
}  // namespace platf::privacy_curtain
