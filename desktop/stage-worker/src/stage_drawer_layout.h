#pragma once
#include <algorithm>
#include <cstdint>

#if defined(VIBE_HAS_SDL2)
  #include "stage_viewport.h"

namespace vibe::stage {
  inline SDL_Rect compute_letterbox_rect(int win_w, int win_h, uint32_t vid_w, uint32_t vid_h) noexcept {
    return to_sdl_rect(compute_viewport_rect(win_w, win_h, vid_w, vid_h, {}));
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
}  // namespace vibe::stage
#endif
