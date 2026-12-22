/**
 * @file src/platform/windows/win32_clipboard_safe.h
 * @brief Bounded `GlobalSize` UTF-16 clipboard extraction (`wcsnlen`-safe against non-NUL-terminated
 *        `CF_UNICODETEXT` blocks), `3 x 5ms` `OpenClipboard` contention retry, and silent Secure
 *        Desktop (`Winlogon` / UAC) skip (< 115 lines, cross-platform testable on Linux `g++`).
 */
#pragma once

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>

#ifdef _WIN32
  #ifndef WIN32_LEAN_AND_MEAN
    #define WIN32_LEAN_AND_MEAN
  #endif
  #include <windows.h>
  #include "win32_desktop_uipi.h"
#endif

namespace platf::win32_clipboard {

  /// Safely copies at most `global_size_bytes / sizeof(wchar_t)` UTF-16 code units up to the first
  /// NUL terminator, preventing out-of-bounds heap reads on malformed non-NUL-terminated `HGLOBAL` blocks
  /// and trimming any dangling trailing high surrogate (`0xD800..0xDBFF`) at a hard size boundary.
  inline std::wstring extract_bounded_clipboard_utf16(
    const wchar_t *locked_ptr,
    std::size_t global_size_bytes
  ) {
    const std::size_t max_units = global_size_bytes / sizeof(wchar_t);
    if (!locked_ptr || max_units == 0) {
      return {};
    }
    std::size_t len = 0;
    while (len < max_units && locked_ptr[len] != L'\0') {
      ++len;
    }
    if (len > 0) {
      const uint16_t tail = static_cast<uint16_t>(locked_ptr[len - 1]);
      if (tail >= 0xD800U && tail <= 0xDBFFU) {
        --len;
      }
    }
    return std::wstring(locked_ptr, len);
  }

#ifdef _WIN32
  /// Returns `true` when the active input desktop is inaccessible (`Winlogon` / UAC Secure Desktop),
  /// in which case user-mode host clipboard sync must silently skip without log spam.
  inline bool should_skip_clipboard_on_secure_desktop() noexcept {
    return !platf::win32_uipi::is_input_desktop_accessible_fast(false);
  }

  /// Retries `OpenClipboard(nullptr)` up to `max_attempts` (`3 x 5ms` default) to tolerate transient
  /// clipboard locks held by Explorer, Office, or clipboard history managers.
  inline bool open_clipboard_with_retry(int max_attempts = 3, DWORD retry_sleep_ms = 5) noexcept {
    for (int attempt = 0; attempt < max_attempts; ++attempt) {
      if (OpenClipboard(nullptr)) {
        return true;
      }
      if (attempt + 1 < max_attempts) {
        Sleep(retry_sleep_ms);
      }
    }
    return false;
  }
#endif

}  // namespace platf::win32_clipboard
