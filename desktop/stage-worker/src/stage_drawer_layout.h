#pragma once
#include <algorithm>
#include <cstdint>

#if defined(VIBE_HAS_SDL2)
  #ifndef SDL_MAIN_HANDLED
    #define SDL_MAIN_HANDLED
  #endif
  #include <SDL.h>

namespace vibe::stage {
  inline SDL_Rect compute_letterbox_rect(int win_w, int win_h, uint32_t vid_w, uint32_t vid_h) noexcept {
    if (vid_w == 0U || vid_h == 0U || win_w <= 0 || win_h <= 0) {
      return SDL_Rect {0, 0, std::max(1, win_w), std::max(1, win_h)};
    }
    const double win_aspect = static_cast<double>(win_w) / static_cast<double>(win_h);
    const double vid_aspect = static_cast<double>(vid_w) / static_cast<double>(vid_h);
    if (win_aspect > vid_aspect) {
      const int draw_h = win_h;
      const int draw_w = std::max(1, static_cast<int>(draw_h * vid_aspect));
      return SDL_Rect {(win_w - draw_w) / 2, 0, draw_w, draw_h};
    }
    const int draw_w = win_w;
    const int draw_h = std::max(1, static_cast<int>(draw_w / vid_aspect));
    return SDL_Rect {0, (win_h - draw_h) / 2, draw_w, draw_h};
  }
}  // namespace vibe::stage
#endif

#if defined(VIBE_HAS_DEAR_IMGUI)
  #include <imgui.h>

namespace vibe::stage {
  // Keep the whole next control visible, including extra padding at high DPI.
  inline void next_control(const char *text, float extra_width = 0.0f) {
    auto &style = ImGui::GetStyle();
    const float right = ImGui::GetCursorScreenPos().x + ImGui::GetContentRegionAvail().x;
    const float required = style.ItemSpacing.x + ImGui::CalcTextSize(text).x + 2.0f * style.FramePadding.x + extra_width;
    if (ImGui::GetItemRectMax().x + required <= right) {
      ImGui::SameLine();
    }
  }

  inline void next_checkbox(const char *text) {
    next_control(text, ImGui::GetFrameHeight() + ImGui::GetStyle().ItemInnerSpacing.x);
  }
}  // namespace vibe::stage
#endif
