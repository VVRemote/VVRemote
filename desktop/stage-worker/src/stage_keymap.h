#pragma once

#include <SDL.h>
#include <cstdint>

namespace vibe::stage {
  constexpr uint16_t sdl_scancode_to_vsp_vk(SDL_Scancode sc) noexcept {
    if (sc >= SDL_SCANCODE_A && sc <= SDL_SCANCODE_Z) {
      return static_cast<uint16_t>('A' + (sc - SDL_SCANCODE_A));
    }
    if (sc >= SDL_SCANCODE_1 && sc <= SDL_SCANCODE_9) {
      return static_cast<uint16_t>('1' + (sc - SDL_SCANCODE_1));
    }
    if (sc == SDL_SCANCODE_0) {
      return '0';
    }
    if (sc >= SDL_SCANCODE_F1 && sc <= SDL_SCANCODE_F12) {
      return static_cast<uint16_t>(0x70U + (sc - SDL_SCANCODE_F1));
    }
    if (sc >= SDL_SCANCODE_F13 && sc <= SDL_SCANCODE_F24) {
      return static_cast<uint16_t>(0x7CU + (sc - SDL_SCANCODE_F13));
    }
    if (sc >= SDL_SCANCODE_KP_1 && sc <= SDL_SCANCODE_KP_9) {
      return static_cast<uint16_t>(0x61U + (sc - SDL_SCANCODE_KP_1));
    }
    switch (sc) {
      case SDL_SCANCODE_RETURN:
        return 0x0DU;
      case SDL_SCANCODE_ESCAPE:
        return 0x1BU;
      case SDL_SCANCODE_BACKSPACE:
        return 0x08U;
      case SDL_SCANCODE_TAB:
        return 0x09U;
      case SDL_SCANCODE_SPACE:
        return 0x20U;
      case SDL_SCANCODE_MINUS:
        return 0xBDU;
      case SDL_SCANCODE_EQUALS:
        return 0xBBU;
      case SDL_SCANCODE_LEFTBRACKET:
        return 0xDBU;
      case SDL_SCANCODE_RIGHTBRACKET:
        return 0xDDU;
      case SDL_SCANCODE_BACKSLASH:
        return 0xDCU;
      case SDL_SCANCODE_SEMICOLON:
        return 0xBAU;
      case SDL_SCANCODE_APOSTROPHE:
        return 0xDEU;
      case SDL_SCANCODE_GRAVE:
        return 0xC0U;
      case SDL_SCANCODE_COMMA:
        return 0xBCU;
      case SDL_SCANCODE_PERIOD:
        return 0xBEU;
      case SDL_SCANCODE_SLASH:
        return 0xBFU;
      case SDL_SCANCODE_CAPSLOCK:
        return 0x14U;
      case SDL_SCANCODE_LSHIFT:
        return 0xA0U;
      case SDL_SCANCODE_RSHIFT:
        return 0xA1U;  // PS/2 0x36 (never 0xE0)
      case SDL_SCANCODE_LCTRL:
        return 0xA2U;
      case SDL_SCANCODE_RCTRL:
        return 0x0100U | 0xA3U;
      case SDL_SCANCODE_LALT:
        return 0xA4U;
      case SDL_SCANCODE_RALT:
        return 0x0100U | 0xA5U;
      case SDL_SCANCODE_LGUI:
        return 0x0100U | 0x5BU;
      case SDL_SCANCODE_RGUI:
        return 0x0100U | 0x5CU;
      case SDL_SCANCODE_INSERT:
        return 0x0100U | 0x2DU;
      case SDL_SCANCODE_HOME:
        return 0x0100U | 0x24U;
      case SDL_SCANCODE_PAGEUP:
        return 0x0100U | 0x21U;
      case SDL_SCANCODE_DELETE:
        return 0x0100U | 0x2EU;
      case SDL_SCANCODE_END:
        return 0x0100U | 0x23U;
      case SDL_SCANCODE_PAGEDOWN:
        return 0x0100U | 0x22U;
      case SDL_SCANCODE_RIGHT:
        return 0x0100U | 0x27U;
      case SDL_SCANCODE_LEFT:
        return 0x0100U | 0x25U;
      case SDL_SCANCODE_DOWN:
        return 0x0100U | 0x28U;
      case SDL_SCANCODE_UP:
        return 0x0100U | 0x26U;
      case SDL_SCANCODE_PAUSE:
        return 0x0200U | 0x13U;
      case SDL_SCANCODE_KP_DIVIDE:
        return 0x0100U | 0x6FU;
      case SDL_SCANCODE_KP_MULTIPLY:
        return 0x6AU;
      case SDL_SCANCODE_KP_MINUS:
        return 0x6DU;
      case SDL_SCANCODE_KP_PLUS:
        return 0x6BU;
      case SDL_SCANCODE_KP_0:
        return 0x60U;
      case SDL_SCANCODE_KP_PERIOD:
        return 0x6EU;
      case SDL_SCANCODE_NONUSBACKSLASH:
        return 0xE2U;
      case SDL_SCANCODE_KP_ENTER:
        return 0x0100U | 0x0DU;
      default:
        return 0U;
    }
  }

  constexpr float wheel_unit(Uint32 direction) noexcept {
#if defined(__APPLE__)
    // Cocoa already sends deltas with the user's scrolling preference applied.
    (void) direction;
    return 120.f;
#else
    return direction == SDL_MOUSEWHEEL_FLIPPED ? -120.f : 120.f;
#endif
  }
}  // namespace vibe::stage
