#pragma once

#include <algorithm>
#include <array>
#include <cstdint>

namespace vibe::host_daemon {

  struct DesktopRect {
    uint32_t left = 0, top = 0, right = 0, bottom = 0;

    [[nodiscard]] bool empty() const noexcept {
      return left >= right || top >= bottom;
    }

    [[nodiscard]] uint32_t width() const noexcept {
      return right - left;
    }

    [[nodiscard]] uint32_t height() const noexcept {
      return bottom - top;
    }

    [[nodiscard]] bool fits(uint32_t w, uint32_t h, uint32_t max_pixels = 16'384) const noexcept {
      return !empty() && right <= w && bottom <= h && width() <= 4096 && height() <= 4096 &&
             uint64_t(width()) * height() <= max_pixels;
    }

    [[nodiscard]] uint64_t area() const noexcept {
      return empty() ? 0 : uint64_t(width()) * height();
    }

    [[nodiscard]] bool contains(DesktopRect r) const noexcept {
      return !r.empty() && left <= r.left && top <= r.top && right >= r.right && bottom >= r.bottom;
    }

    [[nodiscard]] DesktopRect intersection(DesktopRect r) const noexcept {
      DesktopRect result {std::max(left, r.left), std::max(top, r.top), std::min(right, r.right), std::min(bottom, r.bottom)};
      return result.empty() ? DesktopRect {} : result;
    }

    [[nodiscard]] bool operator==(const DesktopRect &) const noexcept = default;

    void include(DesktopRect other) noexcept {
      if (other.empty()) {
        return;
      }
      if (empty()) {
        *this = other;
        return;
      }
      left = std::min(left, other.left);
      top = std::min(top, other.top);
      right = std::max(right, other.right);
      bottom = std::max(bottom, other.bottom);
    }
  };

  // An incomplete list must never be used as a partial-copy plan. The
  // caller still owns the conservative union, including unlisted changes.
  struct DirtyRegions {
    std::array<DesktopRect, 16> rects {};
    uint32_t count = 0;
    bool complete = true;

    void clear() noexcept {
      count = 0;
      complete = true;
    }

    void fail() noexcept {
      count = 0;
      complete = false;
    }

    void add(DesktopRect r) noexcept {
      if (!complete || r.empty()) {
        return;
      }
      for (uint32_t i = 0; i < count;) {
        const auto old = rects[i];
        DesktopRect merged = old;
        merged.include(r);
        if (old.intersection(r).empty() && merged.area() > old.area() + r.area()) {
          ++i;
          continue;
        }
        r = merged;
        rects[i] = rects[--count];
        i = 0;
      }
      if (count >= rects.size()) {
        return fail();
      }
      rects[count++] = r;
    }

    [[nodiscard]] uint64_t area() const noexcept {
      uint64_t n = 0;
      for (uint32_t i = 0; i < count; ++i) {
        n += rects[i].area();
      }
      return n;
    }

    [[nodiscard]] DesktopRect bounds() const noexcept {
      DesktopRect all {};
      for (uint32_t i = 0; i < count; ++i) {
        all.include(rects[i]);
      }
      return all;
    }
  };

}  // namespace vibe::host_daemon
