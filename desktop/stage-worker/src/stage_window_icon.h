#pragma once

#include <SDL.h>
#if defined(_WIN32)
  #include <SDL_syswm.h>
#elif defined(VV_WITH_STAGE_ICON)
  #include <png.h>
  #include <array>
#endif

namespace vibe::stage {
  inline void apply_stage_icon(SDL_Window *window) {
#if defined(_WIN32)
    SDL_SysWMinfo info {};
    SDL_VERSION(&info.version);
    if (!SDL_GetWindowWMInfo(window, &info) || info.subsystem != SDL_SYSWM_WINDOWS) {
      return;
    }
    const auto hwnd = info.info.win.window;
    const auto dpi = GetDpiForWindow(hwnd);
    for (const auto slot : {ICON_SMALL, ICON_BIG}) {
      const int px = GetSystemMetricsForDpi(slot == ICON_SMALL ? SM_CXSMICON : SM_CXICON, dpi);
      const auto icon = LoadImageW(GetModuleHandleW(nullptr), MAKEINTRESOURCEW(102), IMAGE_ICON, px, px, LR_SHARED);
      if (icon) {
        SendMessageW(hwnd, WM_SETICON, slot, reinterpret_cast<LPARAM>(icon));
      }
    }
#elif defined(VV_WITH_STAGE_ICON)
    static constexpr unsigned char encoded[] = {
  #include "stage_icon_data.inc"
    };
    png_image icon {};
    icon.version = PNG_IMAGE_VERSION;
    if (!png_image_begin_read_from_memory(&icon, encoded, sizeof(encoded))) {
      return;
    }
    icon.format = PNG_FORMAT_RGBA;
    std::array<unsigned char, 128 * 128 * 4> pixels;
    if (icon.width == 128 && icon.height == 128 &&
        png_image_finish_read(&icon, nullptr, pixels.data(), 0, nullptr)) {
      if (auto *surface = SDL_CreateRGBSurfaceWithFormatFrom(
            pixels.data(),
            128,
            128,
            32,
            128 * 4,
            SDL_PIXELFORMAT_RGBA32
          )) {
        SDL_SetWindowIcon(window, surface);
        SDL_FreeSurface(surface);
      }
    }
    png_image_free(&icon);
#else
    (void) window;
#endif
  }
}  // namespace vibe::stage
