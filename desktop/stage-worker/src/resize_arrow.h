#pragma once

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <vector>

namespace vibe::cursor {
  // The host and both viewers use a common 32-pixel nominal cursor box.
  // Straight boundaries fall on pixel edges. Only the 45° tips need AA.
  struct ResizeArrow {
    struct Point { float x, y; };
    static constexpr Point direction(int kind) {
      constexpr float diagonal = .70710678118f;
      switch (kind) {
        case 6: return {0.f, 1.f};
        case 7: return {diagonal, diagonal};
        case 8: return {diagonal, -diagonal};
        default: return {1.f, 0.f};
      }
    }
    struct Shape {
      float tip, shoulder, shaft;
      [[nodiscard]] std::array<Point, 10> polygon() const {
        const float h = tip - shoulder;
        return {{{-tip,0}, {-shoulder,-h}, {-shoulder,-shaft}, {shoulder,-shaft},
                 {shoulder,-h}, {tip,0}, {shoulder,h}, {shoulder,shaft},
                 {-shoulder,shaft}, {-shoulder,h}}};
      }
      [[nodiscard]] float coverage(float x, float y) const {
        if (x < shoulder) return y < shaft ? 1.f : 0.f;
        // Exact coverage of a unit pixel cut by x + y = tip.
        const float d = tip - x - y;
        if (d >= 1.f) return 1.f;
        if (d <= -1.f) return 0.f;
        const float t = 1.f - std::abs(d);
        return d < 0 ? .5f*t*t : 1.f-.5f*t*t;
      }
      [[nodiscard]] bool contains(float x, float y) const {
        return x < shoulder ? y < shaft : x + y <= tip;
      }
    };
    Shape outer, inner;
    explicit ResizeArrow(int pixels, bool diagonal = false) {
      const float border = std::max(1.f, std::round(pixels / 40.f));
      // A 45-degree stem must span the diagonal of a pixel at its center.
      const float core = std::max(diagonal ? 1.5f : 1.f, std::round(pixels / 36.f));
      const float head = std::max(core + 2*border + 1, std::round(pixels * .15f));
      const float length = std::max(head + 3.f, std::round(pixels * .36f));
      outer = {length, length - head, core + border};
      inner = {length - 1.414214f*border, length - head + border, core};
    }
  };

  // Baked DDA cursors are rasterized only when their shape or DPI changes.
  inline void draw_resize_rgba(int kind, int pixels, std::vector<uint8_t> &rgba) {
    if (pixels < 1 || pixels > 256) { rgba.clear(); return; }
    const ResizeArrow arrow(pixels,kind >= 7);
    const auto axis = ResizeArrow::direction(kind);
    const int center = pixels / 2;
    rgba.resize(size_t(pixels) * pixels * 4);
    for (int y = 0; y < pixels; ++y) for (int x = 0; x < pixels; ++x) {
      const float dx = float(x - center) + .5f, dy = float(y - center) + .5f;
      float a = 0, fill = 0;
      if (kind <= 6) {
        const float u = std::abs(kind == 5 ? dx : dy);
        const float v = std::abs(kind == 5 ? dy : dx);
        a = arrow.outer.coverage(u,v);
        fill = arrow.inner.coverage(u,v);
      } else {
        // Supersample the diagonal shape once, never a scaled cursor bitmap.
        for (int sy = 0; sy < 4; ++sy) for (int sx = 0; sx < 4; ++sx) {
          const float x0 = dx + (sx-1.5f)*.25f, y0 = dy + (sy-1.5f)*.25f;
          const float u = std::abs(axis.x*x0 + axis.y*y0), v = std::abs(axis.x*y0 - axis.y*x0);
          a += arrow.outer.contains(u,v) ? .0625f : 0.f;
          fill += arrow.inner.contains(u,v) ? .0625f : 0.f;
        }
      }
      auto *p = rgba.data() + (y*pixels + x)*4;
      p[0] = p[1] = p[2] = a > 0 ? uint8_t(16.f + 239.f*std::min(1.f,fill/a) + .5f) : 0;
      p[3] = uint8_t(a*255.f + .5f);
    }
  }
}
