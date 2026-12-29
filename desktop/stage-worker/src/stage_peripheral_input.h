#pragma once
#if defined(VIBE_WITH_VSP_QUIC_FFI) && defined(VIBE_HAS_SDL2)
#include "stage_gamepad_feedback.h"
#include "stage_preferences.h"
#include "vsp_stream_transport.h"
#include "src/vibe_quic/vibe_quic_ffi.h"
#include <SDL.h>
#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <cstdint>

namespace vibe::stage {
  // Preserve slot identities across hotplug and SDL's 64-bit touch identifiers.
  class StagePeripheralInput {
    struct Finger { SDL_TouchID touch {}; SDL_FingerID id {}; bool held = false; };
    struct Pad {
      SDL_GameController *device = nullptr;
      SDL_JoystickID id = -1;
      StageGamepadFeedback feedback;
      bool used = false, send_failed = false;
    };
    std::array<Finger, VSP_MAX_TOUCH_CONTACTS_PER_FRAME> fingers_ {};
    std::array<Pad, 4> pads_ {};
    uint32_t touch_seq_ = 0, pad_seq_ = 0;
    bool focus_ = true, motion_ = false;
    static constexpr std::array<uint16_t, 15> masks {
      0x1000,0x2000,0x4000,0x8000,0x0020,0x0400,0x0010,0x0040,
      0x0080,0x0100,0x0200,0x0001,0x0002,0x0004,0x0008
    };
    void touch(uint64_t handle, const VibeCTouchContact &contact) {
      if (!handle) return;
      const auto now = std::chrono::steady_clock::now().time_since_epoch();
      VibeCTouchFrameInfo info {0, ++touch_seq_,
        static_cast<uint64_t>(std::chrono::duration_cast<std::chrono::microseconds>(now).count()), 1, 0};
      (void)vibe_client_send_touch_frame(handle, &info, &contact, 1);
    }
    void add(int index) {
      if (!SDL_IsGameController(index)) return;
      for (auto &p : pads_) if (!p.device) {
        auto *device = SDL_GameControllerOpen(index);
        if (!device) break;
        const auto id = SDL_JoystickInstanceID(SDL_GameControllerGetJoystick(device));
        if (id < 0 || std::any_of(pads_.begin(), pads_.end(), [id](const Pad &s) { return s.id == id; })) {
          SDL_GameControllerClose(device);
          break;
        }
        p.device = device;
        p.id = id;
        p.feedback.connected(StageGamepadDevice::supported(device));
        break;
      }
    }
    StageGamepadDevice endpoint(VspStreamTransport &transport, Pad &p) {
      return {p.device, transport.raw_client_handle(), static_cast<uint8_t>(&p - pads_.data())};
    }
    void close_pad(Pad &p) {
      if (p.device) SDL_GameControllerClose(p.device);
      p = {};
      if (motion_status() == Motion::Unsupported) motion_ = false;
    }
    void unplug(VspStreamTransport &transport, const StageGamepadDevice &device) {
      if (device.offer(VSP_GAMEPAD_REMOVED))
        (void)transport.send_gamepad_state(device.slot, ++pad_seq_, 0, 0, 0, 0, 0, 0, 0);
    }
    void release(VspStreamTransport &transport, Pad &p, bool remove = false) {
      if (!p.device || !p.used || (!remove && !p.feedback.bound() && !p.send_failed)) return;
      const auto device = endpoint(transport, p);
      if (remove) unplug(transport, device);
      else if (device.client) {
        if (p.send_failed) p.feedback.bind(device, motion_);
        (void)transport.send_gamepad_state(device.slot, ++pad_seq_, 0, 0, 0, 0, 0, 0, 0);
      }
      p.feedback.suspend(device);
      p.send_failed = false;
      if (remove) p.used = false;
      if (p.feedback.close_required()) {
        if (!remove) unplug(transport, device);
        close_pad(p);
      }
    }
    void sync(VspStreamTransport &transport, Pad &p, const SDL_Event *event = nullptr) {
      const auto device = endpoint(transport, p);
      if (!device.client) return;
      p.feedback.bind(device, motion_);
      uint32_t buttons = 0;
      if (event) {
        for (int i = 0; i < int(masks.size()); ++i)
          if (SDL_GameControllerGetButton(p.device, SDL_GameControllerButton(i))) buttons |= masks[i];
        if (event->type != SDL_CONTROLLERAXISMOTION && event->cbutton.button < masks.size()) {
          const auto bit = masks[event->cbutton.button];
          if (event->type == SDL_CONTROLLERBUTTONDOWN) buttons |= bit;
          else buttons &= ~uint32_t(bit);
        }
      }
      auto axis = [&](SDL_GameControllerAxis key) -> int16_t {
        return event ? SDL_GameControllerGetAxis(p.device, key) : 0;
      };
      auto lt = trigger(axis(SDL_CONTROLLER_AXIS_TRIGGERLEFT)), rt = trigger(axis(SDL_CONTROLLER_AXIS_TRIGGERRIGHT));
      auto lx = axis(SDL_CONTROLLER_AXIS_LEFTX), ly = invert(axis(SDL_CONTROLLER_AXIS_LEFTY));
      auto rx = axis(SDL_CONTROLLER_AXIS_RIGHTX), ry = invert(axis(SDL_CONTROLLER_AXIS_RIGHTY));
      p.send_failed = transport.send_gamepad_state(device.slot, ++pad_seq_, buttons, lt, rt, lx, ly, rx, ry) != 0;
      if (!p.send_failed) p.used = true;
      else {
        // Do not retry on each idle iteration. A real input event can resume
        // delivery, and focus loss must still release a previously used pad.
        p.feedback.suspend(device);
        if (p.feedback.close_required()) release(transport, p, true);
      }
    }
  public:
    static constexpr uint8_t trigger(int axis) { return uint8_t((std::clamp(axis,0,32767)*255 + 16383)/32767); }
    static constexpr int16_t invert(int16_t v) { return static_cast<int16_t>(std::min(32767, -int(v))); }
    static bool project(const SDL_TouchFingerEvent &f, int w, int h, SDL_Rect dst,
                        bool pressed, VibeCTouchContact &c) {
      if (dst.w < 1 || dst.h < 1 || w < 1 || h < 1 || !std::isfinite(f.x) || !std::isfinite(f.y)) return false;
      const float x=(f.x*w-dst.x)/dst.w, y=(f.y*h-dst.y)/dst.h;
      if (pressed && (x<0 || x>1 || y<0 || y>1)) return false;
      c.norm_x = std::clamp(x,0.f,1.f);
      c.norm_y = std::clamp(y,0.f,1.f);
      c.pressure = std::isfinite(f.pressure) ? std::clamp(f.pressure,0.f,1.f) : 0.f;
      return true;
    }
    void cancel(VspStreamTransport &transport) {
      if (std::any_of(fingers_.begin(),fingers_.end(),[](auto f){return f.held;})) {
        VibeCTouchContact cancel {};
        cancel.tool_type = VSP_TOUCH_TOOL_FINGER;
        cancel.phase = VSP_TOUCH_PHASE_CANCEL_ALL;
        touch(transport.raw_client_handle(),cancel);
        fingers_ = {};
      }
      for (auto &pad : pads_) release(transport, pad);
    }
    using Motion = StageGamepadFeedback::Motion;
    Motion motion_status() const {
      auto status = Motion::Unsupported;
      for (const auto &p : pads_) if (p.device) status = std::max(status, p.feedback.motion_status());
      return status;
    }
    bool motion_requested() const { return motion_; }
    void request_motion(bool enable) { motion_ = enable && motion_status() != Motion::Unsupported; }
    void disable_gamepads(VspStreamTransport &transport) {
      motion_ = false;
      for (auto &p : pads_) release(transport, p, true);
    }
    void close(VspStreamTransport &transport) {
      disable_gamepads(transport);
      cancel(transport);
      for (auto &pad : pads_) if (pad.device) SDL_GameControllerClose(pad.device);
      pads_ = {};
    }
    // Process device lifetime even when an overlay consumes all user input.
    bool gamepad_device(VspStreamTransport &transport, const SDL_Event &event) {
      if (event.type == SDL_CONTROLLERDEVICEADDED) { add(event.cdevice.which); return true; }
      if (event.type != SDL_CONTROLLERDEVICEREMOVED && event.type != SDL_CONTROLLERDEVICEREMAPPED) return false;
      for (auto &p : pads_) if (p.device && p.id == event.cdevice.which) {
        const bool removed = event.type == SDL_CONTROLLERDEVICEREMOVED;
        release(transport, p, removed);
        if (removed) close_pad(p);
        else if (p.device) p.feedback.connected(StageGamepadDevice::supported(p.device));
      }
      if (motion_status() == Motion::Unsupported) motion_ = false;
      return true;
    }
    void pump_gamepads(VspStreamTransport &transport, SDL_Window *window, bool allowed) {
      if (std::none_of(pads_.begin(), pads_.end(), [](const Pad &p) { return p.used; })) return;
      const auto handle = transport.raw_client_handle();
      const bool focused = allowed && handle && focus_ && SDL_GetKeyboardFocus() == window &&
          !(SDL_GetWindowFlags(window) & (SDL_WINDOW_MINIMIZED | SDL_WINDOW_HIDDEN));
      bool rumble = false;
      for (auto &p : pads_) if (p.used) {
        if (!focused) { release(transport, p); continue; }
        if (p.send_failed) continue;
        if (!p.feedback.bound()) sync(transport, p);
        if (!p.device || !p.feedback.bound()) continue;
        const auto now = std::chrono::steady_clock::now().time_since_epoch();
        p.feedback.pump(endpoint(transport, p), std::chrono::duration_cast<std::chrono::microseconds>(now).count());
        if (p.feedback.close_required()) { release(transport, p, true); continue; }
        rumble |= p.feedback.can_rumble();
      }
      if (!rumble) return;
      VibeCGamepadRumble command {};
      for (int i = 0; i < 16 && vibe_client_pop_gamepad_rumble(handle, &command) == 1; ++i) {
        if (command.controller_id >= pads_.size()) continue;
        auto &p = pads_[command.controller_id];
        if (p.device && p.used) p.feedback.play(endpoint(transport, p), command);
      }
    }
    bool on_event(VspStreamTransport &transport, const StagePreferences &prefs, const SDL_Event &event,
                  int w, int h, SDL_Rect dst, bool allowed) {
      if (event.type == SDL_WINDOWEVENT) {
        if (event.window.event == SDL_WINDOWEVENT_FOCUS_LOST) { focus_ = false; cancel(transport); }
        if (event.window.event == SDL_WINDOWEVENT_FOCUS_GAINED) focus_ = true;
      }
#if SDL_VERSION_ATLEAST(2, 0, 14)
      if (event.type == SDL_CONTROLLERSENSORUPDATE) {
        const auto &e = event.csensor;
        if (!allowed || !focus_ || !prefs.gamepad_input || !motion_) return true;
        for (auto &p : pads_) if (p.device && p.id == e.which) {
          if (e.sensor == SDL_SENSOR_ACCEL) p.feedback.sample(VSP_GAMEPAD_ACCEL, e.data);
          if (e.sensor == SDL_SENSOR_GYRO) p.feedback.sample(VSP_GAMEPAD_GYRO, e.data);
        }
        return true;
      }
#endif
      if (event.type == SDL_CONTROLLERAXISMOTION || event.type == SDL_CONTROLLERBUTTONUP ||
          event.type == SDL_CONTROLLERBUTTONDOWN) {
        auto which = event.type == SDL_CONTROLLERAXISMOTION ? event.caxis.which : event.cbutton.which;
        for (auto &p : pads_) if (p.device && p.id == which) {
          if (allowed && focus_ && prefs.gamepad_input) sync(transport,p,&event);
          else release(transport,p);
        }
        return true;
      }
      if ((event.type == SDL_MOUSEMOTION && event.motion.which == SDL_TOUCH_MOUSEID) ||
          ((event.type == SDL_MOUSEBUTTONUP || event.type == SDL_MOUSEBUTTONDOWN) && event.button.which == SDL_TOUCH_MOUSEID))
        return true;
      if (event.type != SDL_FINGERDOWN && event.type != SDL_FINGERUP && event.type != SDL_FINGERMOTION) return false;
      const auto &f = event.tfinger;
      if (!prefs.direct_touch || f.touchId == SDL_MOUSE_TOUCHID) return true;
#if defined(__APPLE__)
      // Cocoa may also report a Magic Trackpad as raw, indirect touches.
      // They use pad-local coordinates and duplicate the pointer/wheel path.
      if (SDL_GetTouchDeviceType(f.touchId) != SDL_TOUCH_DEVICE_DIRECT) return true;
#endif
      bool down = event.type == SDL_FINGERDOWN, up = event.type == SDL_FINGERUP;
      auto it = std::find_if(fingers_.begin(),fingers_.end(),[&](const auto &item) {
        return item.held && item.touch == f.touchId && item.id == f.fingerId;
      });
      if (!allowed || !focus_) {
        if (it != fingers_.end()) cancel(transport);
        return true;
      }
      if (down) {
        if (it != fingers_.end()) return true;
        it = std::find_if(fingers_.begin(),fingers_.end(),[](auto item) {return !item.held;});
      }
      if (it == fingers_.end()) return true;
      VibeCTouchContact point {};
      if (!project(f,w,h,dst,down,point)) { if (!down) cancel(transport); return true; }
      *it = {f.touchId, f.fingerId, !up};
      point.pointer_id = static_cast<uint32_t>(it - fingers_.begin());
      point.tool_type = VSP_TOUCH_TOOL_FINGER;
      point.phase = down ? VSP_TOUCH_PHASE_DOWN : up ? VSP_TOUCH_PHASE_UP : VSP_TOUCH_PHASE_MOVE;
      touch(transport.raw_client_handle(),point);
      return true;
    }
  };
}
#endif
