#pragma once
#if defined(VIBE_HAS_DEAR_IMGUI)
  #include "stage_hud_style.h"
  #include "stage_scale_state.h"

  #include <algorithm>
  #include <cstdio>

namespace vibe::stage::panel {
  // The rail and cards use the same 64/314 density-independent widths as
  // QuickSidebarDrawer. A 16px font atlas corresponds to 1x on the desktop.
  inline float dp(float units) {
    return units * ImGui::GetFontSize() / 16.f;
  }

  template<class Draw>
  void card(const char *id, Draw draw) {
    ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(dp(11), dp(10)));
    ImGui::PushStyleVar(ImGuiStyleVar_ItemSpacing, ImVec2(dp(7), dp(7)));
    ImGui::PushStyleVar(ImGuiStyleVar_ChildRounding, dp(12));
    if (ImGui::BeginChild(id, {0, 0}, ImGuiChildFlags_AutoResizeY | ImGuiChildFlags_AlwaysAutoResize | ImGuiChildFlags_AlwaysUseWindowPadding | ImGuiChildFlags_Borders, ImGuiWindowFlags_NoScrollbar)) {
      draw();
    }
    ImGui::EndChild();
    ImGui::PopStyleVar(3);
  }

  inline void hint(const char *message) {
    ImGui::PushStyleColor(ImGuiCol_Text, ImGui::GetStyleColorVec4(ImGuiCol_TextDisabled));
    ImGui::TextWrapped("%s", message);
    ImGui::PopStyleColor();
  }

  inline bool toggle(const char *label, bool *value) {
    const auto p = ImGui::GetCursorScreenPos();
    const float w = std::max(1.f, ImGui::GetContentRegionAvail().x);
    const float track = dp(36), r = dp(10), text_w = std::max(1.f, w - track - dp(8));
    const float text_h = ImGui::CalcTextSize(label, nullptr, false, text_w).y;
    const float h = std::max(dp(28), text_h + dp(4));
    const bool clicked = ImGui::InvisibleButton(label, {w, h});
    if (clicked) {
      *value = !*value;
    }
    const auto &style = ImGui::GetStyle();
    const float y = std::round(p.y + h * .5f);
    const float x = std::round(p.x + w - track);
    auto &dl = *ImGui::GetWindowDrawList();
    dl.AddText(ImGui::GetFont(), ImGui::GetFontSize(), {p.x, y - text_h * .5f}, ImGui::GetColorU32(ImGuiCol_Text), label, nullptr, text_w);
    const auto track_color = ImGui::GetColorU32(*value ? ImGuiCol_SliderGrabActive : ImGui::IsItemHovered() ? ImGuiCol_TextDisabled :
                                                                                                              ImGuiCol_Border);
    dl.AddRectFilled({x, y - r}, {x + track, y + r}, track_color, r);
    const auto thumb = style.Colors[ImGuiCol_Text].x < .5f ? ImGui::GetColorU32(ImVec4(1, 1, 1, 1)) :
                                                             ImGui::GetColorU32(*value ? ImVec4(0, .17f, .1f, 1) : style.Colors[ImGuiCol_TextDisabled]);
    dl.AddCircleFilled({x + (*value ? track - r : r), y}, r - dp(3), thumb);
    return clicked;
  }

  inline bool action_heading(const char *title, const char *action, bool enabled = true) {
    const float width = ImGui::GetContentRegionAvail().x;
    const float need = ImGui::CalcTextSize(action).x + 2 * ImGui::GetStyle().FramePadding.x;
    const auto x = ImGui::GetCursorPosX();
    ImGui::AlignTextToFramePadding();
    ImGui::TextUnformatted(title);
    if (ImGui::CalcTextSize(title).x + need + dp(4) < width) {
      ImGui::SameLine(x + width - need);
    }
    ImGui::BeginDisabled(!enabled);
    const bool clicked = ImGui::Button(action);
    ImGui::EndDisabled();
    return clicked;
  }

  // 0 reads again, -1 restores the original host setting, -2 is no action.
  inline int scale_card(const StageScale &s, int saved, bool busy) {
    namespace ui = ::vv::ui;
    int next = -2;
    card("##windows_scale", [&] {
      if (action_heading(ui::windows_scale(), ui::scale_follow(), !busy && s.output && (saved || s.current != s.original))) {
        next = -1;
      }
      const float step_w = dp(38), gap = ImGui::GetStyle().ItemSpacing.x;
      const float centre_w = std::max(1.f, ImGui::GetContentRegionAvail().x - 2 * (step_w + gap));
      auto step = [&](const char *label, int direction) {
        int percent = s.adjacent(direction);
        ImGui::BeginDisabled(busy || !s.output || percent == s.current);
        if (ImGui::Button(label, {step_w, dp(32)})) {
          next = percent;
        }
        ImGui::EndDisabled();
      };
      step("−", -1);
      ImGui::SameLine();
      char buf[160] = "—";
      if (s.output) {
        std::snprintf(buf, sizeof(buf), "%d%%", s.current);
      }
      ImGui::BeginDisabled(busy);
      if (ImGui::Button(buf, {centre_w, dp(32)})) {
        if (s.output) {
          ImGui::OpenPopup("##scale_choices");
        } else {
          next = 0;
        }
      }
      if (ImGui::BeginPopup("##scale_choices")) {
        std::snprintf(buf, sizeof(buf), ui::host_scale(), s.original);
        if (ImGui::Selectable(buf, !saved)) {
          next = -1;
        }
        for (int percent : StageScale::steps) {
          if (percent > s.maximum) {
            break;
          }
          std::snprintf(buf, sizeof(buf), "%d%%", percent);
          if (ImGui::Selectable(buf, saved && percent == s.current)) {
            next = percent;
          }
        }
        ImGui::EndPopup();
      }
      ImGui::EndDisabled();
      ImGui::SameLine();
      step("+", 1);
      if (busy) {
        hint(s.output ? ui::applying() : ui::scale_loading());
      } else if (!s.output) {
        if (ImGui::Button(ui::scale_unavailable(), {-1, 0})) {
          next = 0;
        }
      } else {
        if (saved && !s.supports(saved)) {
          std::snprintf(buf, sizeof(buf), ui::scale_invalid(), saved);
        } else {
          std::snprintf(buf, sizeof(buf), s.virtual_screen ? ui::scale_virtual() : ui::scale_physical(), s.original);
        }
        hint(buf);
      }
    });
    return next;
  }
}  // namespace vibe::stage::panel
#endif
