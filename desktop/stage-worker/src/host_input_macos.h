#pragma once

#include "host_session_display.h"

#include <algorithm>
#include <array>
#include <cstdint>
#include <memory>
#include <string_view>

namespace vibe::host_daemon::mac {
  // VSP passes normalized Windows VKs with bit 8 indicating an E0 key.
  // Values are the physical, layout-independent HIToolbox virtual key codes
  // used by Vibepollo's macOS input backend. Text input travels separately.
  constexpr int key_code(uint16_t key) noexcept {
    constexpr int letters[] = {
      0,
      11,
      8,
      2,
      14,
      3,
      5,
      4,
      34,
      38,
      40,
      37,
      46,
      45,
      31,
      35,
      12,
      15,
      1,
      17,
      32,
      9,
      13,
      7,
      16,
      6
    };
    constexpr int digits[] = {29, 18, 19, 20, 21, 23, 22, 26, 28, 25};
    constexpr int keypad[] = {82, 83, 84, 85, 86, 87, 88, 89, 91, 92};
    constexpr int function[] = {122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113, 106, 64, 79, 80, 90};
    const auto vk = uint8_t(key);
    if (vk >= 'A' && vk <= 'Z') {
      return letters[vk - 'A'];
    }
    if (vk >= '0' && vk <= '9') {
      return digits[vk - '0'];
    }
    if (vk >= 0x60 && vk <= 0x69) {
      return keypad[vk - 0x60];
    }
    if (vk >= 0x70 && vk <= 0x83) {
      return function[vk - 0x70];
    }
    switch (vk) {
      case 0x08:
        return 51;  // Backspace
      case 0x09:
        return 48;
      case 0x0c:
      case 0x90:
        return 71;  // Clear
      case 0x0d:
        return key & 0x100 ? 76 : 36;  // Keypad Enter vs Return
      case 0x10:
      case 0xa0:
        return 56;
      case 0xa1:
        return 60;
      case 0x11:
        return key & 0x100 ? 62 : 59;
      case 0xa2:
        return 59;
      case 0xa3:
        return 62;
      case 0x12:
        return key & 0x100 ? 61 : 58;
      case 0xa4:
        return 58;
      case 0xa5:
        return 61;
      case 0x14:
        return 57;  // Caps Lock
      case 0x1b:
        return 53;
      case 0x20:
        return 49;
      case 0x21:
        return 116;  // Page Up
      case 0x22:
        return 121;
      case 0x23:
        return 119;
      case 0x24:
        return 115;
      case 0x25:
        return 123;  // Left, Up, Right, Down
      case 0x26:
        return 126;
      case 0x27:
        return 124;
      case 0x28:
        return 125;
      case 0x2d:
        return 114;
      case 0x2e:
        return 117;  // Forward Delete
      case 0x5b:
        return 55;  // Command
      case 0x5c:
        return 54;
      case 0x6a:
        return 67;
      case 0x6b:
        return 69;
      case 0x6d:
        return 78;
      case 0x6e:
        return 65;
      case 0x6f:
        return 75;
      case 0xba:
        return 41;  // ANSI punctuation
      case 0xbb:
        return 24;
      case 0xbc:
        return 43;
      case 0xbd:
        return 27;
      case 0xbe:
        return 47;
      case 0xbf:
        return 44;
      case 0xc0:
        return 50;
      case 0xdb:
        return 33;
      case 0xdc:
        return 42;
      case 0xdd:
        return 30;
      case 0xde:
        return 39;
      case 0xe2:
        return 10;  // ISO Section
      default:
        return -1;
    }
  }

  constexpr int mouse_button(int number) noexcept {
    // VspSessionBridge already expanded HID button bits to left/middle/right.
    constexpr int codes[] = {-1, 0, 2, 1, 3, 4};
    return number >= 1 && number <= 5 ? codes[number] : -1;
  }

  // Match both outermost pixels, including the last point of a 2x screen.
  constexpr double to_points(int pixel, int pixels, double points) noexcept {
    if (pixels < 2 || points < 2) {
      return 0;
    }
    return double(std::clamp(pixel, 0, pixels - 1)) * (points - 1) / (pixels - 1);
  }

  inline int to_pixels(double point, int pixels, double points) noexcept {
    if (pixels < 2 || points < 2 || point < 0 || point >= points || !std::isfinite(point)) {
      return -1;
    }
    return int(std::lround(std::min(point, points - 1) * (pixels - 1) / (points - 1)));
  }

  struct Wheel {
    int remainder = 0;

    int pixels(int d120, int pixels_per_detent) noexcept {
      remainder += std::clamp(d120, -1920, 1920) * pixels_per_detent;
      const auto whole = remainder / 120;
      remainder %= 120;
      return whole;
    }
  };

#if defined(__APPLE__)
  class Input {
  public:
    Input();
    ~Input();
    void move(int x, int y, const StreamViewport *absolute) noexcept;
    void button(int number, bool release) noexcept;
    void scroll(int vertical, int horizontal) noexcept;
    void key(uint16_t modcode, bool release, bool repeat) noexcept;
    void text(std::string_view utf8) noexcept;
    void pause(bool paused) noexcept;
    void release_all() noexcept;

  private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
  };
#endif
}  // namespace vibe::host_daemon::mac
