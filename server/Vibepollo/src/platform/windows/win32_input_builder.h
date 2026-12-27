/**
 * @file src/platform/windows/win32_input_builder.h
 * @brief Pure header-only C++20/23 Win32 PS/2 Set-1 `0xE0` scancode table, VSP/1 `0x0200` (`KEY_EDGE_PAUSE_E1` /
 *        `0x0213` `VK_PAUSE`), `0x0100` (`KEY_EDGE_EXTENDED_E0`), `0xE100`/`0xE000` PS/2 & `0x8300` Moonlight
 *        canonicalizer, foreground-HKL extended-key builder (`0xE1xx` Pause guard + non-normalized `VK_LWIN/RWIN`),
 *        and `\0`-safe UTF-16 surrogate-pair atomic batch builder (compilable on Win32 & Linux `g++`, < 315 lines).
 */
#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <string_view>
#include <utility>
#include <vector>

#ifdef _WIN32
  #ifndef WIN32_LEAN_AND_MEAN
    #define WIN32_LEAN_AND_MEAN
  #endif
  #include <windows.h>
#endif

namespace platf::win32_input {

  inline constexpr uint8_t kKbeFlagNonNormalized = 0x01U;
  inline constexpr uint8_t kKbeFlagExtended = 0x02U;
  inline constexpr uint16_t kKeyEdgeVkMask = 0x00FFU;
  inline constexpr uint16_t kKeyEdgeExtendedE0 = 0x0100U;
  inline constexpr uint16_t kKeyEdgePauseE1 = 0x0200U;
  inline constexpr uint16_t kLegacyMoonlightKeyPrefix = 0x8000U;
  inline constexpr uint16_t kKeyEdgeCleanHighMask =
    kLegacyMoonlightKeyPrefix | kKeyEdgePauseE1 | kKeyEdgeExtendedE0;
  inline constexpr uint16_t kExtendedPrefixE0 = 0xE000U;
  inline constexpr uint16_t kExtendedPrefixE1 = 0xE100U;

  inline constexpr uint32_t kFlagExtendedKey = 0x0001U;  // KEYEVENTF_EXTENDEDKEY
  inline constexpr uint32_t kFlagKeyUp = 0x0002U;  // KEYEVENTF_KEYUP
  inline constexpr uint32_t kFlagUnicode = 0x0004U;  // KEYEVENTF_UNICODE
  inline constexpr uint32_t kFlagScancode = 0x0008U;  // KEYEVENTF_SCANCODE

  inline constexpr uint8_t kVkCancel = 0x03U, kVkReturn = 0x0DU, kVkPause = 0x13U;
  inline constexpr uint8_t kVkSnapshot = 0x2CU, kVkLWin = 0x5BU, kVkRWin = 0x5CU;
  inline constexpr uint8_t kVkNumLock = 0x90U, kVkRShift = 0xA1U;

  struct KeybdFlagMap {
    int input_keyboard_type = 1;
    uint32_t flag_extended = kFlagExtendedKey;
    uint32_t flag_keyup = kFlagKeyUp;
    uint32_t flag_unicode = kFlagUnicode;
    uint32_t flag_scancode = kFlagScancode;
  };

  struct BuiltKeybdSpec {
    uint16_t wVk = 0;
    uint16_t wScan = 0;
    uint32_t dwFlags = 0;
  };

  /// Canonicalizes VSP/1 & Moonlight `(raw_modcode, flags)` for BOTH VHF (`vhf_key_routes`) and Win32 `SendInput`:
  /// - `0x0213`, `0x0200`, `0x8200`, `0x8213`, `0xE100`, `0xE113`, `0x0313`, `0x0113`, `0x0013`
  ///   -> `{kVkPause (0x0013), flags & ~kKbeFlagExtended}`;
  /// - `0x010D`, `0x810D`, `0xE00D` or `(kVkReturn, kKbeFlagExtended)` -> `{0x010D, flags | kKbeFlagExtended}`;
  /// - `0x01xx`, `0x81xx`, `0xE0xx` -> `{base_vk, flags | kKbeFlagExtended}` (stripping `kKbeFlagExtended` on
  ///   `kVkRShift` and stripping `0x8000` / stray `0xFF00` high bytes so `0x800D`/`0xFF0D` stays regular Enter `0x000D`).
  [[nodiscard]] constexpr std::pair<uint16_t, uint8_t> canonicalize_win32_key_and_flags(
    uint16_t raw_modcode,
    uint8_t flags
  ) noexcept {
    const uint16_t high = static_cast<uint16_t>(raw_modcode & 0xFF00U);
    const bool is_vsp_edge_high = ((high & ~kKeyEdgeCleanHighMask) == 0U);
    uint8_t vk = static_cast<uint8_t>(raw_modcode & kKeyEdgeVkMask);
    const bool pause_e1 =
      (is_vsp_edge_high && ((high & kKeyEdgePauseE1) != 0U)) || (high == kExtendedPrefixE1) || (vk == kVkPause);
    if (pause_e1 && vk == 0U) {
      vk = kVkPause;
    }
    if (vk == 0U) {
      return {0U, static_cast<uint8_t>(flags & ~kKbeFlagExtended)};
    }
    if (pause_e1) {
      return {static_cast<uint16_t>(kVkPause), static_cast<uint8_t>(flags & ~kKbeFlagExtended)};
    }
    const bool wire_ext_e0 = (is_vsp_edge_high && ((high & kKeyEdgeExtendedE0) != 0U)) || (high == kExtendedPrefixE0);
    const bool is_ext = (vk != kVkRShift) && (wire_ext_e0 || ((flags & kKbeFlagExtended) != 0U));
    const uint8_t out_flags = is_ext ? static_cast<uint8_t>(flags | kKbeFlagExtended) : static_cast<uint8_t>(flags & ~kKbeFlagExtended);
    if (vk == kVkReturn && is_ext) {
      return {static_cast<uint16_t>(kKeyEdgeExtendedE0 | kVkReturn), out_flags};
    }
    return {static_cast<uint16_t>(vk), out_flags};
  }

  /// Canonical 16-bit US-English (`00000409`) VK to PS/2 Set-1 scancode map (`0xE000` = hardware extended).
  inline constexpr std::array<uint16_t, 256> kUsVkToPs2Scancode = []() constexpr {
    std::array<uint16_t, 256> t {};
    t[0x03] = 0xE046U;  // VK_CANCEL (Ctrl+Break, NOT 0x46 VK_SCROLL)
    t[0x08] = 0x000EU;
    t[0x09] = 0x000FU;
    t[0x0C] = 0x004CU;
    t[0x0D] = 0x001CU;  // VK_RETURN (numpad Enter adds 0xE000 via extended flag)
    t[0x10] = 0x002AU;
    t[0x11] = 0x001DU;
    t[0x12] = 0x0038U;
    t[0x14] = 0x003AU;
    t[0x1B] = 0x0001U;
    t[0x20] = 0x0039U;
    t[0x21] = 0xE049U;
    t[0x22] = 0xE051U;
    t[0x23] = 0xE04FU;
    t[0x24] = 0xE047U;
    t[0x25] = 0xE04BU;
    t[0x26] = 0xE048U;
    t[0x27] = 0xE04DU;
    t[0x28] = 0xE050U;
    t[0x2C] = 0xE037U;  // VK_SNAPSHOT (Print Screen 0xE037, NOT Alt+SysRq 0x54)
    t[0x2D] = 0xE052U;
    t[0x2E] = 0xE053U;
    t[0x2F] = 0x0063U;
    t[0x30] = 0x000BU;
    for (uint8_t i = 0; i < 9; ++i) {
      t[0x31 + i] = static_cast<uint16_t>(0x0002U + i);
    }
    constexpr std::array<uint8_t, 26> kAlpha = {
      0x1E,
      0x30,
      0x2E,
      0x20,
      0x12,
      0x21,
      0x22,
      0x23,
      0x17,
      0x24,
      0x25,
      0x26,
      0x32,
      0x31,
      0x18,
      0x19,
      0x10,
      0x13,
      0x1F,
      0x14,
      0x16,
      0x2F,
      0x11,
      0x2D,
      0x15,
      0x2C
    };
    for (std::size_t i = 0; i < 26; ++i) {
      t[0x41 + i] = kAlpha[i];
    }
    t[0x5B] = 0xE05BU;
    t[0x5C] = 0xE05CU;
    t[0x5D] = 0xE05DU;
    t[0x5F] = 0xE05FU;
    constexpr std::array<uint8_t, 10> kNumpad = {0x52, 0x4F, 0x50, 0x51, 0x4B, 0x4C, 0x4D, 0x47, 0x48, 0x49};
    for (std::size_t i = 0; i < 10; ++i) {
      t[0x60 + i] = kNumpad[i];
    }
    t[0x6A] = 0x0037U;
    t[0x6B] = 0x004EU;
    t[0x6D] = 0x004AU;
    t[0x6E] = 0x0053U;
    t[0x6F] = 0xE035U;
    for (uint8_t i = 0; i < 10; ++i) {
      t[0x70 + i] = static_cast<uint16_t>(0x003BU + i);
    }
    t[0x7A] = 0x0057U;
    t[0x7B] = 0x0058U;
    for (uint8_t i = 0; i < 11; ++i) {
      t[0x7C + i] = static_cast<uint16_t>(0x0064U + i);
    }
    t[0x87] = 0x0076U;
    t[0x90] = 0xE045U;  // VK_NUMLOCK (0xE045 prevents Pause 0x45 bug!)
    t[0x91] = 0x0046U;
    t[0xA0] = 0x002AU;
    t[0xA1] = 0x0036U;  // VK_RSHIFT (Set-1 0x36, NEVER extended 0xE0)
    t[0xA2] = 0x001DU;
    t[0xA3] = 0xE01DU;
    t[0xA4] = 0x0038U;
    t[0xA5] = 0xE038U;
    constexpr std::array<uint16_t, 18> kMediaLaunch = {
      0xE06AU,
      0xE069U,
      0xE067U,
      0xE068U,
      0xE065U,
      0xE066U,
      0xE032U,  // A6..AC Browser
      0xE020U,
      0xE02EU,
      0xE030U,  // AD..AF Volume
      0xE019U,
      0xE010U,
      0xE024U,
      0xE022U,  // B0..B3 Media
      0xE06CU,
      0xE06DU,
      0xE06BU,
      0xE021U  // B4..B7 Launch
    };
    for (std::size_t i = 0; i < kMediaLaunch.size(); ++i) {
      t[0xA6 + i] = kMediaLaunch[i];
    }
    t[0xBA] = 0x0027U;
    t[0xBB] = 0x000DU;
    t[0xBC] = 0x0033U;
    t[0xBD] = 0x000CU;
    t[0xBE] = 0x0034U;
    t[0xBF] = 0x0035U;
    t[0xC0] = 0x0029U;
    t[0xC1] = 0x0073U;
    t[0xC2] = 0x007EU;
    t[0xDB] = 0x001AU;
    t[0xDC] = 0x002BU;
    t[0xDD] = 0x001BU;
    t[0xDE] = 0x0028U;
    t[0xE2] = 0x0056U;
    t[0xE9] = 0x0071U;
    t[0xEA] = 0x005CU;
    t[0xEB] = 0x007BU;
    t[0xED] = 0x006FU;
    t[0xEE] = 0x005AU;
    t[0xF1] = 0x005BU;
    t[0xF3] = 0x005FU;
    t[0xF5] = 0x005EU;
    t[0xF9] = 0x005DU;
    t[0xFB] = 0x0062U;
    return t;
  }();

  template<typename LayoutMapperFn>
  constexpr BuiltKeybdSpec build_keyboard_spec_custom(
    uint16_t raw_modcode,
    bool release,
    uint8_t flags,
    bool always_send_scancodes,
    LayoutMapperFn &&map_non_normalized_vsc_ex,
    KeybdFlagMap fmap = {}
  ) noexcept {
    const auto [canon_mod, canon_flags] = canonicalize_win32_key_and_flags(raw_modcode, flags);
    const uint8_t vk = static_cast<uint8_t>(canon_mod & kKeyEdgeVkMask);
    const bool explicit_ext = ((canon_flags & kKbeFlagExtended) != 0U);
    const uint32_t up_flag = release ? fmap.flag_keyup : 0U;

    // Win32 `KEYBDINPUT` has no `0xE1` flag (`KEYEVENTF_EXTENDEDKEY` is `0xE0`, and `0xE0 0x45` is `VK_NUMLOCK`,
    // while raw `KEYEVENTF_SCANCODE` `[0x1D, 0x45]` falsely presses `VK_LCONTROL` in `GetAsyncKeyState`).
    // Emitting `{wVk = VK_PAUSE (0x13), wScan = 0x0045, dwFlags = up_flag}` for `0x0213` / `0x0200` / `0x0013`
    // synthesizes genuine `VK_PAUSE` with hardware scancode `0x45`, zero `0xE0`, and zero ghost Left-Ctrl!
    if (vk == kVkPause) {
      return BuiltKeybdSpec {kVkPause, 0x0045U, up_flag};
    }

    uint16_t full_sc = 0;
    if ((canon_flags & kKbeFlagNonNormalized) == 0) {
      full_sc = kUsVkToPs2Scancode[vk];
      if (vk == kVkReturn && explicit_ext) {
        full_sc |= kExtendedPrefixE0;
      }
    } else if (always_send_scancodes) {
      full_sc = static_cast<uint16_t>(map_non_normalized_vsc_ex(vk));
      // Reject `0xE1xx` multi-byte Pause sequences so `0xE11D` NEVER injects false Left Ctrl (`0x1D`)!
      if ((full_sc & 0xFF00U) == kExtendedPrefixE1) {
        full_sc = 0;
      } else if ((vk == kVkLWin || vk == kVkRWin) && (full_sc & 0x00FFU) == 0) {
        full_sc = kUsVkToPs2Scancode[vk];
      } else if ((vk == kVkNumLock || vk == kVkLWin || vk == kVkRWin || (vk == kVkReturn && explicit_ext)) &&
                 (full_sc & 0x00FFU) != 0) {
        full_sc = static_cast<uint16_t>((full_sc & 0x00FFU) | kExtendedPrefixE0);
      }
    }

    const uint8_t scan_low = static_cast<uint8_t>(full_sc & 0x00FFU);
    const bool table_is_ext = ((kUsVkToPs2Scancode[vk] & 0xFF00U) == kExtendedPrefixE0);
    const bool mapped_is_ext = ((full_sc & 0xFF00U) == kExtendedPrefixE0);
    const bool is_ext = (vk != kVkRShift) && (mapped_is_ext || explicit_ext || (scan_low == 0 && table_is_ext));

    if (scan_low != 0) {
      return BuiltKeybdSpec {0, scan_low, fmap.flag_scancode | (is_ext ? fmap.flag_extended : 0U) | up_flag};
    }
    return BuiltKeybdSpec {vk, static_cast<uint16_t>(vk == kVkRShift ? 0x0036U : 0U), (is_ext ? fmap.flag_extended : 0U) | up_flag};
  }

  constexpr bool is_high_surrogate(uint16_t u) noexcept {
    return u >= 0xD800U && u <= 0xDBFFU;
  }

  constexpr bool is_low_surrogate(uint16_t u) noexcept {
    return u >= 0xDC00U && u <= 0xDFFFU;
  }

  /// Strictly decodes UTF-8 to UTF-16 while stripping `\0` (`U+0000`) so `wScan = 0` ghost keys never fire.
  template<typename EmitUnitFn>
  constexpr bool decode_utf8_strict_to_utf16(std::string_view utf8, EmitUnitFn &&emit) noexcept {
    std::size_t i = 0;
    while (i < utf8.size()) {
      const uint8_t b0 = static_cast<uint8_t>(utf8[i]);
      if (b0 == 0x00U) {
        ++i;
        continue;
      }
      uint32_t cp = 0, min_cp = 0;
      std::size_t extra = 0;
      if (b0 < 0x80U) {
        cp = b0;
      } else if ((b0 & 0xE0U) == 0xC0U) {
        cp = b0 & 0x1FU;
        extra = 1;
        min_cp = 0x80U;
      } else if ((b0 & 0xF0U) == 0xE0U) {
        cp = b0 & 0x0FU;
        extra = 2;
        min_cp = 0x800U;
      } else if ((b0 & 0xF8U) == 0xF0U) {
        cp = b0 & 0x07U;
        extra = 3;
        min_cp = 0x10000U;
      } else {
        return false;
      }
      if (i + extra >= utf8.size()) {
        return false;
      }
      for (std::size_t k = 1; k <= extra; ++k) {
        const uint8_t bx = static_cast<uint8_t>(utf8[i + k]);
        if ((bx & 0xC0U) != 0x80U) {
          return false;
        }
        cp = (cp << 6) | (bx & 0x3FU);
      }
      if (cp < min_cp || cp > 0x10FFFFU || (cp >= 0xD800U && cp <= 0xDFFFU)) {
        return false;
      }
      i += 1 + extra;
      if (cp <= 0xFFFFU) {
        emit(static_cast<uint16_t>(cp));
      } else {
        const uint32_t u = cp - 0x10000U;
        emit(static_cast<uint16_t>(0xD800U + ((u >> 10) & 0x3FFU)));
        emit(static_cast<uint16_t>(0xDC00U + (u & 0x3FFU)));
      }
    }
    return true;
  }

  /// Emits `[Down, Up]` or 4-record `[High_Down, High_Up, Low_Down, Low_Up]` batches without splitting surrogates!
  template<typename InputT, std::size_t MaxBatchRecords = 64, typename DispatchBatchFn>
  bool emit_utf8_unicode_batches_generic(
    const char *utf8,
    int size,
    DispatchBatchFn &&dispatch_batch,
    KeybdFlagMap fmap = {}
  ) {
    static_assert(MaxBatchRecords >= 4 && (MaxBatchRecords % 2) == 0, "Batch capacity must fit a 4-INPUT surrogate pair");
    if (!utf8 || size <= 0) {
      return false;
    }

    std::array<wchar_t, 256> stack_u16 {};
    std::vector<wchar_t> heap_u16;
    const bool use_heap = static_cast<std::size_t>(size) > stack_u16.size();
    if (use_heap) {
      heap_u16.resize(static_cast<std::size_t>(size));
    }
    wchar_t *u16_buf = use_heap ? heap_u16.data() : stack_u16.data();

    std::size_t u16_len = 0;
    if (!decode_utf8_strict_to_utf16(
          std::string_view(utf8, static_cast<std::size_t>(size)),
          [&](uint16_t unit) noexcept {
            u16_buf[u16_len++] = static_cast<wchar_t>(unit);
          }
        ) ||
        u16_len == 0) {
      return false;
    }

    auto make_rec = [&fmap](uint16_t unit, bool up) noexcept -> InputT {
      InputT rec {};
      rec.type = fmap.input_keyboard_type;
      rec.ki.wVk = 0;
      rec.ki.wScan = unit;
      rec.ki.dwFlags = fmap.flag_unicode | (up ? fmap.flag_keyup : 0U);
      return rec;
    };

    std::array<InputT, MaxBatchRecords> batch {};
    std::size_t batch_count = 0, idx = 0;
    while (idx < u16_len) {
      const uint16_t cur = static_cast<uint16_t>(u16_buf[idx]);
      const uint16_t nxt = (idx + 1 < u16_len) ? static_cast<uint16_t>(u16_buf[idx + 1]) : 0U;
      const bool pair = is_high_surrogate(cur) && (idx + 1 < u16_len) && is_low_surrogate(nxt);
      const std::size_t needed = pair ? 4U : 2U;
      if (batch_count + needed > MaxBatchRecords) {
        if (!dispatch_batch(batch.data(), static_cast<uint32_t>(batch_count))) {
          return false;
        }
        batch_count = 0;
      }
      batch[batch_count++] = make_rec(cur, false);
      batch[batch_count++] = make_rec(cur, true);
      if (pair) {
        batch[batch_count++] = make_rec(nxt, false);
        batch[batch_count++] = make_rec(nxt, true);
        idx += 2;
      } else {
        idx += 1;
      }
    }
    return batch_count == 0 || dispatch_batch(batch.data(), static_cast<uint32_t>(batch_count));
  }

#ifdef _WIN32
  inline HKL query_active_foreground_hkl() noexcept {
    if (HWND fg = GetForegroundWindow(); fg != nullptr) {
      if (const DWORD tid = GetWindowThreadProcessId(fg, nullptr); tid != 0) {
        if (HKL hkl = GetKeyboardLayout(tid); hkl != nullptr) {
          return hkl;
        }
      }
    }
    return GetKeyboardLayout(0);
  }

  inline INPUT build_win32_keyboard_input(
    uint16_t raw_modcode,
    bool release,
    uint8_t flags,
    bool always_send_scancodes,
    HKL active_hkl = nullptr
  ) noexcept {
    const HKL hkl = active_hkl ? active_hkl : query_active_foreground_hkl();
    const BuiltKeybdSpec spec = build_keyboard_spec_custom(
      raw_modcode,
      release,
      flags,
      always_send_scancodes,
      [hkl](uint8_t vk) noexcept -> uint16_t {
        return static_cast<uint16_t>(MapVirtualKeyExW(vk, 4, hkl));
      }
    );
    INPUT out {};
    out.type = INPUT_KEYBOARD;
    out.ki.wVk = spec.wVk;
    out.ki.wScan = spec.wScan;
    out.ki.dwFlags = spec.dwFlags;
    return out;
  }

  template<std::size_t MaxBatchRecords = 64, typename DispatchBatchFn>
  bool emit_utf8_unicode_batches(const char *utf8, int size, DispatchBatchFn &&dispatch_batch) {
    return emit_utf8_unicode_batches_generic<INPUT, MaxBatchRecords>(
      utf8,
      size,
      std::forward<DispatchBatchFn>(dispatch_batch)
    );
  }
#endif

}  // namespace platf::win32_input
