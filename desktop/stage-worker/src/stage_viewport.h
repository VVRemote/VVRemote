#pragma once

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <string>

#if defined(VIBE_HAS_SDL2)
#ifndef SDL_MAIN_HANDLED
  #define SDL_MAIN_HANDLED
#endif
#include <SDL.h>
#endif

namespace vibe::stage {

  enum class ViewportMode : uint8_t {
    Fit = 0,
    Actual1to1 = 1,
    Stretch = 2,
    Custom = 3,
  };

  struct ViewportState {
    ViewportMode mode = ViewportMode::Fit;
    int zoom_percent = 100;
    float pan_x = 0.5f;
    float pan_y = 0.5f;

    void clamp() noexcept {
      zoom_percent = std::clamp(zoom_percent, 50, 200);
      pan_x = std::clamp(pan_x, 0.0f, 1.0f);
      pan_y = std::clamp(pan_y, 0.0f, 1.0f);
    }

    void reset_pan() noexcept {
      pan_x = 0.5f;
      pan_y = 0.5f;
    }
  };

  struct ViewportRect {
    int x = 0;
    int y = 0;
    int w = 1;
    int h = 1;
  };

  struct MinimapLayout {
    float box_x = 0.0f;
    float box_y = 0.0f;
    float box_w = 0.0f;
    float box_h = 0.0f;
    float view_x = 0.0f;
    float view_y = 0.0f;
    float view_w = 0.0f;
    float view_h = 0.0f;
  };

  inline ViewportMode parse_viewport_mode(const std::string &mode, bool legacy_stretch = false) noexcept {
    if (mode == "actual" || mode == "1:1") return ViewportMode::Actual1to1;
    if (mode == "stretch") return ViewportMode::Stretch;
    if (mode == "custom") return ViewportMode::Custom;
    if (mode == "fit") return ViewportMode::Fit;
    return legacy_stretch ? ViewportMode::Stretch : ViewportMode::Fit;
  }

  inline const char *viewport_mode_name(ViewportMode mode) noexcept {
    switch (mode) {
      case ViewportMode::Actual1to1: return "actual";
      case ViewportMode::Stretch: return "stretch";
      case ViewportMode::Custom: return "custom";
      case ViewportMode::Fit:
      default: return "fit";
    }
  }

  inline ViewportRect compute_viewport_rect(
    int win_w, int win_h, uint32_t vid_w, uint32_t vid_h, const ViewportState &raw_state, float pixels_per_unit = 1.f
  ) noexcept {
    const int safe_w = std::max(1, win_w);
    const int safe_h = std::max(1, win_h);
    if (!vid_w || !vid_h || win_w < 1 || win_h < 1) {
      return ViewportRect {0, 0, safe_w, safe_h};
    }

    ViewportState state = raw_state;
    state.clamp();

    if (state.mode == ViewportMode::Stretch) {
      return ViewportRect {0, 0, safe_w, safe_h};
    }

    if (state.mode == ViewportMode::Fit) {
      const double win_aspect = static_cast<double>(safe_w) / static_cast<double>(safe_h);
      const double vid_aspect = static_cast<double>(vid_w) / static_cast<double>(vid_h);
      if (win_aspect > vid_aspect) {
        const int draw_h = safe_h;
        const int draw_w = std::max(1, static_cast<int>(std::lround(draw_h * vid_aspect)));
        return ViewportRect {(safe_w - draw_w) / 2, 0, draw_w, draw_h};
      }
      const int draw_w = safe_w;
      const int draw_h = std::max(1, static_cast<int>(std::lround(draw_w / vid_aspect)));
      return ViewportRect {0, (safe_h - draw_h) / 2, draw_w, draw_h};
    }

    // SDL uses points on Retina displays. Zoom is measured in output pixels.
    const double scale = (state.mode == ViewportMode::Actual1to1 ? 1. : state.zoom_percent / 100.) /
                         std::max(1.f, pixels_per_unit);
    const int draw_w = std::max(1, static_cast<int>(std::lround(static_cast<double>(vid_w) * scale)));
    const int draw_h = std::max(1, static_cast<int>(std::lround(static_cast<double>(vid_h) * scale)));

    const int x = draw_w <= safe_w
      ? (safe_w - draw_w) / 2
      : -static_cast<int>(std::lround(static_cast<double>(state.pan_x) * static_cast<double>(draw_w - safe_w)));
    const int y = draw_h <= safe_h
      ? (safe_h - draw_h) / 2
      : -static_cast<int>(std::lround(static_cast<double>(state.pan_y) * static_cast<double>(draw_h - safe_h)));

    return ViewportRect {x, y, draw_w, draw_h};
  }

  inline bool needs_minimap(int win_w, int win_h, const ViewportRect &dst) noexcept {
    return win_w > 0 && win_h > 0 && (dst.w > win_w || dst.h > win_h);
  }

  inline void map_window_to_remote_abs(
    int win_x, int win_y, const ViewportRect &dst, int32_t &out_x, int32_t &out_y
  ) noexcept {
    const double dw = static_cast<double>(std::max(1, dst.w));
    const double dh = static_cast<double>(std::max(1, dst.h));
    const double nx = std::clamp((double(win_x) - dst.x) / dw, 0.0, 1.0);
    const double ny = std::clamp((double(win_y) - dst.y) / dh, 0.0, 1.0);
    out_x = static_cast<int32_t>(std::lround(nx * 65535.0));
    out_y = static_cast<int32_t>(std::lround(ny * 65535.0));
  }

  inline bool clip_video_rects(
    int win_w, int win_h, uint32_t tex_w, uint32_t tex_h,
    const ViewportRect &dst, ViewportRect &out_src, ViewportRect &out_dst
  ) noexcept {
    if (win_w <= 0 || win_h <= 0 || tex_w == 0U || tex_h == 0U || dst.w <= 0 || dst.h <= 0) {
      return false;
    }
    const int x0 = std::max(0, dst.x);
    const int y0 = std::max(0, dst.y);
    const int x1 = std::min(win_w, dst.x + dst.w);
    const int y1 = std::min(win_h, dst.y + dst.h);
    if (x1 <= x0 || y1 <= y0) return false;

    out_dst = ViewportRect {x0, y0, x1 - x0, y1 - y0};
    const double u0 = static_cast<double>(x0 - dst.x) / static_cast<double>(dst.w);
    const double v0 = static_cast<double>(y0 - dst.y) / static_cast<double>(dst.h);
    const double u1 = static_cast<double>(x1 - dst.x) / static_cast<double>(dst.w);
    const double v1 = static_cast<double>(y1 - dst.y) / static_cast<double>(dst.h);

    const int sx0 = std::clamp(static_cast<int>(std::floor(u0 * static_cast<double>(tex_w))), 0, static_cast<int>(tex_w) - 1);
    const int sy0 = std::clamp(static_cast<int>(std::floor(v0 * static_cast<double>(tex_h))), 0, static_cast<int>(tex_h) - 1);
    const int sx1 = std::clamp(static_cast<int>(std::ceil(u1 * static_cast<double>(tex_w))), sx0 + 1, static_cast<int>(tex_w));
    const int sy1 = std::clamp(static_cast<int>(std::ceil(v1 * static_cast<double>(tex_h))), sy0 + 1, static_cast<int>(tex_h));
    out_src = ViewportRect {sx0, sy0, sx1 - sx0, sy1 - sy0};
    return true;
  }

  inline MinimapLayout compute_minimap_layout(
    int win_w, int win_h, const ViewportRect &dst, float dpi_scale = 1.0f
  ) noexcept {
    MinimapLayout out {};
    if (!needs_minimap(win_w, win_h, dst)) return out;
    const float s = std::clamp(dpi_scale, 0.75f, 3.0f);
    const float margin = 16.0f * s;
    const float max_w = std::min(184.0f * s, static_cast<float>(win_w) * 0.28f);
    const float max_h = std::min(116.0f * s, static_cast<float>(win_h) * 0.24f);
    const float aspect = static_cast<float>(dst.w) / static_cast<float>(std::max(1, dst.h));

    float box_w = max_w;
    float box_h = box_w / std::max(0.1f, aspect);
    if (box_h > max_h) {
      box_h = max_h;
      box_w = box_h * aspect;
    }
    box_w = std::max(48.0f, box_w);
    box_h = std::max(32.0f, box_h);

    out.box_w = box_w;
    out.box_h = box_h;
    out.box_x = std::max(margin, static_cast<float>(win_w) - margin - box_w);
    out.box_y = std::max(margin, static_cast<float>(win_h) - margin - box_h);

    const float vis_x0 = std::clamp(static_cast<float>(-dst.x) / static_cast<float>(dst.w), 0.0f, 1.0f);
    const float vis_y0 = std::clamp(static_cast<float>(-dst.y) / static_cast<float>(dst.h), 0.0f, 1.0f);
    const float vis_x1 = std::clamp(static_cast<float>(win_w - dst.x) / static_cast<float>(dst.w), 0.0f, 1.0f);
    const float vis_y1 = std::clamp(static_cast<float>(win_h - dst.y) / static_cast<float>(dst.h), 0.0f, 1.0f);

    out.view_x = out.box_x + vis_x0 * out.box_w;
    out.view_y = out.box_y + vis_y0 * out.box_h;
    out.view_w = std::max(4.0f, (vis_x1 - vis_x0) * out.box_w);
    out.view_h = std::max(4.0f, (vis_y1 - vis_y0) * out.box_h);
    out.view_x = std::min(out.view_x, out.box_x + out.box_w - out.view_w);
    out.view_y = std::min(out.view_y, out.box_y + out.box_h - out.view_h);
    return out;
  }

  inline void minimap_click_to_pan(
    float click_x, float click_y, const MinimapLayout &layout, float &pan_x, float &pan_y
  ) noexcept {
    if (layout.box_w <= 0.0f || layout.box_h <= 0.0f) return;
    const float travel_w = layout.box_w - layout.view_w;
    const float travel_h = layout.box_h - layout.view_h;
    if (travel_w > 0.5f) {
      const float target_left = click_x - layout.box_x - layout.view_w * 0.5f;
      pan_x = std::clamp(target_left / travel_w, 0.0f, 1.0f);
    } else {
      pan_x = 0.5f;
    }
    if (travel_h > 0.5f) {
      const float target_top = click_y - layout.box_y - layout.view_h * 0.5f;
      pan_y = std::clamp(target_top / travel_h, 0.0f, 1.0f);
    } else {
      pan_y = 0.5f;
    }
  }

#if defined(VIBE_HAS_SDL2)
  inline SDL_Rect to_sdl_rect(const ViewportRect &r) noexcept {
    return SDL_Rect {r.x, r.y, r.w, r.h};
  }

  inline ViewportRect from_sdl_rect(const SDL_Rect &r) noexcept {
    return ViewportRect {r.x, r.y, r.w, r.h};
  }
#endif

}  // namespace vibe::stage
