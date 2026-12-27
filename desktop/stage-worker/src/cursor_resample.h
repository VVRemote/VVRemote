#pragma once

#include <algorithm>
#include <array>
#include <cstdint>
#include <span>
#include <vector>

namespace vibe::cursor {
  inline constexpr int max_side = 256;

  namespace detail {
    // Exact box coverage for reduction, pixel-centred linear reconstruction
    // for enlargement. Each axis sums to at most 256, so even R*A*X*Y fits
    // in an unsigned 32-bit accumulator for a 256x256 cursor.
    struct Footprint {
      int first = 0, last = 0;
      unsigned left = 0, middle = 0, right = 0;

      unsigned weight(int i) const {
        return i == first ? left : i == last ? right :
                                               middle;
      }
    };

    inline Footprint sample(int i, int src, int dst) {
      if (src >= dst) {
        const int lo = i * src, hi = lo + src;
        const int a = lo / dst, b = (hi - 1) / dst;
        return {a, b, unsigned(std::min(hi, (a + 1) * dst) - lo), unsigned(dst), unsigned(hi - b * dst)};
      }
      const int centre = std::max(0, (2 * i + 1) * src - dst);
      const int a = centre / (2 * dst);
      if (a >= src - 1) {
        return {src - 1, src - 1, 256, 0, 0};
      }
      const unsigned f = unsigned(((centre % (2 * dst)) * 256 + dst) / (2 * dst));
      return {a, a + 1, 256 - f, 0, f};
    }
  }  // namespace detail

  // Source and destination are distinct straight-alpha buffers. Premultiply
  // during filtering so invisible RGB never darkens or tints the visible edge.
  inline bool resize(std::span<const uint8_t> pixels, int w, int h, int tw, int th, std::vector<uint8_t> &result) {
    if (std::min({w, h, tw, th}) < 1 || std::max({w, h, tw, th}) > max_side ||
        pixels.size() != size_t(w * h * 4) || pixels.data() == result.data()) {
      return false;
    }
    if (w == tw && h == th) {
      result.assign(pixels.begin(), pixels.end());
      return true;
    }
    std::array<detail::Footprint, max_side> columns;
    for (int x = 0; x < tw; ++x) {
      columns[x] = detail::sample(x, w, tw);
    }
    const unsigned divisor = unsigned(w >= tw ? w : 256) * unsigned(h >= th ? h : 256);
    result.resize(size_t(tw * th * 4));
    auto *dst = result.data();
    for (int y = 0; y < th; ++y) {
      const auto row = detail::sample(y, h, th);
      for (int x = 0; x < tw; ++x, dst += 4) {
        const auto &col = columns[x];
        uint32_t red = 0, green = 0, blue = 0, alpha = 0;
        for (int j = row.first; j <= row.last; ++j) {
          const unsigned wy = row.weight(j);
          const auto *p = pixels.data() + (j * w + col.first) * 4;
          for (int i = col.first; i <= col.last; ++i, p += 4) {
            if (!p[3]) {
              continue;
            }
            const uint32_t a = wy * col.weight(i) * p[3];
            alpha += a;
            red += a * p[0];
            green += a * p[1];
            blue += a * p[2];
          }
        }
        dst[3] = uint8_t((alpha + divisor / 2) / divisor);
        if (dst[3]) {
          dst[0] = uint8_t((red + alpha / 2) / alpha);
          dst[1] = uint8_t((green + alpha / 2) / alpha);
          dst[2] = uint8_t((blue + alpha / 2) / alpha);
        } else {
          dst[0] = dst[1] = dst[2] = 0;
        }
      }
    }
    return true;
  }
}  // namespace vibe::cursor
