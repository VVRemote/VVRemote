#pragma once
#if defined(VIBE_HAS_DEAR_IMGUI)
#include <imgui.h>

namespace vibe::stage {
  // Keep the whole next control visible, including extra padding at high DPI.
  inline void next_control(const char *text, float extra_width = 0.0f) {
    auto &style = ImGui::GetStyle();
    const float right = ImGui::GetCursorScreenPos().x + ImGui::GetContentRegionAvail().x;
    const float required = style.ItemSpacing.x + ImGui::CalcTextSize(text).x
                         + 2.0f * style.FramePadding.x + extra_width;
    if (ImGui::GetItemRectMax().x + required <= right) ImGui::SameLine();
  }
  inline void next_checkbox(const char *text) {
    next_control(text, ImGui::GetFrameHeight() + ImGui::GetStyle().ItemInnerSpacing.x);
  }
}
#endif
