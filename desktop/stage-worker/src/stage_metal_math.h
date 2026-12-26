#pragma once

#include <algorithm>
#include <cstdint>

namespace vibe::stage::metal {
  // Columns of the row-vector Y'CbCr -> RGB matrix used by the vendored
  // vt_renderer.metal. Coefficients include the video range correction.
  struct ColorMatrix {
    float y_offset, c_offset;
    float y, red_v, green_u, green_v, blue_u;
  };
  constexpr ColorMatrix colors(bool bt709, bool full) {
    const float kr = bt709 ? .2126f : .299f;
    const float kb = bt709 ? .0722f : .114f;
    const float kg = 1.f - kr - kb;
    const float scale = full ? 1.f : 255.f/224;
    const float red = 2.f * (1.f - kr) * scale;
    const float blue = 2.f * (1.f - kb) * scale;
    return {full ? 0.f : 16.f/255, 128.f/255,
            full ? 1.f : 255.f/219, red, -kb*blue/kg, -kr*red/kg, blue};
  }

  // macOS exposes logical points to SDL input and backing pixels to Metal.
  // Clamp 5K/6K modes proportionally to the current stream editor's limits.
  inline bool stream_size(uint32_t pixels_w, uint32_t pixels_h, uint32_t &w, uint32_t &h) {
    const auto side = std::max({4096U,pixels_w,pixels_h});
    const auto u = uint32_t(uint64_t(pixels_w)*4096/side) & ~1U;
    const auto v = uint32_t(uint64_t(pixels_h)*4096/side) & ~1U;
    if (u < 320 || v < 240) return false;
    w=u; h=v;
    return true;
  }
}
