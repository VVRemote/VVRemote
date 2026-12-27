#pragma once
#if defined(VIBE_WITH_VSP_QUIC_FFI) && defined(VIBE_HAS_SDL2)
  #include "src/vibe_quic/vibe_quic_ffi.h"
  #include "stage_preferences.h"
  #include "vsp_stream_transport.h"

  #include <algorithm>
  #include <array>
  #include <chrono>
  #include <cmath>
  #include <cstdint>
  #include <SDL.h>

namespace vibe::stage {
  // Preserve slot identities across hotplug and SDL's 64-bit touch identifiers.
  class StagePeripheralInput {
    struct Finger {
      SDL_TouchID touch {};
      SDL_FingerID id {};
      bool held = false;
    };

    struct Pad {
      SDL_GameController *device = nullptr;
      SDL_JoystickID id = -1;
      bool active = false;
    };

    std::array<Finger, VSP_MAX_TOUCH_CONTACTS_PER_FRAME> fingers_ {};
    std::array<Pad, 4> pads_ {};
    uint32_t touch_seq_ = 0, pad_seq_ = 0;
    bool focus_ = true;
    static constexpr std::array<uint16_t, 15> masks {
      0x1000,
      0x2000,
      0x4000,
      0x8000,
      0x0020,
      0x0400,
      0x0010,
      0x0040,
      0x0080,
      0x0100,
      0x0200,
      0x0001,
      0x0002,
      0x0004,
      0x0008
    };

    void touch(uint64_t handle, const VibeCTouchContact &contact) {
      if (!handle) {
        return;
      }
      const auto now = std::chrono::steady_clock::now().time_since_epoch();
      VibeCTouchFrameInfo info {0, ++touch_seq_, static_cast<uint64_t>(std::chrono::duration_cast<std::chrono::microseconds>(now).count()), 1, 0};
      (void) vibe_client_send_touch_frame(handle, &info, &contact, 1);
    }

    void add(int index) {
      if (!SDL_IsGameController(index)) {
        return;
      }
      for (auto &p : pads_) {
        if (!p.device) {
          auto *device = SDL_GameControllerOpen(index);
          if (!device) {
            break;
          }
          p.device = device;
          p.id = SDL_JoystickInstanceID(SDL_GameControllerGetJoystick(device));
          break;
        }
      }
    }

    void sync(VspStreamTransport &transport, Pad &p, bool neutral, const SDL_Event *event = nullptr) {
      if (!p.device || (neutral && !p.active)) {
        return;
      }
      uint32_t buttons = 0;
      if (!neutral) {
        for (int i = 0; i < int(masks.size()); ++i) {
          if (SDL_GameControllerGetButton(p.device, SDL_GameControllerButton(i))) {
            buttons |= masks[i];
          }
        }
        if (event && event->type != SDL_CONTROLLERAXISMOTION && event->cbutton.button < masks.size()) {
          const auto bit = masks[event->cbutton.button];
          if (event->type == SDL_CONTROLLERBUTTONDOWN) {
            buttons |= bit;
          } else {
            buttons &= ~uint32_t(bit);
          }
        }
      }
      auto axis = [&](SDL_GameControllerAxis key) -> int16_t {
        return neutral ? 0 : SDL_GameControllerGetAxis(p.device, key);
      };
      auto lt = trigger(axis(SDL_CONTROLLER_AXIS_TRIGGERLEFT)), rt = trigger(axis(SDL_CONTROLLER_AXIS_TRIGGERRIGHT));
      auto lx = axis(SDL_CONTROLLER_AXIS_LEFTX), ly = invert(axis(SDL_CONTROLLER_AXIS_LEFTY));
      auto rx = axis(SDL_CONTROLLER_AXIS_RIGHTX), ry = invert(axis(SDL_CONTROLLER_AXIS_RIGHTY));
      (void) transport.send_gamepad_state(static_cast<uint8_t>(&p - pads_.data()), ++pad_seq_, buttons, lt, rt, lx, ly, rx, ry);
      p.active = !neutral && (buttons || lt || rt || lx || ly || rx || ry);
    }

  public:
    static constexpr uint8_t trigger(int axis) {
      return uint8_t((std::clamp(axis, 0, 32767) * 255 + 16383) / 32767);
    }

    static constexpr int16_t invert(int16_t v) {
      return static_cast<int16_t>(std::min(32767, -int(v)));
    }

    static bool project(const SDL_TouchFingerEvent &f, int w, int h, SDL_Rect dst, bool pressed, VibeCTouchContact &c) {
      if (dst.w < 1 || dst.h < 1 || w < 1 || h < 1 || !std::isfinite(f.x) || !std::isfinite(f.y)) {
        return false;
      }
      const float x = (f.x * w - dst.x) / dst.w, y = (f.y * h - dst.y) / dst.h;
      if (pressed && (x < 0 || x > 1 || y < 0 || y > 1)) {
        return false;
      }
      c.norm_x = std::clamp(x, 0.f, 1.f);
      c.norm_y = std::clamp(y, 0.f, 1.f);
      c.pressure = std::isfinite(f.pressure) ? std::clamp(f.pressure, 0.f, 1.f) : 0.f;
      return true;
    }

    void cancel(VspStreamTransport &transport) {
      if (std::any_of(fingers_.begin(), fingers_.end(), [](auto f) {
            return f.held;
          })) {
        VibeCTouchContact cancel {};
        cancel.tool_type = VSP_TOUCH_TOOL_FINGER;
        cancel.phase = VSP_TOUCH_PHASE_CANCEL_ALL;
        touch(transport.raw_client_handle(), cancel);
        fingers_ = {};
      }
      for (auto &pad : pads_) {
        sync(transport, pad, true);
      }
    }

    void close(VspStreamTransport &transport) {
      cancel(transport);
      for (auto &pad : pads_) {
        if (pad.device) {
          SDL_GameControllerClose(pad.device);
        }
      }
      pads_ = {};
    }

    bool on_event(VspStreamTransport &transport, const StagePreferences &prefs, const SDL_Event &event, int w, int h, SDL_Rect dst, bool allowed) {
      if (event.type == SDL_WINDOWEVENT) {
        if (event.window.event == SDL_WINDOWEVENT_FOCUS_LOST) {
          focus_ = false;
          cancel(transport);
        }
        if (event.window.event == SDL_WINDOWEVENT_FOCUS_GAINED) {
          focus_ = true;
        }
      }
      if (event.type == SDL_CONTROLLERDEVICEADDED) {
        add(event.cdevice.which);
        return true;
      }
      if (event.type == SDL_CONTROLLERDEVICEREMOVED) {
        for (auto &p : pads_) {
          if (p.device && p.id == event.cdevice.which) {
            sync(transport, p, true);
            SDL_GameControllerClose(p.device);
            p = {};
          }
        }
        return true;
      }
      if (event.type == SDL_CONTROLLERAXISMOTION || event.type == SDL_CONTROLLERBUTTONUP ||
          event.type == SDL_CONTROLLERBUTTONDOWN) {
        auto which = event.type == SDL_CONTROLLERAXISMOTION ? event.caxis.which : event.cbutton.which;
        for (auto &p : pads_) {
          if (p.device && p.id == which) {
            sync(transport, p, !allowed || !focus_ || !prefs.gamepad_input, &event);
          }
        }
        return true;
      }
      if ((event.type == SDL_MOUSEMOTION && event.motion.which == SDL_TOUCH_MOUSEID) ||
          ((event.type == SDL_MOUSEBUTTONUP || event.type == SDL_MOUSEBUTTONDOWN) && event.button.which == SDL_TOUCH_MOUSEID)) {
        return true;
      }
      if (event.type != SDL_FINGERDOWN && event.type != SDL_FINGERUP && event.type != SDL_FINGERMOTION) {
        return false;
      }
      const auto &f = event.tfinger;
      if (!prefs.direct_touch || f.touchId == SDL_MOUSE_TOUCHID) {
        return true;
      }
  #if defined(__APPLE__)
      // Cocoa may also report a Magic Trackpad as raw, indirect touches.
      // They use pad-local coordinates and duplicate the pointer/wheel path.
      if (SDL_GetTouchDeviceType(f.touchId) != SDL_TOUCH_DEVICE_DIRECT) {
        return true;
      }
  #endif
      bool down = event.type == SDL_FINGERDOWN, up = event.type == SDL_FINGERUP;
      auto it = std::find_if(fingers_.begin(), fingers_.end(), [&](const auto &item) {
        return item.held && item.touch == f.touchId && item.id == f.fingerId;
      });
      if (!allowed || !focus_) {
        if (it != fingers_.end()) {
          cancel(transport);
        }
        return true;
      }
      if (down) {
        if (it != fingers_.end()) {
          return true;
        }
        it = std::find_if(fingers_.begin(), fingers_.end(), [](auto item) {
          return !item.held;
        });
      }
      if (it == fingers_.end()) {
        return true;
      }
      VibeCTouchContact point {};
      if (!project(f, w, h, dst, down, point)) {
        if (!down) {
          cancel(transport);
        }
        return true;
      }
      *it = {f.touchId, f.fingerId, !up};
      point.pointer_id = static_cast<uint32_t>(it - fingers_.begin());
      point.tool_type = VSP_TOUCH_TOOL_FINGER;
      point.phase = down ? VSP_TOUCH_PHASE_DOWN : up ? VSP_TOUCH_PHASE_UP :
                                                       VSP_TOUCH_PHASE_MOVE;
      touch(transport.raw_client_handle(), point);
      return true;
    }
  };
}  // namespace vibe::stage
#endif
