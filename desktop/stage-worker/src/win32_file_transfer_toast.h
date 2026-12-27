/**
 * @file desktop/stage-worker/src/win32_file_transfer_toast.h
 * @brief Non-focus-stealing bottom-left interactive Windows notification card for incoming
 *        VSP/1 file & folder transfers, with live progress bar and clickable
 *        ::vv::ui::open_file() / ::vv::ui::open_folder() actions (`SHOpenFolderAndSelectItems`).
 */
#pragma once

#include "ui_messages.h"
#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <functional>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

#include <nlohmann/json.hpp>

#if defined(_WIN32)
  #ifndef NOMINMAX
    #define NOMINMAX
  #endif
  #include <windows.h>
  #include <windowsx.h>
  #include <shellapi.h>
  #include <shlobj.h>
#else
  #include "posix_app_launcher.h"
#endif

namespace vibe::host_daemon {

  struct FileToastSnapshot {
    uint64_t transfer_id = 0;
    uint32_t kind = 0;  // 1 = progress, 2 = completed, 3 = failed
    bool is_folder = false;
    std::string title;
    std::string saved_path;
    std::string folder_path;
    uint64_t done_bytes = 0;
    uint64_t total_bytes = 0;
    uint32_t done_files = 0;
    uint32_t total_files = 1;
  };

#if defined(_WIN32)

  class Win32FileTransferToast {
  public:
    explicit Win32FileTransferToast(bool enabled = true) noexcept : enabled_(enabled) {}

    ~Win32FileTransferToast() {
      shutdown();
    }

    Win32FileTransferToast(const Win32FileTransferToast &) = delete;
    Win32FileTransferToast &operator=(const Win32FileTransferToast &) = delete;

    void notify_from_json(const std::string &json_utf8) noexcept {
      if (!enabled_ || json_utf8.empty()) return;
      try {
        const auto j = nlohmann::json::parse(json_utf8, nullptr, false);
        if (j.is_discarded() || !j.is_object()) return;
        FileToastSnapshot snap;
        snap.transfer_id = j.value("transfer_id", uint64_t {0});
        snap.kind = j.value("kind", uint32_t {0});
        snap.is_folder = j.value("is_folder", false);
        snap.title = j.value("title", std::string(::vv::ui::file()));
        snap.saved_path = j.value("saved_path", std::string {});
        snap.folder_path = j.value("folder_path", std::string {});
        snap.done_bytes = j.value("done_bytes", uint64_t {0});
        snap.total_bytes = j.value("total_bytes", uint64_t {0});
        snap.done_files = j.value("done_files", uint32_t {0});
        snap.total_files = std::max<uint32_t>(1U, j.value("total_files", uint32_t {1}));
        if (snap.kind == 0U) return;
        publish(std::move(snap));
      } catch (...) {}
    }

    void publish(FileToastSnapshot snap) noexcept {
      if (!enabled_) return;
      {
        std::lock_guard<std::mutex> lock(mu_);
        state_ = std::move(snap);
        has_state_ = true;
      }
      ensure_ui_thread();
      HWND hwnd = hwnd_.load(std::memory_order_acquire);
      if (hwnd != nullptr) {
        PostMessageW(hwnd, kMsgRefreshState, 0, 0);
      }
    }

    void shutdown() noexcept {
      stopping_.store(true, std::memory_order_release);
      HWND hwnd = hwnd_.exchange(nullptr, std::memory_order_acq_rel);
      if (hwnd != nullptr) {
        PostMessageW(hwnd, WM_CLOSE, 0, 0);
      }
      if (ui_thread_.joinable()) {
        ui_thread_.join();
      }
    }

  private:
    static constexpr UINT kMsgRefreshState = WM_APP + 41;
    static constexpr UINT_PTR kTimerAutoHide = 1;

    static std::wstring utf8_to_wide(const std::string &s) {
      if (s.empty()) return {};
      const int n = MultiByteToWideChar(CP_UTF8, 0, s.data(), static_cast<int>(s.size()), nullptr, 0);
      if (n <= 0) return {};
      std::wstring out(static_cast<std::size_t>(n), L'\0');
      MultiByteToWideChar(CP_UTF8, 0, s.data(), static_cast<int>(s.size()), out.data(), n);
      return out;
    }

    static std::wstring format_bytes(uint64_t b) {
      wchar_t buf[64] = {};
      if (b >= 1024ULL * 1024ULL * 1024ULL) {
        std::swprintf(buf, 64, L"%.2f GB", static_cast<double>(b) / (1024.0 * 1024.0 * 1024.0));
      } else if (b >= 1024ULL * 1024ULL) {
        std::swprintf(buf, 64, L"%.1f MB", static_cast<double>(b) / (1024.0 * 1024.0));
      } else if (b >= 1024ULL) {
        std::swprintf(buf, 64, L"%.0f KB", static_cast<double>(b) / 1024.0);
      } else {
        std::swprintf(buf, 64, L"%llu B", static_cast<unsigned long long>(b));
      }
      return std::wstring(buf);
    }

    static void open_file_target(const std::string &utf8_path) noexcept {
      const std::wstring wp = utf8_to_wide(utf8_path);
      if (wp.empty()) return;
      ShellExecuteW(nullptr, L"open", wp.c_str(), nullptr, nullptr, SW_SHOWNORMAL);
    }

    static void open_folder_and_select(const std::string &utf8_item_or_dir, bool is_folder_only) noexcept {
      const std::wstring wp = utf8_to_wide(utf8_item_or_dir);
      if (wp.empty()) return;
      if (!is_folder_only) {
        PIDLIST_ABSOLUTE pidl = ILCreateFromPathW(wp.c_str());
        if (pidl != nullptr) {
          const HRESULT hr = SHOpenFolderAndSelectItems(pidl, 0, nullptr, 0);
          ILFree(pidl);
          if (SUCCEEDED(hr)) return;
        }
      }
      ShellExecuteW(nullptr, L"open", wp.c_str(), nullptr, nullptr, SW_SHOWNORMAL);
    }

    void ensure_ui_thread() {
      std::lock_guard<std::mutex> lock(thread_mu_);
      if (thread_started_ || stopping_.load(std::memory_order_acquire)) return;
      thread_started_ = true;
      ui_thread_ = std::thread([this]() { run_window_loop(); });
    }

    int scale_px(int base) const noexcept {
      return MulDiv(base, dpi_, 96);
    }

    void reposition_bottom_left(HWND hwnd, bool completed_actions) noexcept {
      UINT win_dpi = 96;
      if (HMODULE u32 = GetModuleHandleW(L"user32.dll")) {
        using GetDpiForSystemFn = UINT(WINAPI *)();
        if (auto fn = reinterpret_cast<GetDpiForSystemFn>(GetProcAddress(u32, "GetDpiForSystem"))) {
          win_dpi = fn();
        }
      }
      dpi_ = win_dpi > 0 ? static_cast<int>(win_dpi) : 96;

      RECT work {};
      if (!SystemParametersInfoW(SPI_GETWORKAREA, 0, &work, 0)) {
        work.left = 0;
        work.top = 0;
        work.right = GetSystemMetrics(SM_CXSCREEN);
        work.bottom = GetSystemMetrics(SM_CYSCREEN);
      }
      const int w = scale_px(336);
      const int h = scale_px(completed_actions ? 124 : 96);
      const int margin = scale_px(18);
      const int x = work.left + margin;
      const int y = std::max<int>(work.top + margin, work.bottom - h - margin);

      HRGN rgn = CreateRoundRectRgn(0, 0, w + 1, h + 1, scale_px(14), scale_px(14));
      SetWindowRgn(hwnd, rgn, TRUE);
      SetWindowPos(
        hwnd, HWND_TOPMOST, x, y, w, h,
        SWP_NOACTIVATE | SWP_SHOWWINDOW
      );
    }

    void compute_button_rects(const RECT &rc, RECT &out_close, RECT &out_open_file, RECT &out_open_dir) const noexcept {
      const int pad = scale_px(14);
      out_close = RECT {
        rc.right - pad - scale_px(22),
        rc.top + scale_px(10),
        rc.right - pad,
        rc.top + scale_px(32),
      };
      const int btn_y = rc.bottom - pad - scale_px(30);
      const int btn_h = scale_px(30);
      const int btn_w = scale_px(102);
      out_open_file = RECT {pad, btn_y, pad + btn_w, btn_y + btn_h};
      out_open_dir = RECT {pad + btn_w + scale_px(10), btn_y, pad + btn_w * 2 + scale_px(10), btn_y + btn_h};
    }

    void paint_toast(HWND hwnd, HDC hdc) noexcept {
      RECT rc {};
      GetClientRect(hwnd, &rc);
      if (rc.right <= 0 || rc.bottom <= 0) return;

      HDC mem_dc = CreateCompatibleDC(hdc);
      HBITMAP bmp = CreateCompatibleBitmap(hdc, rc.right, rc.bottom);
      HGDIOBJ old_bmp = SelectObject(mem_dc, bmp);

      HBRUSH bg_brush = CreateSolidBrush(RGB(22, 26, 34));
      FillRect(mem_dc, &rc, bg_brush);
      DeleteObject(bg_brush);

      HPEN border_pen = CreatePen(PS_SOLID, std::max(1, scale_px(1)), RGB(52, 62, 80));
      HGDIOBJ old_pen = SelectObject(mem_dc, border_pen);
      HGDIOBJ old_br = SelectObject(mem_dc, GetStockObject(NULL_BRUSH));
      RoundRect(mem_dc, 0, 0, rc.right - 1, rc.bottom - 1, scale_px(14), scale_px(14));
      SelectObject(mem_dc, old_br);
      SelectObject(mem_dc, old_pen);
      DeleteObject(border_pen);

      FileToastSnapshot snap;
      {
        std::lock_guard<std::mutex> lock(mu_);
        snap = state_;
      }

      SetBkMode(mem_dc, TRANSPARENT);
      HFONT title_font = CreateFontW(
        -scale_px(13), 0, 0, 0, FW_SEMIBOLD, FALSE, FALSE, FALSE,
        DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY,
        DEFAULT_PITCH | FF_SWISS, L"Microsoft YaHei UI"
      );
      HFONT sub_font = CreateFontW(
        -scale_px(12), 0, 0, 0, FW_NORMAL, FALSE, FALSE, FALSE,
        DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY,
        DEFAULT_PITCH | FF_SWISS, L"Microsoft YaHei UI"
      );

      RECT rc_close {}, rc_open_file {}, rc_open_dir {};
      compute_button_rects(rc, rc_close, rc_open_file, rc_open_dir);

      const int pad = scale_px(14);
      // Status header
      std::wstring header_text;
      COLORREF accent_color = RGB(56, 139, 253);
      if (snap.kind == 2U) {
        accent_color = RGB(16, 185, 129);
        if (snap.is_folder && snap.total_files > 1U) {
          wchar_t hbuf[96] = {};
          std::swprintf(hbuf, 96, ::vv::ui::wide_folder_done_count(), snap.total_files);
          header_text = hbuf;
        } else {
          header_text = snap.is_folder ? ::vv::ui::wide_folder_done() : ::vv::ui::wide_file_done();
        }
      } else if (snap.kind == 3U) {
        accent_color = RGB(239, 68, 68);
        header_text = ::vv::ui::wide_file_interrupted();
      } else {
        if (snap.is_folder && snap.total_files > 1U) {
          wchar_t hbuf[96] = {};
          std::swprintf(hbuf, 96, ::vv::ui::wide_folder_receiving(), snap.done_files, snap.total_files);
          header_text = hbuf;
        } else {
          header_text = snap.is_folder ? ::vv::ui::wide_folder_progress() : ::vv::ui::wide_receiving();
        }
      }

      HBRUSH dot_br = CreateSolidBrush(accent_color);
      RECT dot_rc {pad, pad + scale_px(4), pad + scale_px(8), pad + scale_px(12)};
      FillRect(mem_dc, &dot_rc, dot_br);
      DeleteObject(dot_br);

      HGDIOBJ old_font = SelectObject(mem_dc, title_font);
      SetTextColor(mem_dc, RGB(240, 244, 250));
      RECT hdr_rc {pad + scale_px(14), pad, rc_close.left - scale_px(6), pad + scale_px(20)};
      DrawTextW(mem_dc, header_text.c_str(), -1, &hdr_rc, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX);

      // Close '×'
      SetTextColor(mem_dc, hover_part_ == 3 ? RGB(255, 255, 255) : RGB(150, 160, 178));
      DrawTextW(mem_dc, L"\u00D7", -1, &rc_close, DT_SINGLELINE | DT_CENTER | DT_VCENTER);

      // File / folder name + bytes detail
      SelectObject(mem_dc, sub_font);
      std::wstring wtitle = utf8_to_wide(snap.title);
      std::wstring detail = wtitle;
      if (snap.total_bytes > 0U && snap.kind == 1U) {
        const int pct = static_cast<int>(std::min<uint64_t>(100ULL, (snap.done_bytes * 100ULL) / snap.total_bytes));
        wchar_t pbuf[64] = {};
        std::swprintf(pbuf, 64, L"  ·  %d%% (%ls / %ls)",
                      pct, format_bytes(snap.done_bytes).c_str(), format_bytes(snap.total_bytes).c_str());
        detail += pbuf;
      } else if (snap.total_bytes > 0U) {
        detail += L"  ·  " + format_bytes(snap.total_bytes);
      }
      SetTextColor(mem_dc, RGB(178, 188, 204));
      RECT name_rc {pad, pad + scale_px(25), rc.right - pad, pad + scale_px(45)};
      DrawTextW(mem_dc, detail.c_str(), -1, &name_rc, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX);

      if (snap.kind == 1U) {
        // Progress bar
        RECT track_rc {pad, pad + scale_px(52), rc.right - pad, pad + scale_px(58)};
        HBRUSH track_br = CreateSolidBrush(RGB(42, 50, 66));
        FillRect(mem_dc, &track_rc, track_br);
        DeleteObject(track_br);

        double ratio = snap.total_bytes > 0U
          ? std::clamp(static_cast<double>(snap.done_bytes) / static_cast<double>(snap.total_bytes), 0.03, 1.0)
          : 0.35;
        const int fill_w = static_cast<int>((track_rc.right - track_rc.left) * ratio);
        RECT fill_rc = track_rc;
        fill_rc.right = track_rc.left + fill_w;
        HBRUSH fill_br = CreateSolidBrush(accent_color);
        FillRect(mem_dc, &fill_rc, fill_br);
        DeleteObject(fill_br);
      } else if (snap.kind == 2U) {
        // Interactive buttons: [打开文件 / 打开此文件夹]  [打开文件夹 / 所在位置]
        SelectObject(mem_dc, title_font);
        auto draw_btn = [&](const RECT &brc, const wchar_t *label, bool primary, bool hovered) {
          COLORREF fill = primary
            ? (hovered ? RGB(58, 148, 255) : RGB(37, 118, 232))
            : (hovered ? RGB(54, 64, 82) : RGB(38, 46, 60));
          HBRUSH bbr = CreateSolidBrush(fill);
          HPEN bpen = CreatePen(PS_SOLID, 1, primary ? RGB(78, 160, 255) : RGB(68, 78, 98));
          HGDIOBJ op = SelectObject(mem_dc, bpen);
          HGDIOBJ ob = SelectObject(mem_dc, bbr);
          RoundRect(mem_dc, brc.left, brc.top, brc.right, brc.bottom, scale_px(8), scale_px(8));
          SelectObject(mem_dc, ob);
          SelectObject(mem_dc, op);
          DeleteObject(bbr);
          DeleteObject(bpen);
          SetTextColor(mem_dc, RGB(248, 250, 252));
          RECT trc = brc;
          DrawTextW(mem_dc, label, -1, &trc, DT_SINGLELINE | DT_CENTER | DT_VCENTER | DT_NOPREFIX);
        };
        draw_btn(rc_open_file, snap.is_folder ? ::vv::ui::wide_open_this_folder() : ::vv::ui::wide_open_file(), true, hover_part_ == 1);
        draw_btn(rc_open_dir, ::vv::ui::wide_open_folder(), false, hover_part_ == 2);
      }

      SelectObject(mem_dc, old_font);
      DeleteObject(title_font);
      DeleteObject(sub_font);

      BitBlt(hdc, 0, 0, rc.right, rc.bottom, mem_dc, 0, 0, SRCCOPY);
      SelectObject(mem_dc, old_bmp);
      DeleteObject(bmp);
      DeleteDC(mem_dc);
    }

    int hit_test_part(HWND hwnd, POINT pt) const noexcept {
      RECT rc {}, rc_close {}, rc_open_file {}, rc_open_dir {};
      GetClientRect(hwnd, &rc);
      compute_button_rects(rc, rc_close, rc_open_file, rc_open_dir);
      if (PtInRect(&rc_close, pt)) return 3;
      uint32_t kind = 0;
      {
        std::lock_guard<std::mutex> lock(mu_);
        kind = state_.kind;
      }
      if (kind == 2U) {
        if (PtInRect(&rc_open_file, pt)) return 1;
        if (PtInRect(&rc_open_dir, pt)) return 2;
      }
      return 0;
    }

    static LRESULT CALLBACK wnd_proc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) noexcept {
      auto *self = reinterpret_cast<Win32FileTransferToast *>(GetWindowLongPtrW(hwnd, GWLP_USERDATA));
      switch (msg) {
        case WM_NCCREATE: {
          const auto *cs = reinterpret_cast<const CREATESTRUCTW *>(lp);
          SetWindowLongPtrW(hwnd, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(cs->lpCreateParams));
          return TRUE;
        }
        case WM_MOUSEACTIVATE:
          return MA_NOACTIVATE;
        case kMsgRefreshState: {
          if (self == nullptr) return 0;
          uint32_t kind = 0;
          {
            std::lock_guard<std::mutex> lock(self->mu_);
            if (!self->has_state_) return 0;
            kind = self->state_.kind;
          }
          KillTimer(hwnd, kTimerAutoHide);
          self->reposition_bottom_left(hwnd, kind == 2U);
          InvalidateRect(hwnd, nullptr, FALSE);
          if (kind == 2U || kind == 3U) {
            SetTimer(hwnd, kTimerAutoHide, kind == 2U ? 15000U : 4500U, nullptr);
          }
          return 0;
        }
        case WM_TIMER: {
          if (wp == kTimerAutoHide && self != nullptr) {
            POINT cursor {};
            RECT wrc {};
            if (GetCursorPos(&cursor) && GetWindowRect(hwnd, &wrc) && PtInRect(&wrc, cursor)) {
              SetTimer(hwnd, kTimerAutoHide, 4000U, nullptr);
              return 0;
            }
            KillTimer(hwnd, kTimerAutoHide);
            ShowWindow(hwnd, SW_HIDE);
          }
          return 0;
        }
        case WM_MOUSEMOVE: {
          if (self != nullptr) {
            POINT pt {GET_X_LPARAM(lp), GET_Y_LPARAM(lp)};
            const int part = self->hit_test_part(hwnd, pt);
            if (part != self->hover_part_) {
              self->hover_part_ = part;
              InvalidateRect(hwnd, nullptr, FALSE);
            }
            SetCursor(LoadCursorW(nullptr, MAKEINTRESOURCEW(part != 0 ? 32649 : 32512)));
          }
          return 0;
        }
        case WM_LBUTTONUP: {
          if (self != nullptr) {
            POINT pt {GET_X_LPARAM(lp), GET_Y_LPARAM(lp)};
            const int part = self->hit_test_part(hwnd, pt);
            FileToastSnapshot snap;
            {
              std::lock_guard<std::mutex> lock(self->mu_);
              snap = self->state_;
            }
            if (part == 3) {
              KillTimer(hwnd, kTimerAutoHide);
              ShowWindow(hwnd, SW_HIDE);
            } else if (part == 1) {
              open_file_target(snap.saved_path.empty() ? snap.folder_path : snap.saved_path);
              KillTimer(hwnd, kTimerAutoHide);
              ShowWindow(hwnd, SW_HIDE);
            } else if (part == 2) {
              open_folder_and_select(
                snap.folder_path.empty() ? snap.saved_path : snap.folder_path,
                false
              );
              KillTimer(hwnd, kTimerAutoHide);
              ShowWindow(hwnd, SW_HIDE);
            }
          }
          return 0;
        }
        case WM_ERASEBKGND:
          return 1;
        case WM_PAINT: {
          PAINTSTRUCT ps {};
          HDC hdc = BeginPaint(hwnd, &ps);
          if (self != nullptr) self->paint_toast(hwnd, hdc);
          EndPaint(hwnd, &ps);
          return 0;
        }
        case WM_CLOSE:
          DestroyWindow(hwnd);
          return 0;
        case WM_DESTROY:
          PostQuitMessage(0);
          return 0;
        default:
          return DefWindowProcW(hwnd, msg, wp, lp);
      }
    }

    void run_window_loop() noexcept {
      CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
      HINSTANCE hinst = GetModuleHandleW(nullptr);
      const wchar_t *cls_name = L"VVRemoteFileTransferToastWnd";
      WNDCLASSEXW wc {};
      wc.cbSize = sizeof(wc);
      wc.lpfnWndProc = &wnd_proc;
      wc.hInstance = hinst;
      wc.hCursor = LoadCursorW(nullptr, MAKEINTRESOURCEW(32512));
      wc.lpszClassName = cls_name;
      RegisterClassExW(&wc);

      HWND hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        cls_name,
        L"",
        WS_POPUP,
        0, 0, 320, 96,
        nullptr, nullptr, hinst, this
      );
      if (hwnd == nullptr) {
        CoUninitialize();
        return;
      }
      hwnd_.store(hwnd, std::memory_order_release);
      PostMessageW(hwnd, kMsgRefreshState, 0, 0);

      MSG msg {};
      while (GetMessageW(&msg, nullptr, 0, 0) > 0) {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
      }
      hwnd_.store(nullptr, std::memory_order_release);
      CoUninitialize();
    }

    bool enabled_ = true;
    std::atomic<bool> stopping_ {false};
    std::atomic<HWND> hwnd_ {nullptr};
    mutable std::mutex mu_;
    std::mutex thread_mu_;
    bool thread_started_ = false;
    bool has_state_ = false;
    FileToastSnapshot state_ {};
    int dpi_ = 96;
    int hover_part_ = 0;
    std::thread ui_thread_;
  };

#else

  class Win32FileTransferToast {
  public:
    using DispatcherFn = std::function<bool(const std::string &summary, const std::string &body, bool is_error)>;

    explicit Win32FileTransferToast(bool enabled = true, DispatcherFn dispatcher = {}) noexcept
        : enabled_(enabled), dispatcher_(std::move(dispatcher)) {}

    ~Win32FileTransferToast() = default;

    Win32FileTransferToast(const Win32FileTransferToast &) = delete;
    Win32FileTransferToast &operator=(const Win32FileTransferToast &) = delete;

    void notify_from_json(const std::string &json_utf8) noexcept {
      if (!enabled_ || json_utf8.empty()) return;
      try {
        const auto j = nlohmann::json::parse(json_utf8, nullptr, false);
        if (j.is_discarded() || !j.is_object()) return;
        FileToastSnapshot snap;
        snap.transfer_id = j.value("transfer_id", uint64_t {0});
        snap.kind = j.value("kind", uint32_t {0});
        snap.is_folder = j.value("is_folder", false);
        snap.title = j.value("title", std::string(::vv::ui::file()));
        snap.saved_path = j.value("saved_path", std::string {});
        snap.folder_path = j.value("folder_path", std::string {});
        snap.done_bytes = j.value("done_bytes", uint64_t {0});
        snap.total_bytes = j.value("total_bytes", uint64_t {0});
        snap.done_files = j.value("done_files", uint32_t {0});
        snap.total_files = std::max<uint32_t>(1U, j.value("total_files", uint32_t {1}));
        if (snap.kind == 0U) return;
        publish(std::move(snap));
      } catch (...) {}
    }

    void publish(FileToastSnapshot snap) noexcept {
      if (!enabled_ || stopping_.load(std::memory_order_acquire)) return;
      // Suppress per-chunk progress updates (kind == 1) to avoid flooding notification trays.
      if (snap.kind != 2U && snap.kind != 3U) return;
      try {
        std::string summary;
        if (snap.kind == 2U) {
          if (snap.is_folder && snap.total_files > 1U) {
            char buf[128] {};
            std::snprintf(buf, sizeof(buf), ::vv::ui::folder_done_count(), snap.total_files);
            summary = buf;
          } else {
            summary = snap.is_folder ? ::vv::ui::folder_done() : ::vv::ui::file_done();
          }
        } else {
          summary = ::vv::ui::file_interrupted();
        }

        std::string body = snap.title.empty() ? std::string(::vv::ui::file()) : snap.title;
        if (snap.total_bytes > 0U) {
          body += " (" + format_bytes_utf8(snap.total_bytes) + ")";
        }
        const std::string &location = !snap.saved_path.empty() ? snap.saved_path : snap.folder_path;
        if (!location.empty()) {
          body += "\n";
          body += ::vv::ui::saved_to();
          body += location;
        }

        const bool is_error = (snap.kind == 3U);
        if (dispatcher_) {
          (void) dispatcher_(summary, body, is_error);
        } else {
          (void) dispatch_platform_notification(summary, body, is_error);
        }
      } catch (...) {}
    }

    void shutdown() noexcept {
      stopping_.store(true, std::memory_order_release);
    }

    static bool dispatch_platform_notification(
      const std::string &summary,
      const std::string &body,
      bool is_error
    ) noexcept {
      try {
#if defined(__APPLE__)
        const std::vector<std::string> argv {
          "osascript",
          "-e", "on run argv",
          "-e", "display notification (item 2 of argv) with title (item 1 of argv)",
          "-e", "end run",
          "--",
          summary,
          body,
        };
        return spawn_posix_detached(argv, "");
#else
        const std::vector<std::string> notify_argv {
          "notify-send",
          "--app-name=VV Remote",
          std::string("--urgency=") + (is_error ? "critical" : "normal"),
          "--",
          summary,
          body,
        };
        if (spawn_posix_detached(notify_argv, "")) {
          return true;
        }
        const std::vector<std::string> dbus_argv {
          "dbus-send",
          "--session",
          "--type=method_call",
          "--dest=org.freedesktop.Notifications",
          "/org/freedesktop/Notifications",
          "org.freedesktop.Notifications.Notify",
          "string:VV Remote",
          "uint32:0",
          std::string("string:") + (is_error ? "dialog-error" : "dialog-information"),
          "string:" + summary,
          "string:" + body,
          "array:string:",
          "dict:string:variant:",
          "int32:5000",
        };
        return spawn_posix_detached(dbus_argv, "");
#endif
      } catch (...) {
        return false;
      }
    }

  private:
    static std::string format_bytes_utf8(uint64_t b) {
      char buf[64] {};
      if (b >= 1024ULL * 1024ULL * 1024ULL) {
        std::snprintf(buf, sizeof(buf), "%.2f GB", static_cast<double>(b) / (1024.0 * 1024.0 * 1024.0));
      } else if (b >= 1024ULL * 1024ULL) {
        std::snprintf(buf, sizeof(buf), "%.1f MB", static_cast<double>(b) / (1024.0 * 1024.0));
      } else if (b >= 1024ULL) {
        std::snprintf(buf, sizeof(buf), "%.0f KB", static_cast<double>(b) / 1024.0);
      } else {
        std::snprintf(buf, sizeof(buf), "%llu B", static_cast<unsigned long long>(b));
      }
      return std::string(buf);
    }

    bool enabled_ = true;
    std::atomic<bool> stopping_ {false};
    DispatcherFn dispatcher_;
  };

#endif

}  // namespace vibe::host_daemon
