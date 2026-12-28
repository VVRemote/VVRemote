/**
 * @file src/platform/windows/vsp_dxgi_cursor_bridge.h
 * @brief Zero-UB DXGI Desktop Duplication pointer-shape to VSP/1 `vibe_server_push_cursor_shape` bridge (< 140 lines):
 *        - Converts `DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR` (`BGRA` -> `RGBA`), `MASKED_COLOR`, and `MONOCHROME`
 *          AND/XOR bitmasks into tightly packed `RGBA8888` (`width * height * 4`), hashes with 64-bit FNV-1a,
 *          and forwards to `VspHostCoordinator::instance().on_cursor_shape(...)` when VSP/1 is active.
 */
#pragma once

#include <cstddef>
#include <cstdint>
#include <optional>
#include <vector>

#include "src/vsp_host_coordinator.h"

namespace platf::dxgi {

  inline constexpr uint32_t kDxgiPtrTypeMonochrome = 1U;
  inline constexpr uint32_t kDxgiPtrTypeColor = 2U;
  inline constexpr uint32_t kDxgiPtrTypeMaskedColor = 4U;

  [[nodiscard]] inline bool should_forward_dxgi_pointer_update(
    uint32_t pointer_shape_buffer_size,
    bool mouse_updated,
    bool visible,
    const std::optional<bool> &last_forwarded_visible
  ) noexcept {
    if (pointer_shape_buffer_size > 0U) {
      return true;
    }
    if (!mouse_updated) {
      return false;
    }
    return !last_forwarded_visible.has_value() || *last_forwarded_visible != visible;
  }

  [[nodiscard]] inline uint64_t fnv1a_cursor_rgba_hash(
    uint32_t w,
    uint32_t h,
    int32_t hot_x,
    int32_t hot_y,
    const uint8_t *rgba,
    std::size_t len
  ) noexcept {
    uint64_t hash = 14695981039346656037ULL;
    auto mix_u32 = [&](uint32_t v) noexcept {
      for (int i = 0; i < 4; ++i) {
        hash ^= static_cast<uint8_t>((v >> (i * 8)) & 0xFFU);
        hash *= 1099511628211ULL;
      }
    };
    mix_u32(w);
    mix_u32(h);
    mix_u32(static_cast<uint32_t>(hot_x));
    mix_u32(static_cast<uint32_t>(hot_y));
    for (std::size_t i = 0; i < len; ++i) {
      hash ^= rgba[i];
      hash *= 1099511628211ULL;
    }
    return (hash == 0ULL) ? 1ULL : hash;
  }

  inline bool forward_dxgi_pointer_shape_to_vsp(
    uint32_t dxgi_type,
    uint32_t raw_width,
    uint32_t raw_height,
    uint32_t pitch,
    int32_t hotspot_x,
    int32_t hotspot_y,
    const uint8_t *buf,
    std::size_t buf_len,
    bool visible
  ) noexcept {
    auto &coord = vibe::coordinator::VspHostCoordinator::instance();
    if (!coord.is_active()) {
      return false;
    }
    if (!visible) {
      return coord.on_cursor_shape(0ULL, VSP_CURSOR_KIND_HIDDEN, false, 0U, 0U, 0, 0, nullptr, 0U);
    }
    const uint32_t out_h = (dxgi_type == kDxgiPtrTypeMonochrome) ? (raw_height / 2U) : raw_height;
    if (!buf || raw_width == 0U || out_h == 0U || raw_width > 256U || out_h > 256U || pitch == 0U) {
      return false;
    }

    try {
      std::vector<uint8_t> rgba(static_cast<std::size_t>(raw_width) * out_h * 4U, 0U);
      if (dxgi_type == kDxgiPtrTypeColor || dxgi_type == kDxgiPtrTypeMaskedColor) {
        const std::size_t needed = static_cast<std::size_t>(out_h - 1U) * pitch + static_cast<std::size_t>(raw_width) * 4U;
        if (buf_len < needed) return false;
        for (uint32_t y = 0; y < out_h; ++y) {
          const uint8_t *row = buf + static_cast<std::size_t>(y) * pitch;
          uint8_t *dst = rgba.data() + static_cast<std::size_t>(y) * raw_width * 4U;
          for (uint32_t x = 0; x < raw_width; ++x) {
            uint8_t b = row[x * 4U + 0U];
            uint8_t g = row[x * 4U + 1U];
            uint8_t r = row[x * 4U + 2U];
            const uint8_t a = (dxgi_type == kDxgiPtrTypeMaskedColor)
                                ? ((row[x * 4U + 3U] == 0xFFU) ? ((r | g | b) ? 0xFFU : 0x00U) : 0xFFU)
                                : row[x * 4U + 3U];
            if (dxgi_type == kDxgiPtrTypeColor) {
              if (a == 0U) {
                r = g = b = 0U;
              } else if (a < 255U) {
                const uint32_t ua = a;
                r = static_cast<uint8_t>((std::min)(255U, (static_cast<uint32_t>(r) * 255U + ua / 2U) / ua));
                g = static_cast<uint8_t>((std::min)(255U, (static_cast<uint32_t>(g) * 255U + ua / 2U) / ua));
                b = static_cast<uint8_t>((std::min)(255U, (static_cast<uint32_t>(b) * 255U + ua / 2U) / ua));
              }
            }
            dst[x * 4U + 0U] = r;
            dst[x * 4U + 1U] = g;
            dst[x * 4U + 2U] = b;
            dst[x * 4U + 3U] = a;
          }
        }
      } else if (dxgi_type == kDxgiPtrTypeMonochrome) {
        const std::size_t needed = static_cast<std::size_t>(out_h * 2U) * pitch;
        if (buf_len < needed) return false;
        for (uint32_t y = 0; y < out_h; ++y) {
          const uint8_t *and_row = buf + static_cast<std::size_t>(y) * pitch;
          const uint8_t *xor_row = buf + static_cast<std::size_t>(y + out_h) * pitch;
          uint8_t *dst = rgba.data() + static_cast<std::size_t>(y) * raw_width * 4U;
          for (uint32_t x = 0; x < raw_width; ++x) {
            const uint32_t byte_i = x / 8U;
            const uint8_t bit_m = static_cast<uint8_t>(1U << (7U - (x & 7U)));
            if (byte_i >= pitch) break;
            const bool and_b = (and_row[byte_i] & bit_m) != 0;
            const bool xor_b = (xor_row[byte_i] & bit_m) != 0;
            const uint8_t lum = xor_b ? 0xFFU : 0x00U;
            const uint8_t alpha = (!and_b) ? 0xFFU : (xor_b ? 0xC0U : 0x00U);
            dst[x * 4U + 0U] = lum;
            dst[x * 4U + 1U] = lum;
            dst[x * 4U + 2U] = lum;
            dst[x * 4U + 3U] = alpha;
          }
        }
      } else {
        return false;
      }

      const uint64_t h64 = fnv1a_cursor_rgba_hash(raw_width, out_h, hotspot_x, hotspot_y, rgba.data(), rgba.size());
      return coord.on_cursor_shape(
        h64, VSP_CURSOR_KIND_CUSTOM_RGBA, true, raw_width, out_h, hotspot_x, hotspot_y, rgba.data(), rgba.size()
      );
    } catch (...) {
      return false;
    }
  }

}  // namespace platf::dxgi
