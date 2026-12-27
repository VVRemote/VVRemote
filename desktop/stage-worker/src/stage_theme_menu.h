#pragma once
#include "imgui_stage_hud.h"
#include "stage_drawer_layout.h"

#include <algorithm>
#include <cmath>
#include <imgui.h>

namespace vibe::stage {
  // Draw the glyph at output scale. No extra font atlas or texture is needed.
  inline void draw_theme_glyph(ImDrawList &draw, HudThemeMode mode, ImVec2 c, float s, ImU32 color) {
    const float stroke = std::max(1.0f, s * 0.10f);
    const auto p = [=](float x, float y) {
      return ImVec2(c.x + x * s, c.y + y * s);
    };
    if (mode == HudThemeMode::System) {
      draw.AddRect(p(-.48f, -.38f), p(.48f, .22f), color, .08f * s, 0, stroke);
      draw.AddLine(p(0, .22f), p(0, .43f), color, stroke);
      draw.AddLine(p(-.22f, .43f), p(.22f, .43f), color, stroke);
    } else if (mode == HudThemeMode::Light) {
      draw.AddCircle(c, .23f * s, color, 18, stroke);
      for (int i = 0; i < 8; ++i) {
        const float x = std::cos(.78539816f * i), y = std::sin(.78539816f * i);
        draw.AddLine(p(.35f * x, .35f * y), p(.49f * x, .49f * y), color, stroke);
      }
    } else {
      const auto a = p(-.10f, -.43f), b = p(.43f, .10f);
      draw.PathLineTo(a);
      draw.PathBezierCubicCurveTo(p(-.75f, -.26f), p(.02f, .88f), b, 24);
      draw.PathBezierCubicCurveTo(p(.04f, .18f), p(-.18f, -.08f), a, 16);
      draw.PathStroke(color, 0, stroke);
    }
  }

  inline bool draw_theme_menu(ImGuiStageHud &hud, bool clicked) {
    if (ImGui::IsItemHovered()) {
      ImGui::SetTooltip("%s", ::vv::ui::toggle_theme());
    }
    if (clicked) {
      ImGui::OpenPopup("themePicker");
    }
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
}  // namespace vibe::stage
