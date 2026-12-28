#pragma once

#include "fixed_center.h"
#include <algorithm>
#include <cmath>
#include <cstdint>
#include <vector>

namespace vibe::stage {
  // Called only by the PNG writer. The outer margins of fixed-center video
  // need the same inverse projection as the presenter, not a uniform resize.
  inline bool screenshot_unproject(std::vector<uint8_t> &rgba, uint32_t coded_w, uint32_t coded_h,
                                   uint32_t logical_w, uint32_t logical_h) {
    const auto valid = [](uint32_t logical, uint32_t coded) {
      return logical >= 160 && logical <= 8192 && !(logical & 1U) &&
             video::FixedAxis{logical}.coded() == coded;
    };
    if (!valid(logical_w, coded_w) || !valid(logical_h, coded_h) ||
        rgba.size() != size_t(coded_w) * coded_h * 4) return false;

    struct Sample { unsigned a, b; float blend; };
    const auto table = [](uint32_t logical) {
      const video::FixedAxis axis {logical};
      const auto last = axis.coded() - 1;
      std::vector<Sample> samples(logical);
      for (unsigned i = 0; i < logical; ++i) {
        const double source = std::clamp(axis.encode(i + .5) - .5, 0., double(last));
        const auto left = static_cast<unsigned>(source);
        samples[i] = {left, std::min(left + 1, last), float(source - left)};
      }
      return samples;
    };
    const auto columns = table(logical_w), rows = table(logical_h);
    std::vector<uint8_t> result(size_t(logical_w) * logical_h * 4);
    auto *out = result.data();
    for (const auto y : rows) {
      const auto *top = rgba.data() + size_t(y.a) * coded_w * 4;
      const auto *bottom = rgba.data() + size_t(y.b) * coded_w * 4;
      for (const auto x : columns) {
        for (unsigned c = 0; c < 4; ++c) {
          const auto a = x.a * 4 + c, b = x.b * 4 + c;
          const float upper = top[a] + x.blend * (top[b] - top[a]);
          const float lower = bottom[a] + x.blend * (bottom[b] - bottom[a]);
          *out++ = static_cast<uint8_t>(std::lround(upper + y.blend * (lower - upper)));
        }
      }
    }
    rgba.swap(result);
    return true;
  }
}
