#include "desktop_patch.h"
#include "performance_features.h"
#include <cstring>
#include <cstdio>
#include <random>

using namespace vibe;
using namespace vibe::host_daemon;
#define CHECK(x)                                                                                           \
  do {                                                                                                     \
    if (!(x)) {                                                                                            \
      std::fprintf(stderr, "Desktop move failure line %d\n", __LINE__);                                    \
      return 1;                                                                                            \
    }                                                                                                      \
  } while (false)

namespace {
  constexpr unsigned w = 64, h = 48;
  constexpr DesktopRect canvas {0, 0, w, h};
  using Image = std::array<uint32_t, w * h>;

  void copy(const Image &source, Image &dest, DesktopMove m) {
    for (unsigned y = 0; y < m.to.height(); ++y)
      for (unsigned x = 0; x < m.to.width(); ++x)
        dest[(y + m.to.top) * w + x + m.to.left] = source[(y + m.from.top) * w + x + m.from.left];
  }
} // namespace

int main() {
  std::mt19937 rnd(72581);
  Image original;
  for (auto &p : original) p = rnd() | 0xff000000;
  unsigned ok = 0, fallbacks = 0;
  for (unsigned run = 0; run < 2048; ++run) {
    Image live = original;
    DesktopMoves combined;
    for (unsigned step = 0; step < 8; ++step) {
      const auto before = live;
      DesktopMoves next;
      const auto random_rect = [&](unsigned dx, unsigned dy) {
        const uint32_t x = rnd() % (w - dx + 1), y = rnd() % (h - dy + 1);
        return DesktopRect {x, y, x + dx, y + dy};
      };
      if (run % 4 == 0) {
        CHECK(next.add({0, 1, w, h}, {0, 0, w, h - 1}, canvas));
        next.pixels.add({0, h - 1, w, h});
      } else if (run % 4 == 1) {
        CHECK(next.add({0, 0, w / 2, h}, {w / 2, 0, w, h}, canvas));
        CHECK(next.add({w / 2, 0, w, h}, {0, 0, w / 2, h}, canvas));
      } else {
        const auto dx = 3 + rnd() % 26, dy = 2 + rnd() % 18;
        CHECK(next.add(random_rect(dx, dy), random_rect(dx, dy), canvas));
      }
      next.pixels.add(random_rect(2 + rnd() % 3, 1 + rnd() % 3));
      for (unsigned i = 0; i < next.count; ++i) copy(before, live, next.items[i]);
      for (unsigned i = 0; i < next.pixels.count; ++i) {
        auto r = next.pixels.rects[i];
        for (unsigned y = r.top; y < r.bottom; ++y)
          for (unsigned x = r.left; x < r.right; ++x) live[y * w + x] = rnd() | 0xff000000;
      }
      if (!combined.advance(next, canvas)) {
        ++fallbacks;
        break;
      }
      // Ignore every intermediate update. Recreate solely from the IDR
      // and the newest cumulative descriptors + final pixel values.
      Image shown = original;
      for (unsigned i = 0; i < combined.count; ++i) copy(original, shown, combined.items[i]);
      for (unsigned i = 0; i < combined.pixels.count; ++i) {
        const auto r = combined.pixels.rects[i];
        copy(live, shown, {r, r});
      }
      CHECK(shown == live);
      ++ok;
    }
  }
  CHECK(ok >= 10000 && fallbacks > 0);

  // A forward/back pair exposes opposite strips. The overwritten one
  // must not force a full encode. Apply the last update alone to the base.
  {
    constexpr DesktopRect screen {0, 0, 3200, 2136};
    DesktopMoves combined;
    for (unsigned i = 0; i < 32; ++i) {
      DesktopMoves next;
      const DesktopRect low {0, 16, 3200, 2136}, high {0, 0, 3200, 2120};
      CHECK(next.add(i % 2 ? high : low, i % 2 ? low : high, screen));
      const DesktopRect edit = i % 2 ? DesktopRect{0, 0, 3200, 16} : DesktopRect{0, 2120, 3200, 2136};
      next.pixels.add(edit);
      CHECK(combined.advance(next, screen));
      CHECK(combined.pixels.count == 1 && combined.pixels.rects[0] == edit);
    }
  }
  // A destination can also be a source in this update. Dropping the edit
  // at the old location cannot erase its new, translated location.
  {
    DesktopMoves cumulative, step;
    const DesktopRect left {0, 0, 16, 8}, right {16, 0, 32, 8};
    cumulative.pixels.add(left);
    CHECK(step.add(left, right, canvas) && step.add(right, left, canvas));
    CHECK(cumulative.advance(step, canvas));
    CHECK(cumulative.pixels.count == 1 && cumulative.pixels.rects[0] == right);
  }
  CapturedDesktopFrame f {};
  f.width = 1920;
  f.height = 1080;
  f.stride_bytes = 1920 * 4;
  f.bgra_pixels.resize(size_t(f.stride_bytes) * f.height, 79);
  f.experiments = video::experiment::move_rect;
  f.changed_permille = 1000;
  f.changed_bounds = {0, 0, 1920, 1080};
  CHECK(!f.moves.add({1, 1, 1921, 1081}, f.changed_bounds, f.changed_bounds));
  CHECK(f.moves.add({0, 1, 1920, 1080}, {0, 0, 1920, 1079}, f.changed_bounds));
  CHECK(!f.moves.add({2, 2, 6, 6}, {1, 1, 5, 5}, f.changed_bounds));
  f.moves.pixels.add({0, 1079, 1920, 1080});
  StreamViewport viewport {0, 0, 1920, 1080};
  viewport.fit(3200, 2136);
  DesktopPatch p;
  p.commit_base(7);
  for (unsigned step = 1; step <= 4; ++step) {
    p.observe(f);
    CHECK(!p.eligible());
    CHECK(p.prepare(f, viewport, f.experiments) && p.moved());
    CHECK(p.geometry()[1] == 1 && p.geometry()[2] &&
          p.bgra().size() == 12 + 16 * p.geometry()[2] + step * 1920 * 4);
    std::vector<uint8_t> bytes(12 + p.bgra().size());
    std::memcpy(bytes.data(), p.geometry().data(), 12);
    std::memcpy(bytes.data() + 12, p.bgra().data(), p.bgra().size());
    video::DesktopUpdate parsed;
    CHECK(parsed.parse(bytes));
    CHECK(parsed.pixels.size() == step * 1920 * 4 && parsed.pixels[3] == 255);
    bytes[24] = bytes[28];
    bytes[25] = bytes[29];
    CHECK(!parsed.parse(bytes));
  }
  // Two 16-row strips are above the single-rectangle limit. Only a move
  // batch can cover both, and the next strip must fall back to a full image.
  p.commit_base(11);
  f.moves.clear();
  CHECK(f.moves.add({0, 16, 1920, 1080}, {0, 0, 1920, 1064}, {0, 0, 1920, 1080}));
  f.moves.pixels.add({0, 1064, 1920, 1080});
  for (auto step : {1U, 2U}) {
    p.observe(f);
    CHECK(p.prepare(f, viewport, f.experiments) && p.moved());
    CHECK(p.bgra().size() > video::max_patch_bytes && p.bgra().size() <= video::max_move_bytes);
    std::vector<uint8_t> packet(12 + p.bgra().size());
    std::memcpy(packet.data(), p.geometry().data(), 12);
    std::memcpy(packet.data() + 12, p.bgra().data(), p.bgra().size());
    video::DesktopUpdate update;
    CHECK(update.parse(packet) && update.pixels.size() == step * 16 * 1920 * 4);
    packet[6] = 1;
    CHECK(!update.parse(packet));
  }
  p.observe(f);
  CHECK(!p.prepare(f, viewport, f.experiments));
  // Same geometry as the fast-scroll benchmark. Five cumulative strips fit
  // the bounded decoder buffer. The sixth needs a new independent base.
  p.commit_base(12);
  f.changed_bounds = {256, 256, 1024, 704};
  f.moves.clear();
  CHECK(f.moves.add({256, 272, 1024, 704}, {256, 256, 1024, 688}, f.changed_bounds));
  f.moves.pixels.add({256, 688, 1024, 704});
  for (unsigned step = 1; step <= 6; ++step) {
    p.observe(f);
    const bool ok = p.prepare(f, viewport, f.experiments);
    CHECK(ok == (step <= 5));
    if (ok) {
      CHECK(p.moved());
      CHECK(p.bgra().size() == 12 + 16 * p.geometry()[2] + step * 768 * 16 * 4);
    }
  }
  // Check the secure transition independently of an oversized previous strip.
  p.commit_base(13);
  f.system_desktop = true;
  p.observe(f);
  CHECK(!p.prepare(f, viewport, f.experiments));
  p.invalidate();
  CHECK(!p.eligible(f.experiments));
  p.commit_base(4);
  f.system_desktop = false;
  f.moves.clear();
  f.changed_bounds = {2, 2, 22, 22};
  p.observe(f);
  f.changed_bounds = {1800, 901, 1850, 921};
  p.observe(f);
  p.commit_base(5);
  f.changed_permille = 0;
  const auto flags = video::experiment::detail_refine | video::experiment::multi_rect;
  CHECK(!p.prepare_detail(f, viewport, video::experiment::detail_refine));
  CHECK(p.prepare_detail(f, viewport, flags) && p.multiple() && p.geometry()[3] == 1);
  f.changed_permille = 1;
  f.changed_bounds = {200, 200, 204, 208};
  p.observe(f);
  f.changed_permille = 0;
  CHECK(!p.prepare_detail(f, viewport, flags));
  std::printf("Verified %u cumulative updates, %u bounded fallbacks, 4 small and 7 larger strips\n",
              ok, fallbacks);
}
