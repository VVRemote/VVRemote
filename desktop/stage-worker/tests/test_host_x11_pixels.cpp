#include "host_x11_pixels.h"

#include <cstdio>

using namespace vibe::host_daemon;

#define CHECK(...) do { if (!(__VA_ARGS__)) { \
  std::fprintf(stderr, "X11 pixel check failed at %d: %s\n", __LINE__, #__VA_ARGS__); return 1; \
} } while (false)

int main() {
  StreamViewport second {1920, 144, 1280, 1024};
  second.fit(1920, 1080);
  CHECK(x11::clipped(second, 0, 0, 1920, 1080).empty());
  CHECK(x11::clipped(second, 1910, 100, 55, 80) == DesktopRect{0, 0, 45, 36});
  CHECK(x11::clipped(second, 3199, 1167, 60, 60) == DesktopRect{1279, 1023, 1280, 1024});
  CHECK(second.pixel_x(0) == 1920 && second.pixel_y(0) == 144);
  CHECK(second.pixel_x(1) == 3199 && second.pixel_y(1) == 1167);
  CHECK(x11::clipped(StreamViewport{0, 0, 80, 60}, -3, -9, 6, 10) == DesktopRect{0, 0, 3, 1});

  CapturedDesktopFrame frame;
  frame.width = 6;
  frame.height = 4;
  frame.stride_bytes = frame.width * 4;
  frame.bgra_pixels.resize(frame.height * frame.stride_bytes, 1);
  const auto pixel = [&](int x, int y) { return frame.bgra_pixels.data() + y * frame.stride_bytes + x * 4; };
  x11::Changes observed;
  const uint8_t raw[] {11, 12, 13, 14, 21, 22, 23, 24, 31, 32, 33, 34, 41, 42, 43, 44};
  x11::PixelFormat rgb32 {4, 4, 0xff, 0xff00, 0xff0000};
  CHECK(rgb32.valid());
  CHECK(rgb32.update(frame, {4, 2, 6, 4}, raw, true, observed));
  CHECK(!rgb32.update(frame, {4, 2, 6, 4}, raw, false, observed));
  CHECK(pixel(4, 2)[0] == 11 && pixel(5, 3)[3] == 44);
  CHECK(pixel(3, 2)[0] == 1 && pixel(0, 3)[3] == 1);

  const uint8_t rgb565[] {0xf8, 0, 0, 0, 0x07, 0xe0, 0, 0};
  x11::PixelFormat rgb16 {2, 4, 0x1f, 0x7e0, 0xf800, true};
  CHECK(rgb16.valid() && rgb16.stride(1) == 4);
  CHECK(rgb16.update(frame, {0, 0, 1, 2}, rgb565, false, observed));
  CHECK(!rgb16.update(frame, {0, 0, 1, 2}, rgb565, false, observed));
  CHECK(pixel(0, 0)[2] == 255 && pixel(0, 0)[1] == 0 && pixel(0, 0)[0] == 0);
  CHECK(pixel(0, 1)[2] == 0 && pixel(0, 1)[1] == 255 && pixel(0, 1)[0] == 0);
  const uint8_t rgb30[] {0xff, 0x03, 0x00, 0x20};
  x11::PixelFormat deep {4, 4, 0x3ff, 0xffc00, 0x3ff00000};
  CHECK(deep.valid() && deep.update(frame, {2, 1, 3, 2}, rgb30, false, observed));
  CHECK(pixel(2, 1)[2] == 128 && pixel(2, 1)[1] == 0 && pixel(2, 1)[0] == 255);

  const auto original = frame.bgra_pixels;
  std::vector<uint8_t> saved;
  x11::Cursor cursor {{0, 0, 1, 2}, 123, 1, 1};
  const uint32_t pointer[] {0, 0, 0, 0x80008000, 0, 0xff0000ff};
  cursor.draw(frame, saved, pointer, 2);
  CHECK(pixel(0, 0)[1] == 128 && pixel(0, 0)[2] == 127 && pixel(0, 1)[0] == 255);
  cursor.restore(frame, saved);
  CHECK(frame.bgra_pixels == original);

  // A full-screen notification with two small edits must still remain local.
  CapturedDesktopFrame wide;
  wide.width = 1920;
  wide.height = 8;
  wide.stride_bytes = wide.width * 4;
  wide.bgra_pixels.resize(8 * wide.stride_bytes, 0x22);
  std::vector<uint8_t> next = wide.bgra_pixels;
  next[4 * 1001] = 0x99;
  next[6 * wide.stride_bytes + 4 * 980 + 2] = 0x11;
  observed = {};
  CHECK(rgb32.update(wide, {0, 0, 1920, 8}, next.data(), false, observed));
  CHECK(observed.regions.count == 2 && observed.regions.area() == 2);
  CHECK(observed.bounds == DesktopRect{980, 0, 1002, 7});
  CHECK(wide.bgra_pixels == next);

  x11::Changes pending;
  pending.add({0, 0, 1, 1});
  pending.add({5, 3, 6, 4});
  pending.publish(frame);
  CHECK(!frame.is_duplicate_idle && frame.changed_permille == 84 && frame.regions.count == 2);
  CHECK(frame.changed_bounds == DesktopRect{0, 0, 6, 4});
  pending = {};
  pending.publish(frame);
  CHECK(frame.is_duplicate_idle && !frame.changed_permille && frame.changed_bounds.empty());
  for (uint32_t x = 0; x < 100; x += 4) pending.add({x, 0, x + 1, 1});
  CHECK(!pending.regions.complete);
  pending.compact();
  CHECK(pending.regions.complete && pending.regions.count == 1);
  CHECK(pending.regions.rects[0] == DesktopRect{0, 0, 97, 1});
  std::puts("[PASS] X11 monitor clipping, image formats, partial rows, cursor restoration and damage bounds");
}
