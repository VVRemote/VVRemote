#pragma once

#include "host_screen_capture.h"

#include <bit>
#include <cstring>

namespace vibe::host_daemon::x11 {
  // XDamage and XFixes use signed root coordinates. Keep the intersection
  // signed until it has been clipped to this monitor, then shift to local BGRA.
  inline DesktopRect clipped(const StreamViewport &v, int x, int y, int w, int h) noexcept {
    const int left = std::max(x, v.x), top = std::max(y, v.y);
    const int right = std::min(x + w, v.x + v.width), bottom = std::min(y + h, v.y + v.height);
    if (left >= right || top >= bottom) {
      return {};
    }
    return {uint32_t(left - v.x), uint32_t(top - v.y), uint32_t(right - v.x), uint32_t(bottom - v.y)};
  }

  // A region overflow falls back to its entire enclosing rectangle. The set
  // remains conservative across skipped frames until transport admission.
  struct Changes {
    DirtyRegions regions;
    DesktopRect bounds {};

    void add(DesktopRect r) noexcept {
      bounds.include(r);
      regions.add(r);
    }

    void compact() noexcept {
      if (!regions.complete) {
        regions.clear();
        regions.add(bounds);
      }
    }

    void publish(CapturedDesktopFrame &out) const noexcept {
      out.changed_bounds = bounds;
      out.regions = regions;
      out.is_duplicate_idle = bounds.empty();
      const auto pixels = uint64_t(out.width) * out.height;
      out.changed_permille = uint32_t((regions.area() * 1000 + pixels - 1) / pixels);
    }
  };

  struct PixelFormat {
    uint32_t bytes = 0, alignment = 0;
    uint32_t blue = 0, green = 0, red = 0;
    bool big_endian = false;

    [[nodiscard]] bool valid() const noexcept {
      return bytes >= 2 && bytes <= 4 && (alignment == 1 || alignment == 2 || alignment == 4) &&
             blue && green && red;
    }

    [[nodiscard]] uint32_t stride(uint32_t width) const noexcept {
      return (width * bytes + alignment - 1) & ~(alignment - 1);
    }

    static uint8_t channel(uint32_t pixel, uint32_t mask) noexcept {
      const auto shift = std::countr_zero(mask);
      const auto limit = mask >> shift;
      return uint8_t((uint64_t((pixel & mask) >> shift) * 255 + limit / 2) / limit);
    }

    // Some compositors report oversized damage, up to the entire screen.
    // Trim unchanged prefixes/suffixes before passing regions to VDP1. Skip
    // whole rows with memcmp and use cache-line chunks on sparse changed rows.
    bool update(CapturedDesktopFrame &out, DesktopRect r, const uint8_t *src, bool fresh, Changes &changes) const {
      const bool direct = bytes == 4 && !big_endian && blue == 255 && green == 0xff00 && red == 0xff0000;
      bool changed = fresh;
      if (fresh) {
        changes.add(r);
      }
      const auto row = stride(r.width());
      for (uint32_t y = r.top; y < r.bottom; ++y, src += row) {
        auto *dst = out.bgra_pixels.data() + size_t(y) * out.stride_bytes + r.left * 4;
        uint32_t first = 0, end = r.width();
        if (direct) {
          if (!fresh) {
            if (!std::memcmp(dst, src, end * 4)) {
              continue;
            }
            const auto same = [&](uint32_t x, uint32_t n) {
              return !std::memcmp(dst + x * 4, src + x * 4, n * 4);
            };
            while (first + 16 < end && same(first, 16)) {
              first += 16;
            }
            while (first + 1 < end && same(first, 1)) {
              ++first;
            }
            while (first + 16 < end && same(end - 16, 16)) {
              end -= 16;
            }
            while (first + 1 < end && same(end - 1, 1)) {
              --end;
            }
          }
          std::memcpy(dst + first * 4, src + first * 4, (end - first) * 4);
        } else {
          first = r.width();
          end = 0;
          for (uint32_t x = 0; x < r.width(); ++x) {
            uint32_t pixel = 0;
            for (uint32_t k = 0; k < bytes; ++k) {
              const auto index = big_endian ? k : bytes - 1 - k;
              pixel = (pixel << 8) | src[x * bytes + index];
            }
            const uint8_t bgra[] {channel(pixel, blue), channel(pixel, green), channel(pixel, red), 255};
            if (fresh || std::memcmp(dst + x * 4, bgra, 4)) {
              std::memcpy(dst + x * 4, bgra, 4);
              first = std::min(first, x);
              end = x + 1;
            }
          }
        }
        if (!fresh && first < end) {
          changes.add({r.left + first, y, r.left + end, y + 1});
          changed = true;
        }
      }
      return changed;
    }
  };

  struct Cursor {
    DesktopRect bounds {};
    uint32_t serial = 0, left = 0, top = 0;
    bool operator==(const Cursor &) const noexcept = default;

    // Only the pixels under the cursor need saving. A pointer-only move
    // restores the old background and paints the new cursor with no readback.
    void restore(CapturedDesktopFrame &out, const std::vector<uint8_t> &background) const {
      for (uint32_t y = 0; y < bounds.height(); ++y) {
        auto *row = out.bgra_pixels.data() + size_t(bounds.top + y) * out.stride_bytes + bounds.left * 4;
        std::memcpy(row, background.data() + y * bounds.width() * 4, bounds.width() * 4);
      }
    }

    void draw(CapturedDesktopFrame &out, std::vector<uint8_t> &background, const uint32_t *image, uint32_t pitch) const {
      background.resize(bounds.area() * 4);
      for (uint32_t y = 0; y < bounds.height(); ++y) {
        auto *row = out.bgra_pixels.data() + size_t(bounds.top + y) * out.stride_bytes + bounds.left * 4;
        std::memcpy(background.data() + y * bounds.width() * 4, row, bounds.width() * 4);
        for (uint32_t x = 0; x < bounds.width(); ++x) {
          const uint32_t argb = image[(top + y) * pitch + left + x];
          for (int k = 0; k < 3; ++k) {
            const auto premul = (argb >> (8 * k)) & 255U;
            row[x * 4 + k] = uint8_t(std::min(255U, premul + row[x * 4 + k] * (255U - (argb >> 24)) / 255U));
          }
        }
      }
    }
  };

}  // namespace vibe::host_daemon::x11
