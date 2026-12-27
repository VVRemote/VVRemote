#pragma once
#include "imgui_stage_hud.h"
#include "stage_display_transition.h"
#include "stage_metal_presenter.h"
#include "ui_messages.h"

#include <array>
#include <filesystem>
#include <imgui.h>

namespace vibe::stage {

  ImFont *load_stage_ui_font(ImGuiIO &io, float pixel_size);
  bool stage_ui_font_complete(ImFont &font);

  inline void load_system_cjk_font_if_present(ImGuiIO &io, float pixel_size) {
    auto *menu = load_stage_ui_font(io, pixel_size);
#if defined(__APPLE__) && defined(VIBE_HAS_FFMPEG) && defined(VIBE_HAS_SDL2)
    const auto apple_font = mac_cjk_font();
    const std::array<const char *, 2> kFontCandidates {apple_font.c_str(), "/System/Library/Fonts/PingFang.ttc"};
#else
    static constexpr std::array<const char *, 7> kFontCandidates {
      "C:\\Windows\\Fonts\\msyh.ttc",
      "C:\\Windows\\Fonts\\msyh.ttf",
      "C:\\Windows\\Fonts\\simhei.ttf",
      "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
      "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
      "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
      "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"
    };
#endif
    for (const char *path : kFontCandidates) {
      std::error_code ec;
      if (std::filesystem::exists(path, ec)) {
        ImFontConfig merge;
        merge.MergeMode = menu != nullptr;
        ImFont *f = io.Fonts->AddFontFromFileTTF(
          path,
          pixel_size,
          &merge,
          io.Fonts->GetGlyphRangesChineseSimplifiedCommon()
        );
        if (f != nullptr) {
          return;
        }
      }
    }
    if (!menu) {
      io.Fonts->AddFontDefault();
    }
  }

  inline ImVec4 to_imvec4(HudColorRgbaFloat c) noexcept {
    return ImVec4(c.r, c.g, c.b, c.a);
  }

  inline void apply_stitch_hud_style(const ImGuiStageHud &hud, uint32_t win_w) {
    const VibeHudTheme theme = hud.calibrated_active_theme();
    const VibeHudStyleMetrics m = hud.scaled_style_metrics(win_w);
    ImGuiStyle &style = ImGui::GetStyle();
    style.WindowRounding = m.window_rounding;
    style.ChildRounding = m.child_rounding;
    style.FrameRounding = m.frame_rounding;
    style.PopupRounding = m.popup_rounding;
    style.WindowBorderSize = m.window_border_size;
    style.FrameBorderSize = m.frame_border_size;
    style.WindowPadding = ImVec2(m.window_padding.x, m.window_padding.y);
    style.FramePadding = ImVec2(m.frame_padding.x, m.frame_padding.y);
    style.ItemSpacing = ImVec2(m.item_spacing.x, m.item_spacing.y);

    style.Colors[ImGuiCol_WindowBg] = to_imvec4(theme.window_bg);
    style.Colors[ImGuiCol_ChildBg] = to_imvec4(theme.card_bg);
    style.Colors[ImGuiCol_Border] = to_imvec4(theme.border);
    style.Colors[ImGuiCol_Text] = to_imvec4(theme.text);
    style.Colors[ImGuiCol_TextDisabled] = to_imvec4(theme.text_muted);
    style.Colors[ImGuiCol_Button] = to_imvec4(theme.control_bg);
    style.Colors[ImGuiCol_ButtonHovered] = to_imvec4(theme.control_hover);
    style.Colors[ImGuiCol_ButtonActive] = to_imvec4(theme.control_hover);
    style.Colors[ImGuiCol_FrameBg] = to_imvec4(theme.control_bg);
    style.Colors[ImGuiCol_FrameBgHovered] = to_imvec4(theme.control_hover);
    const auto tint = [&](float alpha) {
      auto c = to_imvec4(theme.primary);
      c.w = alpha;
      return c;
    };
    style.Colors[ImGuiCol_PopupBg] = to_imvec4(theme.card_bg);
    style.Colors[ImGuiCol_TitleBg] = to_imvec4(theme.card_bg);
    style.Colors[ImGuiCol_TitleBgActive] = to_imvec4(theme.control_hover);
    style.Colors[ImGuiCol_FrameBgActive] = tint(.18f);
    style.Colors[ImGuiCol_Header] = tint(.12f);
    style.Colors[ImGuiCol_HeaderHovered] = tint(.19f);
    style.Colors[ImGuiCol_HeaderActive] = tint(.25f);
    style.Colors[ImGuiCol_Separator] = to_imvec4(theme.border);
    style.Colors[ImGuiCol_CheckMark] = tint(1);
    style.Colors[ImGuiCol_SliderGrab] = tint(.85f);
    style.Colors[ImGuiCol_SliderGrabActive] = to_imvec4(theme.secondary);
    style.Colors[ImGuiCol_TextSelectedBg] = tint(.26f);
    style.Colors[ImGuiCol_ScrollbarBg] = to_imvec4(theme.control_bg);
    style.Colors[ImGuiCol_ScrollbarGrab] = to_imvec4(theme.border);
    style.Colors[ImGuiCol_ScrollbarGrabHovered] = to_imvec4(theme.text_muted);
    style.Colors[ImGuiCol_ScrollbarGrabActive] = tint(.76f);
    style.Colors[ImGuiCol_SeparatorHovered] = tint(.85f);
    style.Colors[ImGuiCol_SeparatorActive] = tint(1);
    style.PopupBorderSize = 1;
  }

  inline void draw_connection_status(const ImGuiStageHud &hud, int width, int height, int retry_seconds, bool stalled, bool restoring, bool retrying, bool updating, StageDisplayTransition::Phase display) {
    const auto theme = hud.calibrated_active_theme();
    const auto metrics = hud.scaled_style_metrics(static_cast<uint32_t>(width));
    const float unit = ImGui::GetFontSize();
    const bool recovery = retry_seconds > 0 || stalled || restoring;
    const char *detail = stalled ? ::vv::ui::network_wait() : retrying ? ::vv::ui::refreshing() :
                                                            restoring  ? ::vv::ui::resuming() :
                                                                         ::vv::ui::first_frame();
    ImGui::SetNextWindowPos(ImVec2(width * 0.5f, height * 0.5f), ImGuiCond_Always, ImVec2(0.5f, 0.5f));
    ImGui::PushStyleVar(ImGuiStyleVar_WindowRounding, metrics.child_rounding);
    ImGui::PushStyleColor(ImGuiCol_WindowBg, to_imvec4(theme.card_bg));
    if (ImGui::Begin("##connection_status", nullptr, ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_AlwaysAutoResize | ImGuiWindowFlags_NoInputs | ImGuiWindowFlags_NoFocusOnAppearing | ImGuiWindowFlags_NoSavedSettings)) {
      auto pos = ImGui::GetCursorScreenPos();
      const ImVec2 center(pos.x + unit * 0.75f, pos.y + unit * 1.2f);
      auto tint = to_imvec4(theme.primary);
      auto *draw = ImGui::GetWindowDrawList();
      draw->PathArcTo(center, unit * 0.6f, -1.4f, 3.5f, 24);
      draw->PathStroke(ImGui::GetColorU32(tint), 0, unit * 0.16f);
      ImGui::Dummy(ImVec2(unit * 1.5f, unit * 2.4f));
      ImGui::SameLine();
      ImGui::BeginGroup();
      ImGui::TextUnformatted(updating ? ::vv::ui::host_update() : stalled || retry_seconds > 0               ? ::vv::ui::reconnect() :
                                                                display == StageDisplayTransition::Switching ? ::vv::ui::switching_display() :
                                                                recovery                                     ? ::vv::ui::reconnect() :
                                                                                                               ::vv::ui::connecting());
      if (updating) {
        ImGui::TextDisabled(::vv::ui::await_restart(), retry_seconds);
      } else if (retry_seconds > 0) {
        ImGui::TextDisabled(::vv::ui::rebuild_session(), retry_seconds);
      } else if (!stalled && display == StageDisplayTransition::Creating) {
        ImGui::TextDisabled(::vv::ui::creating_display());
      } else if (!stalled && display == StageDisplayTransition::Switching) {
        ImGui::TextDisabled(::vv::ui::switch_display());
      } else {
        ImGui::TextDisabled("%s", detail);
      }
      ImGui::EndGroup();
      ImGui::Spacing();
      ImGui::TextDisabled(::vv::ui::quit_hint());
    }
    ImGui::End();
    ImGui::PopStyleColor();
    ImGui::PopStyleVar();
  }
}  // namespace vibe::stage
