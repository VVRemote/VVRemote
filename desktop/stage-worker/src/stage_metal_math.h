#pragma once

#include <algorithm>
#include <cstdint>

namespace vibe::stage::metal {
  enum class ColorSpace : uint8_t {
    Bt601 = 0,
    Bt709 = 1,
    Bt2020 = 2,
  };

  // Columns of the row-vector Y'CbCr -> RGB matrix used by the vendored
  // vt_renderer.metal (`yuv * bitnessScaleFactor - offsets`).
  // For 10-bit P010 (`'x420'` / `'xf20'`), samples occupy MSB bits [15:6]
  // (`S << 6`, range `0..65472` over `R16Unorm` / `RG16Unorm` `65535`).
  struct ColorMatrix {
    float y_offset, c_offset;
    float y, red_v, green_u, green_v, blue_u;
  };

  constexpr ColorMatrix colors(ColorSpace space, bool full, bool ten_bit_msb = false) {
    const float kr = space == ColorSpace::Bt2020 ? .2627f
                                                 : (space == ColorSpace::Bt709 ? .2126f : .299f);
    const float kb = space == ColorSpace::Bt2020 ? .0593f
                                                 : (space == ColorSpace::Bt709 ? .0722f : .114f);
    const float kg = 1.f - kr - kb;
    const float y_off = full ? 0.f : (ten_bit_msb ? 4096.f / 65535.f : 16.f / 255.f);
    const float c_off = ten_bit_msb ? 32768.f / 65535.f : 128.f / 255.f;
    const float y_scale = full ? (ten_bit_msb ? 65535.f / 65472.f : 1.f)
                               : (ten_bit_msb ? 65535.f / 56064.f : 255.f / 219.f);
    const float c_scale = full ? (ten_bit_msb ? 65535.f / 65472.f : 1.f)
                               : (ten_bit_msb ? 65535.f / 57344.f : 255.f / 224.f);
    const float red = 2.f * (1.f - kr) * c_scale;
    const float blue = 2.f * (1.f - kb) * c_scale;
    return {y_off, c_off, y_scale, red, -kb * blue / kg, -kr * red / kg, blue};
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
