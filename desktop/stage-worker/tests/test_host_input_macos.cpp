#include "host_cursor.h"
#include "host_input_macos.h"
#include <cstdio>

using namespace vibe::host_daemon;

#define CHECK(cond) do { if (!(cond)) { \
  std::fprintf(stderr, "macOS input check failed at line %d: %s\n", __LINE__, #cond); return 1; \
} } while (false)

int main() {
  static_assert(mac::key_code('A') == 0 && mac::key_code('Z') == 6);
  static_assert(mac::key_code(0x5b) == 55 && mac::key_code(0x15c) == 54);
  static_assert(mac::key_code(0x0d) == 36 && mac::key_code(0x10d) == 76);
  static_assert(mac::key_code(0xa2) == 59 && mac::key_code(0x111) == 62);
  static_assert(mac::key_code(0x12) == 58 && mac::key_code(0x1a5) == 61);
  static_assert(mac::key_code(0x12e) == 117 && mac::key_code(0x08) == 51);
  static_assert(mac::key_code(0x7b) == 111 && mac::key_code(0x125) == 123);
  static_assert(mac::key_code(0) == -1 && mac::key_code(0x13) == -1);
  static_assert(mac::mouse_button(1) == 0 && mac::mouse_button(2) == 2 && mac::mouse_button(3) == 1);
  static_assert(mac::mouse_button(4) == 3 && mac::mouse_button(5) == 4);
  static_assert(mac::mouse_button(0) == -1 && mac::mouse_button(6) == -1);
  for (int vk = 0; vk < 512; ++vk) {
    CHECK(mac::key_code(uint16_t(vk)) >= -1 && mac::key_code(uint16_t(vk)) < 128);
  }

  StreamViewport view {0,0,3456,2234};
  for (bool stretch : {false, true}) {
    view.fit(2560, 1440, stretch);
    CHECK(view.needs_bars() != stretch);
    CHECK(mac::to_points(view.pixel_x(0), view.width, 1728) == 0);
    CHECK(mac::to_points(view.pixel_y(1), view.height, 1117) == 1116);
    for (int i = 0; i <= 65535; i += 5) {
      const float n = i / 65535.f;
      const int x = view.pixel_x(n), y = view.pixel_y(n);
      const auto point_x = mac::to_points(x, view.width, 1728);
      const auto point_y = mac::to_points(y, view.height, 1117);
      CHECK(mac::to_pixels(point_x, view.width, 1728) == x);
      CHECK(mac::to_pixels(point_y, view.height, 1117) == y);
      int32_t u, v;
      CHECK(project_cursor(view, x, y, u, v));
      CHECK(view.pixel_x(u / 65535.f) == x && view.pixel_y(v / 65535.f) == y);
    }
  }
  CHECK(mac::to_pixels(-0.1, 3456, 1728) == -1);
  CHECK(mac::to_pixels(1728, 3456, 1728) == -1);
  CHECK(mac::to_pixels(1727.5, 3456, 1728) == 3455);
  CHECK(mac::to_pixels(0, 0, 0) == -1);
  CHECK(mac::to_pixels(119.0, 1920, 1920) == 119);
  mac::Wheel wheel;
  int total = 0;
  for (int i = 0; i < 120; ++i) total += wheel.pixels(1, 50);
  CHECK(total == 50 && wheel.remainder == 0);
  for (int i = 0; i < 40; ++i) total += wheel.pixels(-3, 50);
  CHECK(total == 0 && wheel.remainder == 0);
  CHECK(wheel.pixels(INT32_MIN, 50) == -800);
  CHECK(wheel.pixels(INT32_MAX, 50) == 800);
  return 0;
}
