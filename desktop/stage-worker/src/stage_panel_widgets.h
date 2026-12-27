#pragma once
#if defined(VIBE_HAS_DEAR_IMGUI)
  #include "stage_hud_style.h"
  #include "stage_theme_menu.h"

  #include <algorithm>
  #include <cmath>
  #include <initializer_list>

namespace vibe::stage::panel {
  enum class Icon {
    Controls,
    Signal,
    Keys,
    Keyboard,
    Desktop,
    Windows,
    Sound,
    Mute,
    Expand,
    Restore,
    Fit,
    Stretch,
    Theme,
    Close,
    Disconnect
  };

  // Single-color strokes in the same ImGui draw list as the image. No font
  // icons, extra textures, or second window on the video path.
  inline void glyph(Icon icon, ImVec2 center, float side, ImU32 ink, HudThemeMode mode) {
    auto &dl = *ImGui::GetWindowDrawList();
    const float s = side / 24.f, w = std::max(1.5f, s * 1.8f);
    center = {std::round(center.x), std::round(center.y)};
    auto at = [&](float x, float y) {
      return ImVec2(center.x + (x - 12) * s, center.y + (y - 12) * s);
    };
    // AddLine and AddRect apply a half-pixel offset, while arcs do not.
    // Build each contour on one grid and join corners in a single stroke.
    auto stroke = [&](std::initializer_list<ImVec2> points, bool closed = false) {
      dl.AddPolyline(points.begin(), int(points.size()), ink, closed ? ImDrawFlags_Closed : 0, w);
    };
    auto line = [&](float a, float b, float c, float d) {
      stroke({at(a, b), at(c, d)});
    };
    auto rect = [&](float a, float b, float c, float d, float radius = 2.f) {
      dl.PathRect(at(a, b), at(c, d), radius * s);
      dl.PathStroke(ink, ImDrawFlags_Closed, w);
    };
    switch (icon) {
      case Icon::Controls:
        for (int i = 0; i < 3; ++i) {
          const float x = i == 1 ? 16.f : 8.f, y = 5.f + 7 * i;
          line(3, y, x - 2, y);
          line(x + 2, y, 21, y);
          dl.AddCircle(at(x, y), 2 * s, ink, 14, w);
        }
        break;
      case Icon::Signal:
        for (float i : {0.f, 1.f, 2.f, 3.f}) {
          dl.AddRectFilled(at(3 + 5 * i, 16 - 4 * i), at(6 + 5 * i, 21), ink, s);
        }
        break;
      case Icon::Keys:
        {
          constexpr float q = 1.57079633f;
          dl.PathArcTo(at(5.5f, 5.5f), 3 * s, q, 4 * q, 16);
          dl.PathArcTo(at(5.5f, 18.5f), 3 * s, 0, 3 * q, 16);
          dl.PathArcTo(at(18.5f, 18.5f), 3 * s, 3 * q, 6 * q, 16);
          dl.PathArcTo(at(18.5f, 5.5f), 3 * s, 2 * q, 5 * q, 16);
          dl.PathStroke(ink, ImDrawFlags_Closed, w);
          break;
        }
      case Icon::Keyboard:
        rect(1, 5, 23, 19);
        for (float y : {9.f, 12.f}) {
          for (float x = 5; x < 22; x += 4) {
            dl.AddCircleFilled(at(x, y), s, ink);
          }
        }
        line(8, 16, 16, 16);
        break;
      case Icon::Desktop:
        rect(2, 4, 22, 17);
        line(12, 17, 12, 21);
        line(7, 21, 17, 21);
        break;
      case Icon::Windows:
        rect(2, 8, 17, 21);
        line(2, 12, 17, 12);
        stroke({at(7, 5), at(7, 3), at(22, 3), at(22, 16), at(20, 16)});
        break;
      case Icon::Mute:
      case Icon::Sound:
        stroke({at(2, 9), at(6, 9), at(12, 4), at(12, 20), at(6, 15), at(2, 15)}, true);
        if (icon == Icon::Mute) {
          line(16, 9, 22, 15);
          line(16, 15, 22, 9);
        } else {
          for (float r : {5.f, 9.f}) {
            dl.PathArcTo(at(12, 12), r * s, -.78f, .78f, 10);
            dl.PathStroke(ink, 0, w);
          }
        }
        break;
      case Icon::Expand:
      case Icon::Restore:
        for (float x : {-1.f, 1.f}) {
          for (float y : {-1.f, 1.f}) {
            const bool outer = icon == Icon::Expand;
            const float a = 12 + x * (outer ? 9 : 4), b = 12 + y * (outer ? 9 : 4);
            const float span = outer ? -6.f : 5.f;
            stroke({at(a + span * x, b), at(a, b), at(a, b + span * y)});
          }
        }
        break;
      case Icon::Fit:
      case Icon::Stretch:
        rect(2, 4, 22, 20);
        if (icon == Icon::Fit) {
          rect(7, 7, 17, 17, 1.f);
        } else {
          line(6, 12, 18, 12);
          stroke({at(9, 9), at(6, 12), at(9, 15)});
          stroke({at(15, 9), at(18, 12), at(15, 15)});
        }
        break;
      case Icon::Theme:
        draw_theme_glyph(dl, mode, center, side * .86f, ink);
        break;
      case Icon::Close:
        line(6, 6, 18, 18);
        line(18, 6, 6, 18);
        break;
      case Icon::Disconnect:
        stroke({at(11, 3), at(3, 3), at(3, 21), at(11, 21)});
        line(9, 12, 21, 12);
        stroke({at(16, 7), at(21, 12), at(16, 17)});
        break;
    }
  }

  struct RouteBadge {
    const char *label;
    bool connected;

    float width(float room) const {
      const float f = ImGui::GetFontSize();
      const float natural = ImGui::CalcTextSize(label).x + 1.85f * f;
      return natural <= room ? natural : (room >= 1.75f * f ? 1.75f * f : 0.f);
    }

    // A single hit target at both densities, independent of the current page.
    bool draw(const VibeHudTheme &theme, float w) const {
      if (w <= 0.f) {
        return false;
      }
      const float f = ImGui::GetFontSize();
      const auto pos = ImGui::GetCursorScreenPos();
      const bool clicked = ImGui::InvisibleButton("##route", {w, 2.35f * f});
      const bool hovered = ImGui::IsItemHovered();
      auto bg = to_imvec4(connected ? theme.secondary : theme.text_muted);
      const auto ink = ImGui::GetColorU32(bg);
      bg.w = ImGui::IsItemActive() ? .25f : hovered ? .19f :
                                                      .11f;
      const float y = std::round(pos.y + 1.175f * f);
      const bool compact = w < 1.85f * f;
      auto &dl = *ImGui::GetWindowDrawList();
      dl.AddRectFilled({pos.x, y - .875f * f}, {pos.x + w, y + .875f * f}, ImGui::GetColorU32(bg), f);
      dl.AddCircleFilled({pos.x + (compact ? w * .5f : .65f * f), y}, .18f * f, ink);
      if (!compact) {
        dl.AddText({std::round(pos.x + 1.15f * f), std::round(y - .5f * f)}, ink, label);
      }
      if (hovered) {
        ImGui::SetTooltip("%s · %s", vv::ui::session_network(), label);
      }
      return clicked;
    }
  };

  inline bool tile(Icon icon, const char *label, float width, const VibeHudTheme &theme, bool selected = false, bool compact = false, HudThemeMode mode = HudThemeMode::System, bool rail = false) {
    const float f = ImGui::GetFontSize();
    const float height = (compact ? 2.35f : rail ? 3.45f :
                                                   3.8f) *
                         f;
    const auto p = ImGui::GetCursorScreenPos();
    ImGui::PushID(int(icon));
    const bool clicked = ImGui::InvisibleButton("##action", {std::max(1.f, width), height});
    const bool hover = ImGui::IsItemHovered();
    const bool danger = icon == Icon::Disconnect;
    auto foreground = to_imvec4(danger ? theme.error : selected ? theme.primary :
                                                                  theme.text);
    auto bg = to_imvec4(hover ? theme.control_hover : theme.control_bg);
    if (selected || danger) {
      bg = foreground;
      bg.w = hover ? .21f : .12f;
    }
    if (ImGui::IsItemActive()) {
      bg = to_imvec4(theme.border);
    }
    auto &draw = *ImGui::GetWindowDrawList();
    const ImVec2 end {p.x + width, p.y + height};
    if ((!compact && !rail) || selected || hover) {
      draw.AddRectFilled(p, end, ImGui::GetColorU32(bg), f * .55f);
    }
    if (!compact && !selected && !rail) {
      auto border = to_imvec4(theme.border);
      border.w = .55f;
      draw.AddRect(p, end, ImGui::GetColorU32(border), f * .55f);
    }
    const auto ink = ImGui::GetColorU32(foreground);
    glyph(icon, {p.x + width * .5f, p.y + (compact ? height * .5f : f * 1.12f)}, f * 1.36f, ink, mode);
    const auto size = ImGui::CalcTextSize(label);
    if (!compact) {
      const float font = std::min(f, std::floor(f * (width - .25f * f) / std::max(1.f, size.x)));
      if (font >= f * .62f) {
        draw.AddText(ImGui::GetFont(), font, {std::round(p.x + (width - size.x * font / f) * .5f), std::round(p.y + (rail ? 2.08f : 2.29f) * f)}, ink, label);
      }
    }
    if (hover) {
      ImGui::SetTooltip("%s", label);
    }
    ImGui::PopID();
    return clicked;
  }

  inline void section(const char *label) {
    ImGui::Spacing();
    ImGui::TextColored(ImGui::GetStyleColorVec4(ImGuiCol_CheckMark), "%s", label);
  }

  inline void metric(const char *label, const char *value) {
    ImGui::TextDisabled("%s", label);
    const float remaining = ImGui::GetContentRegionAvail().x - ImGui::CalcTextSize(label).x;
    const float width = ImGui::CalcTextSize(value).x;
    if (remaining > width + ImGui::GetStyle().ItemSpacing.x) {
      ImGui::SameLine(ImGui::GetCursorPosX() + ImGui::GetContentRegionAvail().x - width);
    }
    ImGui::TextUnformatted(value);
  }
}  // namespace vibe::stage::panel
#endif
