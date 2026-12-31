#pragma once

#include "desktop_rect.h"
#include "desktop_update.h"

namespace vibe::host_daemon {
  struct DesktopMove {
    DesktopRect from, to;
  };

  // All source rectangles refer to the same immutable picture. A list with
  // uncertain bounds or overlapping destinations is never partially applied.
  struct DesktopMoves {
    std::array<DesktopMove, video::max_patch_moves> items {};
    unsigned count = 0;
    DirtyRegions pixels;

    void clear() noexcept {
      count = 0;
      pixels.clear();
    }
    void fail() noexcept {
      count = 0;
      pixels.fail();
    }

    bool add(DesktopRect from, DesktopRect to, DesktopRect canvas) noexcept {
      if (!pixels.complete || !canvas.contains(from) || !canvas.contains(to) ||
          from.width() != to.width() || from.height() != to.height())
        return false;
      if (from == to) return true;
      if (count == items.size()) return false;
      for (unsigned i = 0; i < count; ++i)
        if (!to.intersection(items[i].to).empty()) return false;
      items[count++] = {from, to};
      return true;
    }

    // Rebase a sequence of scrolls onto the last full video frame, so loss
    // or coalescing of any earlier update is immaterial.
    bool advance(const DesktopMoves &next, DesktopRect canvas) noexcept {
      if (!pixels.complete || !next.pixels.complete || next.count > next.items.size()) return false;
      DesktopMoves result;
      // A reversed pan can overwrite the entire exposed strip from the
      // previous update. Retain every partially covered edit. The loop over
      // sources below still propagates any original pixels moved elsewhere.
      for (unsigned i = 0; i < pixels.count; ++i) {
        const auto edit = pixels.rects[i];
        bool overwritten = false;
        for (unsigned j = 0; j < next.count; ++j) {
          if (next.items[j].to.contains(edit)) {
            overwritten = true;
            break;
          }
        }
        if (!overwritten) result.pixels.add(edit);
      }
      for (unsigned i = 0; i < next.pixels.count; ++i) {
        const auto r = next.pixels.rects[i];
        if (!canvas.contains(r)) return false;
        result.pixels.add(r);
      }
      unsigned work = 0;
      // Keep pieces of previous moves that have not been overwritten.
      for (unsigned i = 0; i < count; ++i) {
        const auto old = items[i];
        if (!subtract(old.to, next, work, [&](DesktopRect part) {
              return result.add(shift(part, old.to, old.from), part, canvas);
            }))
          return false;
      }
      for (unsigned i = 0; i < next.count; ++i) {
        const auto m = next.items[i];
        if (!canvas.contains(m.from) || !canvas.contains(m.to) || m.from.width() != m.to.width() ||
            m.from.height() != m.to.height())
          return false;
        for (unsigned j = 0; j < i; ++j)
          if (!m.to.intersection(next.items[j].to).empty()) return false;
        // Re-read any previously edited pixels that moved. Never rely on
        // the receiver having applied the prior patch.
        for (unsigned j = 0; j < pixels.count; ++j) {
          const auto hit = m.from.intersection(pixels.rects[j]);
          if (!hit.empty()) result.pixels.add(shift(hit, m.from, m.to));
        }
        for (unsigned j = 0; j < count; ++j) {
          const auto old = items[j];
          const auto hit = m.from.intersection(old.to);
          if (!hit.empty() && !result.add(shift(hit, old.to, old.from), shift(hit, m.from, m.to), canvas))
            return false;
        }
        if (!subtract(m.from, *this, work, [&](DesktopRect part) {
              return result.add(part, shift(part, m.from, m.to), canvas);
            }))
          return false;
      }
      if (!result.pixels.complete || result.pixels.area() > video::max_move_bytes / 4) return false;
      *this = result;
      return true;
    }

  private:
    static DesktopRect shift(DesktopRect r, DesktopRect src, DesktopRect dst) noexcept {
      return {r.left - src.left + dst.left, r.top - src.top + dst.top, r.right - src.left + dst.left,
              r.bottom - src.top + dst.top};
    }

    template <class Emit>
    static bool subtract(DesktopRect r, const DesktopMoves &mask, unsigned &work, const Emit &emit,
                         unsigned begin = 0) noexcept {
      if (r.empty()) return true;
      if (++work > 128) return false;
      for (unsigned i = begin; i < mask.count; ++i) {
        const auto cut = r.intersection(mask.items[i].to);
        if (cut.empty()) continue;
        const auto piece = [&](DesktopRect box) { return subtract(box, mask, work, emit, i + 1); };
        return piece({r.left, r.top, r.right, cut.top}) && piece({r.left, cut.bottom, r.right, r.bottom}) &&
               piece({r.left, cut.top, cut.left, cut.bottom}) &&
               piece({cut.right, cut.top, r.right, cut.bottom});
      }
      return emit(r);
    }
  };
} // namespace vibe::host_daemon
