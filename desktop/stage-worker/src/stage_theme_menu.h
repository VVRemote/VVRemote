#pragma once
#include "imgui_stage_hud.h"
#include "stage_drawer_layout.h"
#include <imgui.h>
#include <algorithm>
#include <cmath>

namespace vibe::stage {
  // Draw the glyph at output scale. No extra font atlas or texture is needed.
  inline void draw_theme_glyph(ImDrawList &draw, HudThemeMode mode, ImVec2 c, float s, ImU32 color) {
    const float stroke = std::max(1.0f, s * 0.10f);
    const auto p = [=](float x, float y) { return ImVec2(c.x + x * s, c.y + y * s); };
    if (mode == HudThemeMode::System) {
      draw.AddRect(p(-.48f, -.38f), p(.48f, .22f), color, .08f * s, 0, stroke);
      draw.AddLine(p(0, .22f), p(0, .43f), color, stroke);
      draw.AddLine(p(-.22f, .43f), p(.22f, .43f), color, stroke);
    } else if (mode == HudThemeMode::Light) {
      draw.AddCircle(c, .23f * s, color, 18, stroke);
      for (int i = 0; i < 8; ++i) {
        const float x = std::cos(.78539816f*i), y = std::sin(.78539816f*i);
        draw.AddLine(p(.35f*x, .35f*y), p(.49f*x, .49f*y), color, stroke);
      }
    } else {
      const auto a = p(-.10f, -.43f), b = p(.43f, .10f);
      draw.AddBezierCubic(a, p(-.75f, -.26f), p(.02f, .88f), b, color, stroke);
      draw.AddBezierCubic(b, p(.04f, .18f), p(-.18f, -.08f), a, color, stroke);
    }
  }

  inline bool draw_theme_menu(ImGuiStageHud &hud) {
    const float size = ImGui::GetFontSize();
    const ImVec2 pad = ImGui::GetStyle().FramePadding;
    const char *label = theme_label(hud.theme_mode());
    const float icon_area = size + ImGui::GetStyle().ItemInnerSpacing.x;
    next_control(label, icon_area);
    const float height = ImGui::GetFrameHeight();
    const ImVec2 origin = ImGui::GetCursorScreenPos();
    const bool clicked = ImGui::Button("##theme", ImVec2(icon_area + ImGui::CalcTextSize(label).x + 2 * pad.x, height));
    auto &draw = *ImGui::GetWindowDrawList();
    const ImU32 tint = ImGui::GetColorU32(ImGuiCol_Text);
    draw_theme_glyph(draw, hud.theme_mode(), {origin.x + pad.x + .5f*size, origin.y + .5f*height}, size, tint);
    draw.AddText({origin.x + pad.x + icon_area, origin.y + pad.y}, tint, label);
    if (ImGui::IsItemHovered()) ImGui::SetTooltip("%s", ::vv::ui::toggle_theme());
    if (clicked) ImGui::OpenPopup("themePicker");
    bool changed = false;
    if (ImGui::BeginPopup("themePicker")) {
      for (auto mode : {HudThemeMode::System, HudThemeMode::Light, HudThemeMode::Dark}) {
        if (ImGui::Selectable(theme_label(mode), mode == hud.theme_mode()) && mode != hud.theme_mode()) {
          hud.set_theme_mode(mode);
          changed = true;
        }
      }
      ImGui::EndPopup();
    }
    return changed;
  }
}
