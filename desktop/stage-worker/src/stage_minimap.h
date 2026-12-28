#pragma once

#if defined(VIBE_HAS_DEAR_IMGUI)
  #include "stage_hud_style.h"
  #include "stage_viewport.h"

  #include <cstdio>
  #include <imgui.h>

namespace vibe::stage {

  class StageMinimap {
    MinimapLayout layout_ {};
    uint32_t buttons_ = 0;
    SDL_TouchID touch_ {};
    SDL_FingerID finger_ {};
    bool touching_ = false;
    bool left_ = false;

    bool contains(float x, float y) const {
      return layout_.box_w > 0 && x >= layout_.box_x && x <= layout_.box_x + layout_.box_w &&
             y >= layout_.box_y && y <= layout_.box_y + layout_.box_h;
    }

  public:
    void clear_layout() {
      layout_ = {};
    }

    bool hovered() const {
      if (!buttons_ && !layout_.box_w) {
        return false;
      }
      int x, y;
      SDL_GetMouseState(&x, &y);
      return buttons_ || contains(float(x), float(y));
    }

    // Capture the full gesture locally, including a release outside the map.
    // A drag that started on the host must keep going to the host.
    bool handle(const SDL_Event &ev, int w, int h, ViewportState &view, bool enabled) {
      if (ev.type == SDL_WINDOWEVENT && (ev.window.event == SDL_WINDOWEVENT_FOCUS_LOST ||
                                         ev.window.event == SDL_WINDOWEVENT_HIDDEN)) {
        buttons_ = 0;
        touching_ = false;
      }
      const auto pan = [&](float x, float y) {
        if (enabled) {
          minimap_click_to_pan(x, y, layout_, view.pan_x, view.pan_y);
        }
      };
      if (!buttons_ && !touching_ && !layout_.box_w) {
        return false;
      }
      if (ev.type == SDL_MOUSEBUTTONDOWN || ev.type == SDL_MOUSEBUTTONUP) {
        if (ev.button.which == SDL_TOUCH_MOUSEID || !ev.button.button || ev.button.button > 32) {
          return false;
        }
        const uint32_t bit = 1U << (ev.button.button - 1);
        if (ev.type == SDL_MOUSEBUTTONUP) {
          const bool local = (buttons_ & bit) != 0;
          buttons_ &= ~bit;
          return local;
        }
        if (!buttons_ && (!enabled || !contains(float(ev.button.x), float(ev.button.y)))) {
          return false;
        }
        buttons_ |= bit;
        if (ev.button.button == SDL_BUTTON_LEFT) {
          pan(float(ev.button.x), float(ev.button.y));
        }
        if (ev.button.button == SDL_BUTTON_RIGHT) {
          left_ = !left_;
        }
        return true;
      }
      if (ev.type == SDL_MOUSEMOTION && ev.motion.which != SDL_TOUCH_MOUSEID) {
        if (buttons_ & SDL_BUTTON_LMASK) {
          pan(float(ev.motion.x), float(ev.motion.y));
        }
        return buttons_ || (enabled && contains(float(ev.motion.x), float(ev.motion.y)));
      }
      if (ev.type == SDL_MOUSEWHEEL) {
        return enabled && hovered();
      }
      if (ev.type == SDL_FINGERDOWN || ev.type == SDL_FINGERMOTION || ev.type == SDL_FINGERUP) {
        const auto &f = ev.tfinger;
        if (f.touchId == SDL_MOUSE_TOUCHID) {
          return false;
        }
        const float x = f.x * w, y = f.y * h;
        if (ev.type == SDL_FINGERDOWN && enabled && contains(x, y)) {
          if (touching_) {
            return true;
          }
          touch_ = f.touchId;
          finger_ = f.fingerId;
          touching_ = true;
        }
        if (!touching_ || touch_ != f.touchId || finger_ != f.fingerId) {
          return false;
        }
        if (ev.type == SDL_FINGERUP) {
          touching_ = false;
        } else if (std::isfinite(x) && std::isfinite(y)) {
          pan(x, y);
        }
        return true;
      }
      return false;
    }

    void draw(int win_w, int win_h, const ViewportRect &dst, const ViewportState &state, const VibeHudTheme &theme, float dpi_scale, bool enabled) {
      layout_ = enabled ? compute_minimap_layout(win_w, win_h, dst, dpi_scale) : MinimapLayout {};
      if (layout_.box_w <= 0) {
        return;
      }
      if (left_) {
        const float x = win_w - layout_.box_x - layout_.box_w;
        layout_.view_x += x - layout_.box_x;
        layout_.box_x = x;
      }
      auto *dl = ImGui::GetForegroundDrawList();
      const ImVec2 b0 {layout_.box_x, layout_.box_y};
      const ImVec2 b1 {layout_.box_x + layout_.box_w, layout_.box_y + layout_.box_h};
      const ImVec2 v0 {layout_.view_x, layout_.view_y};
      const ImVec2 v1 {layout_.view_x + layout_.view_w, layout_.view_y + layout_.view_h};

      auto accent = to_imvec4(theme.primary);
      auto fill = accent;
      fill.w = 0.24f;
      dl->AddRectFilled(b0, b1, ImGui::GetColorU32(to_imvec4(theme.card_bg)), 4.0f);
      dl->AddRect(b0, b1, ImGui::GetColorU32(to_imvec4(theme.border)), 4.0f, 0, 1.0f);
      dl->AddRectFilled(v0, v1, ImGui::GetColorU32(fill), 2.0f);
      dl->AddRect(v0, v1, ImGui::GetColorU32(accent), 2.0f, 0, 1.6f);

      char badge[24] {};
      if (state.mode == ViewportMode::Actual1to1) {
        std::snprintf(badge, sizeof(badge), "1:1");
      } else {
        std::snprintf(badge, sizeof(badge), "%d%%", state.zoom_percent);
      }
      dl->AddText({b0.x + 5.0f, b0.y + 3.0f}, ImGui::GetColorU32(to_imvec4(theme.text)), badge);
    }
  };
}  // namespace vibe::stage
#endif
