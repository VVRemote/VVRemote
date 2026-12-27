#pragma once

#include "fixed_center.h"

#include <array>

namespace vibe::stage {
  // SDL geometry and Metal share a projection. Each side is sampled
  // independently, leaving the full-resolution center in a single cell.
  struct InversePoint {
    float position, texel;
  };

  inline constexpr int inverse_segments = 64;
  inline constexpr int inverse_points = 2 * inverse_segments + 2;

  inline auto inverse_grid_axis(unsigned logical) {
    std::array<InversePoint, inverse_points> line {};
    const video::FixedAxis axis {logical};
    for (int i = 0; i < inverse_points; ++i) {
      const double z = double(std::min(i, inverse_points - 1 - i)) * axis.margin() / (2 * inverse_segments);
      const double t = i <= inverse_segments ? z : axis.coded() - z;
      line[i] = {float(axis.expand(t) / logical), float(t / axis.coded())};
    }
    return line;
  }

  template<class Vertex, class Index, class Build>
  void build_inverse_grid(unsigned w, unsigned h, std::vector<Vertex> &vertices, std::vector<Index> &indices, Build build) {
    constexpr int n = inverse_points;
    static_assert(n * n <= 65535 && sizeof(Index) >= 2);
    vertices.resize(n * n);
    indices.clear();
    indices.reserve(6 * (n - 1) * (n - 1));
    const auto x = inverse_grid_axis(w), y = inverse_grid_axis(h);
    for (int row = 0; row < n; ++row) {
      for (int col = 0; col < n; ++col) {
        const int k = row * n + col;
        vertices[k] = build(x[col], y[row]);
        if (col + 1 < n && row + 1 < n) {
          indices.insert(indices.end(), {Index(k), Index(k + 1), Index(k + n), Index(k + n), Index(k + 1), Index(k + n + 1)});
        }
      }
    }
  }
}  // namespace vibe::stage
