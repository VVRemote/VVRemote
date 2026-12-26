/**
 * @file src/vsp_host_input_mapping.h
 * @brief Pure `constexpr` / zero-allocation viewport, touch-phase, canonical VSP/1 `0x0200` (`VK_PAUSE`
 *        `E1 1D 45`), `0x0100` (`0xE0` extended), `0xE100`/`0xE000` PS/2 & `0x8300` Moonlight keyboard
 *        modifier unpacker, Windows desktop session permission helpers, and
 *        high-resolution waitable pump timer (< 235 lines).
 */
#pragma once

#include <algorithm>
#include <chrono>
#include <cstdint>
#include <string>
#include <thread>
#include <utility>

#include "vibe_quic/vibe_quic_ffi.h"
#include "vsp_network_policy.h"

#ifdef _WIN32
  #ifndef WIN32_LEAN_AND_MEAN
    #define WIN32_LEAN_AND_MEAN
  #endif
  #include <windows.h>
  #ifndef CREATE_WAITABLE_TIMER_HIGH_RESOLUTION
    #define CREATE_WAITABLE_TIMER_HIGH_RESOLUTION 0x00000002U
  #endif
#endif

namespace vibe::coordinator {

  inline constexpr uint8_t kVspVkReturn = 0x0DU;
  inline constexpr uint8_t kVspVkPause = 0x13U;
  inline constexpr uint8_t kVspVkRShift = 0xA1U;
  inline constexpr uint8_t kSsKbeFlagExtended = 0x02U;

  struct ActiveCaptureViewport {
    bool active = false;
    int offset_x = 0;
    int offset_y = 0;
    int monitor_width = 0;
    int monitor_height = 0;
    int env_width = 0;
    int env_height = 0;
    std::string output_name;
  };

  struct MappedAbsMouseTarget {
    int offset_x = 0;
    int offset_y = 0;
    int span_width = 65536;
    int span_height = 65536;
    float rel_x = 0.0f;
    float rel_y = 0.0f;
  };

  [[nodiscard]] inline uint64_t steady_now_us() noexcept {
    return static_cast<uint64_t>(
      std::chrono::duration_cast<std::chrono::microseconds>(
        std::chrono::steady_clock::now().time_since_epoch()
      ).count()
    );
  }

  struct ScopedPumpWaitTimer {
    ScopedPumpWaitTimer(const ScopedPumpWaitTimer &) = delete;
    ScopedPumpWaitTimer &operator=(const ScopedPumpWaitTimer &) = delete;

#ifdef _WIN32
    HANDLE timer = nullptr;

    ScopedPumpWaitTimer() noexcept {
      timer = CreateWaitableTimerExW(nullptr, nullptr, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS);
      if (!timer) timer = CreateWaitableTimerW(nullptr, FALSE, nullptr);
    }

    ~ScopedPumpWaitTimer() {
      if (timer) CloseHandle(timer);
    }

    void sleep_pump_interval() const noexcept {
      if (timer) {
        LARGE_INTEGER due {};
        due.QuadPart = -static_cast<LONGLONG>(policy::kCoordinatorPumpSleepUs) * 10LL;
        if (SetWaitableTimer(timer, &due, 0, nullptr, nullptr, FALSE)) {
          WaitForSingleObject(timer, 4);
          return;
        }
      }
      std::this_thread::sleep_for(std::chrono::microseconds(policy::kCoordinatorPumpSleepUs));
    }
#else
    ScopedPumpWaitTimer() noexcept = default;
    ~ScopedPumpWaitTimer() = default;

    void sleep_pump_interval() const noexcept {
      std::this_thread::sleep_for(std::chrono::microseconds(policy::kCoordinatorPumpSleepUs));
    }
#endif
  };

  [[nodiscard]] constexpr std::uint8_t map_vsp_touch_phase_to_li_code(uint32_t phase) noexcept {
    switch (phase) {
      case VSP_TOUCH_PHASE_HOVER: return 0x00U;
      case VSP_TOUCH_PHASE_DOWN: return 0x01U;
      case VSP_TOUCH_PHASE_UP: return 0x02U;
      case VSP_TOUCH_PHASE_MOVE: return 0x03U;
      case VSP_TOUCH_PHASE_CANCEL: return 0x04U;
      case VSP_TOUCH_PHASE_BUTTON_ONLY: return 0x05U;
      case VSP_TOUCH_PHASE_HOVER_LEAVE: return 0x06U;
      case VSP_TOUCH_PHASE_CANCEL_ALL: return 0x07U;
      default: return 0x04U;
    }
  }

  [[nodiscard]] inline MappedAbsMouseTarget map_vsp_abs_mouse_to_viewport(
    const ActiveCaptureViewport &snap,
    int32_t abs_x,
    int32_t abs_y
  ) noexcept {
    const int32_t cx = std::clamp<int32_t>(abs_x, 0, 65535);
    const int32_t cy = std::clamp<int32_t>(abs_y, 0, 65535);
    if (snap.active && snap.monitor_width > 0 && snap.monitor_height > 0 &&
        snap.env_width > 0 && snap.env_height > 0) {
      const float rx = (static_cast<float>(cx) * static_cast<float>((std::max)(0, snap.monitor_width - 1))) / 65535.0f;
      const float ry = (static_cast<float>(cy) * static_cast<float>((std::max)(0, snap.monitor_height - 1))) / 65535.0f;
      return MappedAbsMouseTarget {snap.offset_x, snap.offset_y, snap.env_width, snap.env_height, rx, ry};
    }
    return MappedAbsMouseTarget {0, 0, 65536, 65536, static_cast<float>(cx), static_cast<float>(cy)};
  }

  /**
   * @brief Single Source of Truth unpacker for `VibeQuicNativeBridge.packEdgeVkCode` & `dgram_input.rs`
   *        wire key codes (matching `WindowsVkConstants.java` `(high16 & ~0x8300) == 0` 1:1):
   *        - `VSP_KEY_EDGE_PAUSE_E1 (0x0200)` / `0xE100` (`0x0213`, `0x0200`, `0x8200`, `0x8213`, `0xE100`,
   *          `0xE113`, `0x0313`, `0x0113`, `0x0013`) ALWAYS normalizes to `0x0013` (`VK_PAUSE`) without `0x0100`.
   *        - `VSP_KEY_EDGE_EXTENDED_E0 (0x0100)` / `0xE000` (`0x01xx`, `0x81xx`, `0xE0xx`) preserves bit `0x0100`
   *          in the 9-bit `0..511` bridge slot domain for all non-Pause, non-`VK_RSHIFT (0xA1)` keys, while
   *          rejecting sign-extended `0xFFxx` stray high bytes.
   */
  [[nodiscard]] constexpr uint16_t normalize_vsp_edge_vk_code(uint32_t raw_edge_vk) noexcept {
    const uint16_t high = static_cast<uint16_t>((raw_edge_vk & 0xFFFFU) & ~uint32_t {VSP_KEY_EDGE_VK_MASK});
    const bool is_vsp_edge_high = ((high & ~VSP_KEY_EDGE_CLEAN_HIGH_MASK) == 0U);
    uint8_t base_vk = static_cast<uint8_t>(raw_edge_vk & VSP_KEY_EDGE_VK_MASK);
    const bool pause_e1 = (is_vsp_edge_high && ((high & VSP_KEY_EDGE_PAUSE_E1) != 0U)) ||
                          (high == VSP_KEY_EDGE_PS2_PAUSE_E1) || (base_vk == kVspVkPause);
    if (pause_e1 && base_vk == 0U) {
      base_vk = kVspVkPause;
    }
    if (base_vk == 0U) {
      return 0U;
    }
    const bool ext_e0 = !pause_e1 && (base_vk != kVspVkRShift) &&
                        ((is_vsp_edge_high && ((high & VSP_KEY_EDGE_EXTENDED_E0) != 0U)) ||
                         (high == VSP_KEY_EDGE_PS2_EXTENDED_E0));
    return static_cast<uint16_t>(base_vk | (ext_e0 ? VSP_KEY_EDGE_EXTENDED_E0 : 0x0000U));
  }

  /**
   * @brief Normalizes a VSP keycode + `SS_KBE_FLAG_*` pair for `platf::keyboard_update` across
   *        Windows (`SendInput` / `VHF`), Linux (`inputtino`), and macOS (`CGEvent`):
   *        - Unpacks `0x0213` / `0x0200` / `0x8200` / `0xE100` -> `{0x0013 (VK_PAUSE), flags & ~0x02}`.
   *        - Unpacks `0x010D` / `0x810D` / `0xE00D` -> `{0x010D (Numpad Enter), flags | 0x02}`.
   *        - Unpacks `0x01xx` / `0x81xx` / `0xE0xx` -> `{0x00xx, flags | 0x02}` (`VK_RSHIFT = 0xA1` strips `0x02`).
   */
  [[nodiscard]] constexpr std::pair<uint16_t, uint8_t> normalize_vsp_key_for_platf(
    uint16_t modcode,
    uint8_t flags
  ) noexcept {
    const uint16_t unpacked = normalize_vsp_edge_vk_code(modcode);
    const uint16_t vk_low = static_cast<uint16_t>(unpacked & VSP_KEY_EDGE_VK_MASK);
    if (vk_low == 0U) {
      return {0U, static_cast<uint8_t>(flags & ~kSsKbeFlagExtended)};
    }
    const uint16_t high = static_cast<uint16_t>(modcode & 0xFF00U);
    const bool pause_high = (((high & ~VSP_KEY_EDGE_CLEAN_HIGH_MASK) == 0U) && ((high & VSP_KEY_EDGE_PAUSE_E1) != 0U)) ||
                            (high == VSP_KEY_EDGE_PS2_PAUSE_E1);
    const bool never_ext = pause_high || (vk_low == kVspVkPause) || (vk_low == kVspVkRShift);
    const bool is_ext = !never_ext && (((flags & kSsKbeFlagExtended) != 0U) || ((unpacked & VSP_KEY_EDGE_EXTENDED_E0) != 0U));
    const uint8_t norm_flags = is_ext
                                 ? static_cast<uint8_t>(flags | kSsKbeFlagExtended)
                                 : static_cast<uint8_t>(flags & ~kSsKbeFlagExtended);
    const uint16_t norm_modcode = (vk_low == kVspVkReturn && is_ext) ? static_cast<uint16_t>(0x010DU) : vk_low;
    return {norm_modcode, norm_flags};
  }

  static_assert(normalize_vsp_edge_vk_code(0x0213U) == 0x0013U);
  static_assert(normalize_vsp_edge_vk_code(0x0200U) == 0x0013U);
  static_assert(normalize_vsp_edge_vk_code(0x8200U) == 0x0013U);
  static_assert(normalize_vsp_edge_vk_code(0x8213U) == 0x0013U);
  static_assert(normalize_vsp_edge_vk_code(0xE100U) == 0x0013U);
  static_assert(normalize_vsp_edge_vk_code(static_cast<uint32_t>(static_cast<int16_t>(0xE100))) == 0x0013U);
  static_assert(normalize_vsp_edge_vk_code(0x0313U) == 0x0013U);
  static_assert(normalize_vsp_edge_vk_code(0x0113U) == 0x0013U);
  static_assert(normalize_vsp_edge_vk_code(0x010DU) == 0x010DU);
  static_assert(normalize_vsp_edge_vk_code(0x810DU) == 0x010DU);
  static_assert(normalize_vsp_edge_vk_code(0xE00DU) == 0x010DU);
  static_assert(normalize_vsp_edge_vk_code(0x01A1U) == 0x00A1U);
  static_assert(normalize_vsp_edge_vk_code(0xE0A1U) == 0x00A1U);
  static_assert(normalize_vsp_edge_vk_code(0xFFA1U) == 0x00A1U);
  static_assert(normalize_vsp_edge_vk_code(0xFF00U) == 0x0000U);
  static_assert(normalize_vsp_edge_vk_code(0xFF0DU) == 0x000DU);
  static_assert(normalize_vsp_edge_vk_code(0x8090U) == 0x0090U);
  static_assert(normalize_vsp_key_for_platf(0x0213U, 0U) == std::pair<uint16_t, uint8_t> {0x0013U, 0U});
  static_assert(normalize_vsp_key_for_platf(0xE100U, kSsKbeFlagExtended) == std::pair<uint16_t, uint8_t> {0x0013U, 0U});
  static_assert(normalize_vsp_key_for_platf(0x812EU, 0U) == std::pair<uint16_t, uint8_t> {0x002EU, kSsKbeFlagExtended});
  static_assert(normalize_vsp_key_for_platf(0x810DU, 0U) == std::pair<uint16_t, uint8_t> {0x010DU, kSsKbeFlagExtended});
  static_assert(normalize_vsp_key_for_platf(0xFF0DU, 0U) == std::pair<uint16_t, uint8_t> {0x000DU, 0U});
  static_assert(normalize_vsp_key_for_platf(0x01A1U, kSsKbeFlagExtended) == std::pair<uint16_t, uint8_t> {0x00A1U, 0U});

  [[nodiscard]] constexpr std::pair<int, int> resolve_touch_viewport_dimensions(
    int os_virtual_w,
    int os_virtual_h,
    int configured_w = 0,
    int configured_h = 0
  ) noexcept {
    if (os_virtual_w > 0 && os_virtual_h > 0) return {os_virtual_w, os_virtual_h};
    if (configured_w > 0 && configured_h > 0) return {configured_w, configured_h};
    return {1920, 1080};
  }

  // The currently authorized media session owns the display. Keyboard,
  // mouse and touch separately require the normal input grant.
  [[nodiscard]] constexpr bool can_view_system_desktop(bool connected, uint32_t permissions) noexcept {
    return connected && (permissions & VSP_PERM_LAUNCH) != 0U;
  }

  [[nodiscard]] constexpr bool can_control_system_desktop(bool connected, uint32_t permissions) noexcept {
    return can_view_system_desktop(connected, permissions) && (permissions & VSP_PERM_INPUT) != 0U;
  }

  static_assert(can_control_system_desktop(true, VSP_PERM_ALL_DEFAULT));
  static_assert(!can_control_system_desktop(true, VSP_PERM_LAUNCH));
  static_assert(!can_view_system_desktop(false, VSP_PERM_ALL_DEFAULT));
  static_assert(!can_view_system_desktop(true, VSP_PERM_INPUT));

}  // namespace vibe::coordinator
