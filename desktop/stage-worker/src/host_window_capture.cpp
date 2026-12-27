/**
 * @file desktop/stage-worker/src/host_window_capture.cpp
 * @brief Implementation of Windows top-level window enumeration, filtering,
 *        exact/fuzzy target resolution, and live DWM/Win32 bounds lookup.
 */
#include "host_window_capture.h"

#include <algorithm>
#include <cctype>
#include <charconv>
#include <cstdio>

#if defined(_WIN32)
  #ifndef WIN32_LEAN_AND_MEAN
    #define WIN32_LEAN_AND_MEAN
  #endif
  #ifndef NOMINMAX
    #define NOMINMAX
  #endif
  #include <windows.h>
  #include <dwmapi.h>
#endif

namespace vibe::host_daemon {

  namespace {

    std::string_view trim_ascii_whitespace(std::string_view s) noexcept {
      while (!s.empty() && std::isspace(static_cast<unsigned char>(s.front()))) {
        s.remove_prefix(1);
      }
      while (!s.empty() && std::isspace(static_cast<unsigned char>(s.back()))) {
        s.remove_suffix(1);
      }
      return s;
    }

    std::string to_lower_ascii(std::string_view s) {
      std::string out;
      out.reserve(s.size());
      for (const char ch : s) {
        if (ch >= 'A' && ch <= 'Z') {
          out.push_back(static_cast<char>(ch - 'A' + 'a'));
        } else {
          out.push_back(ch);
        }
      }
      return out;
    }

#if defined(_WIN32)
    std::string wide_to_utf8(const wchar_t *wide, int len) {
      if (!wide || len <= 0) return {};
      const int needed = WideCharToMultiByte(CP_UTF8, 0, wide, len, nullptr, 0, nullptr, nullptr);
      if (needed <= 0) return {};
      std::string out(static_cast<std::size_t>(needed), '\0');
      const int written = WideCharToMultiByte(CP_UTF8, 0, wide, len, out.data(), needed, nullptr, nullptr);
      if (written <= 0) return {};
      out.resize(static_cast<std::size_t>(written));
      return out;
    }

    bool is_hwnd_cloaked(HWND hwnd) noexcept {
      DWORD cloaked = 0;
      return SUCCEEDED(DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &cloaked, sizeof(cloaked))) && cloaked != 0;
    }

    bool query_hwnd_rect(HWND hwnd, RECT &rc) noexcept {
      if (SUCCEEDED(DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &rc, sizeof(rc)))) {
        if (rc.right > rc.left && rc.bottom > rc.top) return true;
      }
      if (GetWindowRect(hwnd, &rc) != FALSE) {
        return rc.right > rc.left && rc.bottom > rc.top;
      }
      return false;
    }

    std::string query_process_basename(DWORD pid) {
      if (pid == 0) return {};
      HANDLE proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
      if (!proc) return {};
      wchar_t buf[MAX_PATH * 2] {};
      DWORD len = static_cast<DWORD>(std::size(buf));
      std::string name;
      if (QueryFullProcessImageNameW(proc, 0, buf, &len) != FALSE && len > 0) {
        const std::wstring_view full(buf, len);
        const auto sep = full.find_last_of(L"\\/");
        const auto base = sep == std::wstring_view::npos ? full : full.substr(sep + 1);
        name = wide_to_utf8(base.data(), static_cast<int>(base.size()));
      }
      CloseHandle(proc);
      return name;
    }
#endif

  }  // namespace

  bool is_window_capturable(const CapturableWindow &window) noexcept {
    if (window.hwnd == 0) return false;
    if (!window.visible || window.minimized || window.cloaked || window.tool_window || window.has_owner) {
      return false;
    }
    if (window.width <= 0 || window.height <= 0) return false;
    return !trim_ascii_whitespace(window.title).empty();
  }

  std::optional<CapturableWindow> resolve_target_window(
    const std::vector<CapturableWindow> &windows,
    uint64_t target_hwnd,
    std::string_view target_title
  ) {
    if (target_hwnd != 0) {
      for (const auto &w : windows) {
        if (w.hwnd == target_hwnd && is_window_capturable(w)) {
          return w;
        }
      }
    }

    const auto needle = trim_ascii_whitespace(target_title);
    if (needle.empty()) return std::nullopt;

    // 1. Exact title match (trimmed).
    for (const auto &w : windows) {
      if (!is_window_capturable(w)) continue;
      if (trim_ascii_whitespace(w.title) == needle) {
        return w;
      }
    }

    const std::string needle_lower = to_lower_ascii(needle);

    // 2. Case-insensitive exact title match.
    for (const auto &w : windows) {
      if (!is_window_capturable(w)) continue;
      if (to_lower_ascii(trim_ascii_whitespace(w.title)) == needle_lower) {
        return w;
      }
    }

    // 3. Fuzzy case-insensitive substring match: prefer earliest match position, then shortest title.
    const CapturableWindow *best = nullptr;
    std::size_t best_pos = std::string::npos;
    std::size_t best_len = std::string::npos;
    for (const auto &w : windows) {
      if (!is_window_capturable(w)) continue;
      const std::string title_lower = to_lower_ascii(trim_ascii_whitespace(w.title));
      const std::size_t pos = title_lower.find(needle_lower);
      if (pos == std::string::npos) continue;
      if (!best || pos < best_pos || (pos == best_pos && title_lower.size() < best_len)) {
        best = &w;
        best_pos = pos;
        best_len = title_lower.size();
      }
    }
    if (best) return *best;
    return std::nullopt;
  }

  uint64_t parse_window_hwnd_value(std::string_view text) noexcept {
    text = trim_ascii_whitespace(text);
    if (text.empty()) return 0;
    int base = 10;
    if (text.size() > 2 && text[0] == '0' && (text[1] == 'x' || text[1] == 'X')) {
      base = 16;
      text.remove_prefix(2);
    }
    uint64_t value = 0;
    const auto [ptr, ec] = std::from_chars(text.data(), text.data() + text.size(), value, base);
    if (ec != std::errc {} || ptr != text.data() + text.size()) return 0;
    return value;
  }

  std::string format_window_hwnd_hex(uint64_t hwnd) {
    char buf[32] {};
    std::snprintf(buf, sizeof(buf), "0x%llX", static_cast<unsigned long long>(hwnd));
    return std::string(buf);
  }

  std::vector<CapturableWindow> enumerate_capturable_windows() {
    std::vector<CapturableWindow> out;
#if defined(_WIN32)
    struct EnumContext {
      std::vector<CapturableWindow> *results;
      HWND shell;
      HWND desktop;
    } ctx {&out, GetShellWindow(), GetDesktopWindow()};

    EnumWindows(
      [](HWND hwnd, LPARAM lparam) -> BOOL {
        auto *state = reinterpret_cast<EnumContext *>(lparam);
        if (!hwnd || hwnd == state->shell || hwnd == state->desktop) return TRUE;
        if (!IsWindowVisible(hwnd) || IsIconic(hwnd)) return TRUE;

        const LONG_PTR ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        const bool is_tool = (ex_style & WS_EX_TOOLWINDOW) != 0;
        const bool is_app = (ex_style & WS_EX_APPWINDOW) != 0;
        const bool owned = (GetWindow(hwnd, GW_OWNER) != nullptr) && !is_app;
        if (is_tool || owned || is_hwnd_cloaked(hwnd)) return TRUE;

        const int title_len = GetWindowTextLengthW(hwnd);
        if (title_len <= 0) return TRUE;
        std::wstring wtitle(static_cast<std::size_t>(title_len) + 1U, L'\0');
        const int copied = GetWindowTextW(hwnd, wtitle.data(), title_len + 1);
        if (copied <= 0) return TRUE;

        RECT rc {};
        if (!query_hwnd_rect(hwnd, rc)) return TRUE;

        wchar_t wclass[256] {};
        const int class_len = GetClassNameW(hwnd, wclass, static_cast<int>(std::size(wclass)));

        DWORD pid = 0;
        (void) GetWindowThreadProcessId(hwnd, &pid);

        CapturableWindow entry {};
        entry.hwnd = static_cast<uint64_t>(reinterpret_cast<std::uintptr_t>(hwnd));
        entry.title = wide_to_utf8(wtitle.data(), copied);
        entry.class_name = class_len > 0 ? wide_to_utf8(wclass, class_len) : std::string {};
        entry.process_name = query_process_basename(pid);
        entry.pid = static_cast<uint32_t>(pid);
        entry.x = static_cast<int>(rc.left);
        entry.y = static_cast<int>(rc.top);
        entry.width = static_cast<int>(rc.right - rc.left);
        entry.height = static_cast<int>(rc.bottom - rc.top);
        entry.visible = true;
        entry.minimized = false;
        entry.cloaked = false;
        entry.tool_window = false;
        entry.has_owner = false;

        if (is_window_capturable(entry)) {
          state->results->push_back(std::move(entry));
        }
        return TRUE;
      },
      reinterpret_cast<LPARAM>(&ctx)
    );
#endif
    return out;
  }

  bool query_window_viewport(uint64_t hwnd, StreamViewport &out_viewport) noexcept {
#if defined(_WIN32)
    if (hwnd == 0) return false;
    HWND h = reinterpret_cast<HWND>(static_cast<std::uintptr_t>(hwnd));
    if (!IsWindow(h) || !IsWindowVisible(h) || IsIconic(h) || is_hwnd_cloaked(h)) {
      return false;
    }
    RECT rc {};
    if (!query_hwnd_rect(h, rc)) return false;
    out_viewport.x = static_cast<int>(rc.left);
    out_viewport.y = static_cast<int>(rc.top);
    out_viewport.width = static_cast<int>(rc.right - rc.left);
    out_viewport.height = static_cast<int>(rc.bottom - rc.top);
    return out_viewport.width > 0 && out_viewport.height > 0;
#else
    (void) hwnd;
    (void) out_viewport;
    return false;
#endif
  }

  bool resolve_live_window_target(
    uint64_t target_hwnd,
    std::string_view target_title,
    uint64_t &out_hwnd,
    StreamViewport &out_viewport
  ) {
    const auto target = resolve_target_window(enumerate_capturable_windows(), target_hwnd, target_title);
    if (!target.has_value()) return false;
    if (!query_window_viewport(target->hwnd, out_viewport)) return false;
    out_hwnd = target->hwnd;
    return true;
  }

}  // namespace vibe::host_daemon
