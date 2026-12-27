#pragma once
#if defined(VIBE_HAS_SDL2)
  #include <algorithm>
  #include <cmath>
  #include <cstdint>
  #include <SDL.h>

namespace vibe::stage::panel {
  struct Bounds {
    float x = 0, y = 0, w = 0, h = 0;

    bool contains(int px, int py) const {
      return px >= x && py >= y && px < x + w && py < y + h;
    }
  };

  class ToolbarHover {
    bool shown_ = false;
    uint32_t local_buttons_ = 0;

  public:
    bool shown() const {
      return shown_;
    }

    // Show only at the centre of the top edge. Retain the path between
    // that edge and the entire toolbar (including its expanded width).
    // A mouse press and its release always belong to the same surface.
    bool handle(const SDL_Event &ev, const Bounds &bar, int width, float dpi, bool allowed, bool expanded, bool remote_drag) {
      if (ev.type == SDL_WINDOWEVENT) {
        const auto event = ev.window.event;
        if (event == SDL_WINDOWEVENT_FOCUS_LOST || event == SDL_WINDOWEVENT_HIDDEN) {
          local_buttons_ = 0;
          shown_ = false;
        }
        if (event == SDL_WINDOWEVENT_LEAVE || event == SDL_WINDOWEVENT_SIZE_CHANGED) {
          shown_ = false;
        }
      }
      const bool enabled = allowed && !expanded && !remote_drag;
      if (!enabled) {
        shown_ = false;
      }
      if (ev.type == SDL_MOUSEMOTION) {
        const int x = ev.motion.x, y = ev.motion.y;
        const bool hot = y >= 0 && y <= 18.f * dpi &&
                         std::abs(x - width * .5f) <= std::min(140.f * dpi, width * .22f);
        const bool within_bar = x >= bar.x - 12.f * dpi && x <= bar.x + bar.w + 12.f * dpi &&
                                y >= 0 && y <= bar.y + bar.h + 12.f * dpi;
        shown_ = enabled && ((shown_ && local_buttons_) || (!ev.motion.state && (hot || (shown_ && within_bar))));
        return expanded || local_buttons_ || (shown_ && bar.contains(x, y));
      }
      if (ev.type == SDL_MOUSEBUTTONDOWN || ev.type == SDL_MOUSEBUTTONUP) {
        const uint32_t bit = ev.button.button && ev.button.button <= 32 ? 1U << (ev.button.button - 1) : 0;
        const bool local = expanded || (local_buttons_ & bit) ||
                           (shown_ && bar.contains(ev.button.x, ev.button.y));
        if (ev.type == SDL_MOUSEBUTTONDOWN && local) {
          local_buttons_ |= bit;
        }
        if (ev.type == SDL_MOUSEBUTTONUP) {
          local_buttons_ &= ~bit;
        }
        return local;
      }
      return expanded || (shown_ && ev.type == SDL_MOUSEWHEEL);
    }
  };
}  // namespace vibe::stage::panel
#endif
