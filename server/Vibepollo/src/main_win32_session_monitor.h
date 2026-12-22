/**
 * @file src/main_win32_session_monitor.h
 * @brief Windows hidden `WM_ENDSESSION` session monitor window & console close handler extracted
 *        from `src/main.cpp` for high-cohesion shutdown supervision (< 210 lines).
 */
#pragma once

#ifdef _WIN32

  #include <chrono>
  #include <future>
  #include <iostream>
  #include <string_view>
  #include <thread>

  #include <Windows.h>

  #include "logging.h"
  #include "main.h"
  #include "platform/common.h"
  #include "shutdown_phase.h"

namespace main_win32 {

  inline LRESULT CALLBACK SessionMonitorWindowProc(HWND hwnd, UINT uMsg, WPARAM wParam, LPARAM lParam) {
    using namespace std::literals;
    switch (uMsg) {
      case WM_CLOSE:
        DestroyWindow(hwnd);
        return 0;
      case WM_DESTROY:
        PostQuitMessage(0);
        return 0;
      case WM_ENDSESSION:
        {
          if (!wParam) {
            return 0;
          }
          // Trigger async shutdown so the message loop keeps pumping until WM_CLOSE arrives.
          BOOST_LOG(info) << "Received WM_ENDSESSION"sv;
          lifetime::exit_sunshine(0, true);
          return 0;
        }
      default:
        return DefWindowProc(hwnd, uMsg, wParam, lParam);
    }
  }

  inline WINAPI BOOL ConsoleCtrlHandler(DWORD type) {
    if (type == CTRL_CLOSE_EVENT) {
      BOOST_LOG(info) << "Console closed handler called";
      lifetime::exit_sunshine(0, false);
    }
    return FALSE;
  }

  class SessionMonitorController {
  public:
    SessionMonitorController() {
      using namespace std::literals;
      hwnd_future_ = hwnd_promise_.get_future().share();
      thread_id_future_ = thread_id_promise_.get_future().share();
      join_future_ = join_promise_.get_future();

      worker_ = std::thread([this]() {
        platf::set_thread_name("session_monitor");
        join_promise_.set_value_at_thread_exit();

        MSG msg {};
        PeekMessage(&msg, nullptr, 0, 0, PM_NOREMOVE);
        thread_id_promise_.set_value(GetCurrentThreadId());

        WNDCLASSA wnd_class {};
        wnd_class.lpszClassName = "SunshineSessionMonitorClass";
        wnd_class.lpfnWndProc = SessionMonitorWindowProc;
        if (!RegisterClassA(&wnd_class)) {
          hwnd_promise_.set_value(nullptr);
          BOOST_LOG(error) << "Failed to register session monitor window class"sv << std::endl;
          return;
        }

        auto wnd = CreateWindowExA(
          0,
          wnd_class.lpszClassName,
          "Sunshine Session Monitor Window",
          0,
          CW_USEDEFAULT,
          CW_USEDEFAULT,
          CW_USEDEFAULT,
          CW_USEDEFAULT,
          nullptr,
          nullptr,
          nullptr,
          nullptr
        );
        hwnd_promise_.set_value(wnd);

        if (!wnd) {
          BOOST_LOG(error) << "Failed to create session monitor window"sv << std::endl;
          return;
        }

        ShowWindow(wnd, SW_HIDE);
        while (GetMessage(&msg, nullptr, 0, 0) > 0) {
          TranslateMessage(&msg);
          DispatchMessage(&msg);
        }
      });
    }

    SessionMonitorController(const SessionMonitorController &) = delete;
    SessionMonitorController &operator=(const SessionMonitorController &) = delete;

    template<typename ArmDeadlineFn>
    void shutdown(shutdown_phase::tracker_t &phase_tracker, ArmDeadlineFn &&arm_deadline) {
      using namespace std::literals;
      if (!worker_.joinable()) {
        return;
      }

      phase_tracker.set(shutdown_phase::phase_e::session_monitor_window_future);
      arm_deadline();

      auto request_quit = [&](bool force_quit_only) {
        if (!force_quit_only) {
          phase_tracker.set(shutdown_phase::phase_e::session_monitor_window_future);
          if (hwnd_future_.wait_for(1s) == std::future_status::ready) {
            if (HWND hwnd = hwnd_future_.get()) {
              if (PostMessage(hwnd, WM_CLOSE, 0, 0)) {
                return true;
              }
              BOOST_LOG(warning) << "Failed to post WM_CLOSE to session monitor window: "sv << GetLastError();
            } else {
              BOOST_LOG(warning) << "Session monitor window was not created"sv;
            }
          } else {
            BOOST_LOG(warning) << "session_monitor_hwnd_future reached timeout";
          }
        }

        phase_tracker.set(shutdown_phase::phase_e::session_monitor_thread_id_future);
        if (thread_id_future_.wait_for(1s) != std::future_status::ready) {
          BOOST_LOG(warning) << "session_monitor_thread_id_future reached timeout";
          return false;
        }
        const DWORD tid = thread_id_future_.get();
        if (!tid) {
          BOOST_LOG(warning) << "Session monitor thread id was not set"sv;
          return false;
        }
        if (PostThreadMessage(tid, WM_QUIT, 0, 0)) {
          return true;
        }
        BOOST_LOG(warning) << "Failed to post WM_QUIT to session monitor thread: "sv << GetLastError();
        return false;
      };

      request_quit(false);
      phase_tracker.set(shutdown_phase::phase_e::session_monitor_join_wait);
      if (join_future_.wait_for(3s) == std::future_status::ready) {
        phase_tracker.set(shutdown_phase::phase_e::session_monitor_join);
        worker_.join();
        return;
      }

      BOOST_LOG(warning) << "session_monitor_join_thread_future reached timeout";
      request_quit(true);

      phase_tracker.set(shutdown_phase::phase_e::session_monitor_force_quit_wait);
      if (join_future_.wait_for(5s) == std::future_status::ready) {
        phase_tracker.set(shutdown_phase::phase_e::session_monitor_forced_join);
        worker_.join();
      } else {
        BOOST_LOG(error) << "session_monitor_thread still running after forced WM_QUIT; waiting for owned thread exit";
        phase_tracker.set(shutdown_phase::phase_e::session_monitor_forced_join);
        worker_.join();
      }
    }

  private:
    std::promise<HWND> hwnd_promise_;
    std::shared_future<HWND> hwnd_future_;
    std::promise<DWORD> thread_id_promise_;
    std::shared_future<DWORD> thread_id_future_;
    std::promise<void> join_promise_;
    std::future<void> join_future_;
    std::thread worker_;
  };

}  // namespace main_win32

#endif  // _WIN32
