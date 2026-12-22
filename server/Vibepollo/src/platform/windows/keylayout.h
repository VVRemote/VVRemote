/**
 * @file src/platform/windows/keylayout.h
 * @brief Legacy compatibility shim forwarding to 16-bit `win32_input_builder.h`.
 */
#pragma once

#include <array>
#include <cstdint>

#include "win32_input_builder.h"

namespace platf {
  inline constexpr std::array<std::uint8_t, 256> VK_TO_SCANCODE_MAP = []() constexpr {
    std::array<std::uint8_t, 256> out {};
    for (std::size_t i = 0; i < 256; ++i) {
      out[i] = static_cast<std::uint8_t>(win32_input::kUsVkToPs2Scancode[i] & 0xFFU);
    }
    return out;
  }();
}  // namespace platf
