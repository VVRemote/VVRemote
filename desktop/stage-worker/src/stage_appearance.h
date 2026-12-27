#pragma once
#include <cstdint>
#include <string_view>

namespace vibe::stage {
  enum class HudThemeMode : uint8_t {
    System,
    Light,
    Dark
  };

  constexpr HudThemeMode parse_theme(std::string_view value) noexcept {
    if (value == "light") {
      return HudThemeMode::Light;
    }
    if (value == "dark") {
      return HudThemeMode::Dark;
    }
    return HudThemeMode::System;
  }

  constexpr const char *theme_id(HudThemeMode mode) noexcept {
    if (mode == HudThemeMode::Dark) {
      return "dark";
    }
    if (mode == HudThemeMode::Light) {
      return "light";
    }
    return "system";
  }

  const char *theme_label(HudThemeMode mode) noexcept;
  HudThemeMode system_palette() noexcept;
}  // namespace vibe::stage
