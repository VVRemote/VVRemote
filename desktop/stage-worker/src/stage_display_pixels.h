#pragma once

#include <algorithm>
#include <cstdint>

#if defined(VIBE_HAS_SDL2)
  #include <SDL.h>
#endif

namespace vibe::stage {
  struct DisplayPixels {
    uint32_t width = 0, height = 0;

    bool valid() const {
      return width >= 320 && height >= 240;
    }

    // Preserve the aspect ratio even on ultrawide and portrait monitors.
    DisplayPixels stream_size() const {
      if (!valid()) {
        return {};
      }
      const uint64_t extent = std::max({4096u, width, height});
      return {uint32_t(width * 4096ULL / extent) & ~1u, uint32_t(height * 4096ULL / extent) & ~1u};
    }
  };

  inline DisplayPixels initial_video_window(DisplayPixels frame, DisplayPixels usable) {
    if (!frame.valid()) {
      frame = {1280, 720};
    }
    if (!usable.valid()) {
      usable = {1920, 1080};
    }
    const auto limit_w = usable.width * 9 / 10;
    const auto limit_h = usable.height * 9 / 10;
    const double scale = std::min({1., double(limit_w) / frame.width, double(limit_h) / frame.height});
    return {std::max(1u, uint32_t(frame.width * scale + .5)), std::max(1u, uint32_t(frame.height * scale + .5))};
  }

#if defined(VIBE_HAS_SDL2)
  #if defined(__APPLE__) && defined(VIBE_HAS_FFMPEG)
  void mac_display_pixels(uint32_t display_index, uint32_t &w, uint32_t &h);
  #endif
  inline void configure_stage_display() {
  #if defined(_WIN32)
    // Must precede SDL video initialization. Keep SDL coordinates in pixels:
    // the swap chain, input projection and monitor-native profiles all use them.
    SDL_SetHint("SDL_WINDOWS_DPI_AWARENESS", "permonitorv2");
    SDL_SetHint("SDL_WINDOWS_DPI_SCALING", "0");
  #endif
  }

  inline DisplayPixels monitor_pixels(int index) {
    SDL_DisplayMode mode {};
    DisplayPixels result;
    if (SDL_GetDesktopDisplayMode(index, &mode) == 0 && mode.w > 0 && mode.h > 0) {
      result = {uint32_t(mode.w), uint32_t(mode.h)};
    }
  #if defined(__APPLE__) && defined(VIBE_HAS_FFMPEG)
    mac_display_pixels(uint32_t(index), result.width, result.height);
  #endif
    return result;
  }
#endif
}  // namespace vibe::stage
