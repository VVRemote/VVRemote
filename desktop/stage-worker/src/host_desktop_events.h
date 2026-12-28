#pragma once

#if defined(_WIN32)
  #include <windows.h>
  #include <wtsapi32.h>

  #include <atomic>

namespace vibe::host_daemon::win_session {
  // WM_POWERBROADCAST and WM_ENDSESSION require a top-level window. Use the
  // existing agent stop watcher; the clipboard's HWND_MESSAGE cannot receive them.
  class DesktopEvents {
  public:
    DesktopEvents(std::atomic<bool> &stop, std::atomic<bool> &refresh) noexcept:
        stop_(stop),
        refresh_(refresh) {
      WNDCLASSW wc {};
      wc.lpfnWndProc = on_message;
      wc.hInstance = GetModuleHandleW(nullptr);
      wc.lpszClassName = L"VVRemoteHostDesktopEvents";
      if (!RegisterClassW(&wc) && GetLastError() != ERROR_CLASS_ALREADY_EXISTS) {
        return;
      }
      window_ = CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, wc.lpszClassName, L"", WS_POPUP, 0, 0, 0, 0, nullptr, nullptr, wc.hInstance, this);
      if (window_) {
        subscribed_ = WTSRegisterSessionNotification(window_, NOTIFY_FOR_THIS_SESSION) != FALSE;
      }
    }

    ~DesktopEvents() {
      if (subscribed_) {
        WTSUnRegisterSessionNotification(window_);
      }
      if (window_) {
        DestroyWindow(window_);
      }
    }

    DesktopEvents(const DesktopEvents &) = delete;
    DesktopEvents &operator=(const DesktopEvents &) = delete;

    void dispatch() const noexcept {
      MSG msg {};
      while (PeekMessageW(&msg, nullptr, 0, 0, PM_REMOVE)) {
        DispatchMessageW(&msg);
      }
    }

  private:
    static LRESULT CALLBACK on_message(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) noexcept {
      if (msg == WM_NCCREATE) {
        auto *args = reinterpret_cast<CREATESTRUCTW *>(lp);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(args->lpCreateParams));
      }
      auto *self = reinterpret_cast<DesktopEvents *>(GetWindowLongPtrW(hwnd, GWLP_USERDATA));
      if (self) {
        if (msg == WM_QUERYENDSESSION) {
          return TRUE;
        }
        if ((msg == WM_ENDSESSION && wp) ||
            (msg == WM_WTSSESSION_CHANGE && wp == WTS_SESSION_LOGOFF)) {
          self->stop_.store(true, std::memory_order_release);
          return 0;
        }
        if ((msg == WM_POWERBROADCAST && (wp == PBT_APMRESUMEAUTOMATIC || wp == PBT_APMRESUMESUSPEND)) ||
            (msg == WM_WTSSESSION_CHANGE && (wp == WTS_SESSION_UNLOCK ||
                                             wp == WTS_CONSOLE_CONNECT || wp == WTS_REMOTE_CONNECT))) {
          self->refresh_.store(true, std::memory_order_release);
          return TRUE;
        }
        if (msg == WM_CLOSE) {
          return 0;
        }
      }
      return DefWindowProcW(hwnd, msg, wp, lp);
    }

    std::atomic<bool> &stop_;
    std::atomic<bool> &refresh_;
    HWND window_ = nullptr;
    bool subscribed_ = false;
  };
}  // namespace vibe::host_daemon::win_session
#endif
