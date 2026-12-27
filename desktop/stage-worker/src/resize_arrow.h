#pragma once

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <vector>

namespace vibe::cursor {
  inline constexpr int move_all = 0;  // Local four-way shape, never a wire ID.

  // Crisp pixel-snapped I-beam / Crosshair RGBA rasterizer (dark core + white halo)
  // replacing Windows' 1-bit monochrome XOR resources across all viewer versions.
  inline void draw_bar_cursor_rgba(bool ibeam, int pixels, std::vector<uint8_t> &rgba) {
    if (pixels < 1 || pixels > 256) {
      rgba.clear();
      return;
    }
    rgba.assign(size_t(pixels) * pixels * 4, 0);
    const int center = pixels / 2;
    const int stem = std::max(1, int(std::round(pixels / 32.f)));
    const int halo = std::max(1, int(std::round(pixels / 48.f)));
    const int span = std::max(4, int(std::round(pixels * (ibeam ? 0.31f : 0.34f))));
    const int cap = std::max(2, int(std::round(pixels * 0.125f)));
    const int lo = center - stem / 2, hi = lo + stem;
    auto fill_rect = [&](int l, int t, int r, int b, uint8_t rgb, uint8_t a) {
      l = std::clamp(l, 0, pixels);
      r = std::clamp(r, 0, pixels);
      t = std::clamp(t, 0, pixels);
      b = std::clamp(b, 0, pixels);
      for (int y = t; y < b; ++y) {
        auto *row = rgba.data() + size_t(y * pixels + l) * 4;
        for (int x = l; x < r; ++x, row += 4) {
          row[0] = row[1] = row[2] = rgb;
          row[3] = a;
        }
      }
    };
    auto paint = [&](int pad, uint8_t rgb, uint8_t a) {
      fill_rect(lo - pad, center - span - pad, hi + pad, center + span + pad, rgb, a);
      if (ibeam) {
        fill_rect(center - cap - pad, center - span - pad, center + cap + pad, center - span + stem + pad, rgb, a);
        fill_rect(center - cap - pad, center + span - stem - pad, center + cap + pad, center + span + pad, rgb, a);
      } else {
        fill_rect(center - span - pad, lo - pad, center + span + pad, hi + pad, rgb, a);
      }
    };
    paint(halo, 255, 245);
    paint(0, 16, 255);
  }

  // The host and both viewers use a common 32-pixel nominal cursor box.
  // Straight boundaries fall on pixel edges. Only the 45° tips need AA.
  struct ResizeArrow {
    struct Shape {
      float tip, shoulder, shaft;

      // A unit pixel spans [-1, 1] in x +/- y, with triangular area density.
      static float edge(float distance) {
        if (distance >= 1.f) {
          return 1.f;
        }
        if (distance <= -1.f) {
          return 0.f;
        }
        const float t = 1.f - std::abs(distance);
        return distance < 0 ? .5f * t * t : 1.f - .5f * t * t;
      }

      [[nodiscard]] float coverage(float x, float y) const {
        return x < shoulder ? (y < shaft ? 1.f : 0.f) : edge(tip - x - y);
      }

      // In screen coordinates the outside of a diagonal arrowhead is
      // axis-aligned. Snap it once and integrate the two sloping edges.
      [[nodiscard]] Shape diagonal() const {
        return {std::round(tip * .70710678f), std::round(shoulder * 1.41421356f), std::max(2.5f, std::round(shaft * 1.41421356f))};
      }

      [[nodiscard]] float angled(float u, float v, float corner) const {
        if (corner >= tip) {
          return 0.f;
        }
        return edge(std::max(u - shoulder, shaft - v));
      }
    };

    Shape outer, inner;

    explicit ResizeArrow(int pixels, bool diagonal = false) {
      const float border = std::max(1.f, std::round(pixels / 40.f));
      // A 45-degree stem must span the diagonal of a pixel at its center.
      const float core = std::max(diagonal ? 1.5f : 1.f, std::round(pixels / 36.f));
      const float head = std::max(core + 2 * border + 1, std::round(pixels * .15f));
      const float length = std::max(head + 3.f, std::round(pixels * .36f));
      outer = {length, length - head, core + border};
      inner = {length - 1.414214f * border, length - head + border, core};
    }
  };

  // Both desktop display paths rasterize only when the shape or size changes.
  inline void draw_resize_rgba(int kind, int pixels, std::vector<uint8_t> &rgba) {
    if (pixels < 1 || pixels > 256) {
      rgba.clear();
      return;
    }
    const ResizeArrow arrow(pixels, kind >= 7);
    const auto outline = arrow.outer.diagonal(), core = arrow.inner.diagonal();
    const int center = pixels / 2;
    rgba.resize(size_t(pixels) * pixels * 4);
    for (int y = 0; y < pixels; ++y) {
      for (int x = 0; x < pixels; ++x) {
        const float dx = float(x - center) + .5f, dy = float(y - center) + .5f;
        float a = 0, fill = 0;
        if (kind <= 6) {
          const float u = std::abs(kind == 6 ? dy : dx);
          const float v = std::abs(kind == 6 ? dx : dy);
          a = arrow.outer.coverage(u, v);
          fill = arrow.inner.coverage(u, v);
          if (kind == move_all) {
            a = std::max(a, arrow.outer.coverage(v, u));
            fill = std::max(fill, arrow.inner.coverage(v, u));
          }
        } else {
          const float along = std::abs(kind == 7 ? dx + dy : dx - dy);
          const float across = std::abs(kind == 7 ? dx - dy : dx + dy);
          const float corner = std::max(std::abs(dx), std::abs(dy));
          a = outline.angled(along, across, corner);
          fill = core.angled(along, across, corner);
        }
        auto *p = rgba.data() + (y * pixels + x) * 4;
        p[0] = p[1] = p[2] = a > 0 ? uint8_t(16.f + 239.f * std::min(1.f, fill / a) + .5f) : 0;
        p[3] = uint8_t(a * 255.f + .5f);
      }
    }
  }
}  // namespace vibe::cursor
