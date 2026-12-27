/**
 * @file desktop/stage-worker/src/host_window_capture.h
 * @brief Windows top-level window enumerator, eligibility filter, exact/fuzzy
 *        target resolver, and live DWM/Win32 bounds query for WGC single-window capture.
 */
#pragma once

#include <cstdint>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

#include "host_session_display.h"

namespace vibe::host_daemon {

  struct CapturableWindow {
    uint64_t hwnd = 0;
    std::string title;
    std::string class_name;
    std::string process_name;
    uint32_t pid = 0;
    int x = 0;
    int y = 0;
    int width = 0;
    int height = 0;
    bool visible = true;
    bool minimized = false;
    bool cloaked = false;
    bool tool_window = false;
    bool has_owner = false;
  };

  /// Returns true when a top-level window is visible, non-minimized, non-cloaked,
  /// non-tool, non-owned (or explicitly an app window), titled, and has positive extent.
  [[nodiscard]] bool is_window_capturable(const CapturableWindow &window) noexcept;

  /// Resolves a single-window target from an enumerated window list:
  /// 1. Explicit `target_hwnd` match (when non-zero);
  /// 2. Exact title match (trimmed);
  /// 3. Case-insensitive exact title match;
  /// 4. Case-insensitive substring (fuzzy) title match (preferring earliest position, then shortest title).
  [[nodiscard]] std::optional<CapturableWindow> resolve_target_window(
    const std::vector<CapturableWindow> &windows,
    uint64_t target_hwnd,
    std::string_view target_title
  );

  /// Parses a decimal or `0x`-prefixed hexadecimal HWND string into `uint64_t`. Returns 0 on failure.
  [[nodiscard]] uint64_t parse_window_hwnd_value(std::string_view text) noexcept;

  /// Formats an HWND as a canonical `0x...` hexadecimal string.
  [[nodiscard]] std::string format_window_hwnd_hex(uint64_t hwnd);

  /// Enumerates visible, non-minimized, non-cloaked top-level desktop windows on Windows.
  /// Returns an empty vector on non-Windows platforms.
  [[nodiscard]] std::vector<CapturableWindow> enumerate_capturable_windows();

  /// Queries a live window's screen rectangle using `DwmGetWindowAttribute`
  /// (`DWMWA_EXTENDED_FRAME_BOUNDS`) with `GetWindowRect` fallback.
  /// Returns false if the window is invalid, hidden, minimized, cloaked, or zero-sized.
  [[nodiscard]] bool query_window_viewport(uint64_t hwnd, StreamViewport &out_viewport) noexcept;

  /// Enumerates capturable windows, resolves the configured target, and queries its live bounds.
  [[nodiscard]] bool resolve_live_window_target(
    uint64_t target_hwnd,
    std::string_view target_title,
    uint64_t &out_hwnd,
    StreamViewport &out_viewport
  );

}  // namespace vibe::host_daemon
