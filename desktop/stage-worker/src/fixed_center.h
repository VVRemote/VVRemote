#pragma once

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <vector>

namespace vibe::video {
  // Coordinates are pixel edges. Each outer margin is encoded at half its
  // original length. A multiple of four keeps the center on the 4:2:0 grid.
  struct FixedAxis {
    unsigned logical;

    [[nodiscard]] constexpr unsigned margin() const noexcept {
      return ((logical * 3 + 20) / 40) * 4;
    }

    [[nodiscard]] constexpr unsigned coded() const noexcept {
      return logical - margin();
    }

    [[nodiscard]] double expand(double t) const noexcept {
      const double m = margin();
      if (t >= m * .5 && t <= coded() - m * .5) {
        return t + m * .5;
      }
      const bool left = t < m * .5;
      const double u = 2 * (left ? t : coded() - t) / m;
      const double pos = m * u * (1.25 - .25 * u * u);
      return left ? pos : logical - pos;
    }

    // Used only when constructing a lookup table, never per rendered frame.
    [[nodiscard]] double encode(double x) const noexcept {
      const double m = margin();
      if (x >= m && x <= logical - m) {
        return x - m * .5;
      }
      const bool left = x < m;
      const double edge = left ? x : logical - x;
      double low = 0, high = m * .5;
      for (unsigned i = 0; i < 28; ++i) {
        const double mid = (low + high) * .5;
        if (expand(mid) < edge) {
          low = mid;
        } else {
          high = mid;
        }
      }
      return left ? (low + high) * .5 : coded() - (low + high) * .5;
    }
  };

  struct SpatialTap {
    float first, second, mix, coverage;
  };

  struct SpatialAxis {
    unsigned logical, extent, offset, content;
    bool reverse = false;
    unsigned crop = 0;  // output pixels skipped at the near edge during local zoom
    bool linear = false;  // presenter receives an ordinary, uncompressed image
    bool operator==(const SpatialAxis &) const noexcept = default;

    [[nodiscard]] unsigned size() const noexcept {
      return reverse ? extent : FixedAxis {logical}.coded();
    }

    [[nodiscard]] bool valid() const noexcept {
      if (logical < 160 || logical > 8192 || (logical & 1) || !extent || extent > 16384 || !content) {
        return false;
      }
      if (!reverse) {
        return !crop && !linear && content <= logical && offset <= logical - content;
      }
      if (content <= extent) {
        return !crop && offset <= extent - content;
      }
      return !offset && content <= 16384 && crop <= content - extent;
    }

    // Two linearly filtered samples integrate up to four source pixels per
    // axis. The middle is exactly one native sample at a 1:1 viewport.
    [[nodiscard]] SpatialTap tap(unsigned i) const noexcept {
      const FixedAxis axis {logical};
      if (reverse) {
        if (i < offset || i + crop >= offset + content) {
          return {};
        }
        const double t = (i + crop - offset + .5) / content;
        const float u = float(linear ? t : axis.encode(t * logical) / axis.coded());
        return {u, u, 0, 1};
      }
      const double a = axis.expand(i), b = axis.expand(i + 1);
      const double left = std::max(a, double(offset)), right = std::min(b, double(offset + content));
      if (left >= right) {
        return {};
      }
      const float coverage = float((right - left) / (b - a));
      const double l = (left - offset) * extent / content, r = (right - offset) * extent / content;
      const int start = int(l);
      if (r > start + 4) {
        // Very large display-to-stream ratios use a bounded two-point filter.
        return {float((l * .75 + r * .25) / extent), float((l * .25 + r * .75) / extent), .5f, coverage};
      }
      const auto weight = [&](int j) {
        return std::max(0., std::min(r, j + 1.) - std::max(l, double(j)));
      };
      const double p = weight(start), q = weight(start + 1), s = weight(start + 2), t = weight(start + 3);
      return {float((start + .5 + q / (p + q)) / extent), float((start + 2.5 + (s + t > 0 ? t / (s + t) : 0)) / extent), float((s + t) / (r - l)), coverage};
    }

    [[nodiscard]] std::vector<SpatialTap> table() const {
      if (!valid()) {
        return {};
      }
      std::vector<SpatialTap> taps(size());
      for (unsigned i = 0; i < taps.size(); ++i) {
        taps[i] = tap(i);
      }
      return taps;
    }
  };
}  // namespace vibe::video
