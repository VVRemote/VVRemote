#pragma once

#if defined(VIBE_HAS_DEAR_IMGUI)
#include "stage_viewport.h"
#include "stage_hud_style.h"
#include <cstdio>
#include <imgui.h>

namespace vibe::stage {

  class StageMinimap {
    MinimapLayout layout_ {};
    bool visible_ = false;
    bool dragging_ = false;

  public:
    bool visible() const noexcept { return visible_; }
    bool dragging() const noexcept { return dragging_; }

    bool contains(int x, int y) const noexcept {
      if (!visible_) return false;
      const float fx = static_cast<float>(x);
      const float fy = static_cast<float>(y);
      return fx >= layout_.box_x - 4.0f && fx <= layout_.box_x + layout_.box_w + 4.0f &&
             fy >= layout_.box_y - 4.0f && fy <= layout_.box_y + layout_.box_h + 4.0f;
    }

    bool draw(int win_w, int win_h, const ViewportRect &dst, ViewportState &state,
              const VibeHudTheme &theme, float dpi_scale) {
      visible_ = needs_minimap(win_w, win_h, dst);
      if (!visible_) {
        dragging_ = false;
        layout_ = {};
        return false;
      }

      layout_ = compute_minimap_layout(win_w, win_h, dst, dpi_scale);
      const float pad = 4.0f * std::clamp(dpi_scale, 0.75f, 3.0f);
      ImGui::SetNextWindowPos({layout_.box_x - pad, layout_.box_y - pad}, ImGuiCond_Always);
      ImGui::SetNextWindowSize({layout_.box_w + pad * 2.0f, layout_.box_h + pad * 2.0f}, ImGuiCond_Always);
      ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, {pad, pad});
      ImGui::PushStyleVar(ImGuiStyleVar_WindowRounding, 6.0f);
      ImGui::PushStyleVar(ImGuiStyleVar_WindowBorderSize, 1.0f);
      ImGui::SetNextWindowBgAlpha(0.78f);

      bool panned = false;
      constexpr auto flags = ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoMove |
                             ImGuiWindowFlags_NoSavedSettings | ImGuiWindowFlags_NoFocusOnAppearing |
                             ImGuiWindowFlags_NoScrollbar | ImGuiWindowFlags_NoScrollWithMouse;
      if (ImGui::Begin("##stage_minimap", nullptr, flags)) {
        ImGui::SetCursorScreenPos({layout_.box_x, layout_.box_y});
        ImGui::InvisibleButton("##minimap_canvas", {layout_.box_w, layout_.box_h});
        const bool active = ImGui::IsItemActive();
        const bool clicked = ImGui::IsItemClicked(ImGuiMouseButton_Left);
        if (clicked || (active && ImGui::IsMouseDragging(ImGuiMouseButton_Left, 0.0f))) {
          dragging_ = true;
          const auto mouse = ImGui::GetIO().MousePos;
          minimap_click_to_pan(mouse.x, mouse.y, layout_, state.pan_x, state.pan_y);
          panned = true;
        } else if (!ImGui::IsMouseDown(ImGuiMouseButton_Left)) {
          dragging_ = false;
        }

        auto *dl = ImGui::GetWindowDrawList();
        const ImVec2 b0 {layout_.box_x, layout_.box_y};
        const ImVec2 b1 {layout_.box_x + layout_.box_w, layout_.box_y + layout_.box_h};
        const ImVec2 v0 {layout_.view_x, layout_.view_y};
        const ImVec2 v1 {layout_.view_x + layout_.view_w, layout_.view_y + layout_.view_h};

        auto accent = to_imvec4(theme.primary);
        auto fill = accent;
        fill.w = 0.24f;
        dl->AddRectFilled(b0, b1, IM_COL32(14, 18, 26, 210), 4.0f);
        dl->AddRect(b0, b1, ImGui::GetColorU32(to_imvec4(theme.border)), 4.0f, 0, 1.0f);
        dl->AddRectFilled(v0, v1, ImGui::GetColorU32(fill), 2.0f);
        dl->AddRect(v0, v1, ImGui::GetColorU32(accent), 2.0f, 0, 1.6f);

        char badge[24] {};
        if (state.mode == ViewportMode::Actual1to1) std::snprintf(badge, sizeof(badge), "1:1");
        else std::snprintf(badge, sizeof(badge), "%d%%", state.zoom_percent);
        dl->AddText({b0.x + 5.0f, b0.y + 3.0f}, ImGui::GetColorU32(to_imvec4(theme.text)), badge);
      }
      ImGui::End();
      ImGui::PopStyleVar(3);
      return panned;
    }
  };

}  // namespace vibe::stage
#endif
