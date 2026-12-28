#pragma once
#if defined(VIBE_WITH_VSP_QUIC_FFI) && defined(VIBE_HAS_SDL2)

#include "src/vibe_quic/vibe_quic_ffi.h"
#include <SDL.h>
#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>

namespace vibe::stage {
  // SDL instance IDs can change on a reconnect. Only the index of the owning
  // slot is sent to the host, never the local joystick ID.
  struct StageGamepadDevice {
    SDL_GameController *device;
    uint64_t client;
    uint8_t slot;

    static uint8_t supported(SDL_GameController *device) {
      uint8_t flags = 0;
#if SDL_VERSION_ATLEAST(2, 0, 18)
      if (SDL_GameControllerHasRumble(device)) flags |= VSP_GAMEPAD_RUMBLE;
#endif
#if SDL_VERSION_ATLEAST(2, 0, 14)
      if (SDL_GameControllerHasSensor(device, SDL_SENSOR_ACCEL)) flags |= VSP_GAMEPAD_ACCEL;
      if (SDL_GameControllerHasSensor(device, SDL_SENSOR_GYRO)) flags |= VSP_GAMEPAD_GYRO;
#endif
      return flags;
    }
    bool sensor(uint8_t flag, bool on) const {
#if SDL_VERSION_ATLEAST(2, 0, 14)
      const auto type = flag == VSP_GAMEPAD_ACCEL ? SDL_SENSOR_ACCEL : SDL_SENSOR_GYRO;
      return SDL_GameControllerSetSensorEnabled(device, type, on ? SDL_TRUE : SDL_FALSE) == 0;
#else
      return false;
#endif
    }
    bool rumble(uint16_t low, uint16_t high, uint16_t ms) const {
#if SDL_VERSION_ATLEAST(2, 0, 9)
      return SDL_GameControllerRumble(device, low, high, ms) == 0;
#else
      return false;
#endif
    }
    bool offer(uint8_t flags) const {
      return client && vibe_client_set_gamepad_capabilities(client, slot, flags) == 0;
    }
    int allowed() const { return vibe_client_gamepad_allowed_capabilities(client, slot); }
    void send(uint8_t kind, uint64_t us, const std::array<float,3> &v) const {
      (void)vibe_client_send_gamepad_motion(client, slot, kind, us, v[0], v[1], v[2]);
    }
  };

  class StageGamepadFeedback {
  public:
    enum class Motion { Unsupported, Available, Waiting, Failed, Active };
  private:
    struct Sample {
      std::array<float,3> xyz {};
      uint64_t sent_us = 0;
      bool pending = false;
    };
    std::array<Sample,2> samples_ {};
    static constexpr uint8_t motion = VSP_GAMEPAD_ACCEL | VSP_GAMEPAD_GYRO;
    static constexpr uint8_t sensors[] = {VSP_GAMEPAD_ACCEL, VSP_GAMEPAD_GYRO};
    static constexpr uint8_t kinds[] = {VSP_GAMEPAD_MOTION_ACCEL, VSP_GAMEPAD_MOTION_GYRO};
    uint8_t supported_ = 0, offered_ = 0, allowed_ = 0, enabled_ = 0;
    Motion last_motion_ = Motion::Unsupported;
    bool bound_ = false, rumbling_ = false, close_required_ = false;
    template<class Device>
    void stop_rumble(const Device &device) {
      if (rumbling_) device.rumble(0, 0, 0);
      rumbling_ = false;
    }

    template<class Device>
    void authorize(const Device &device, int flags) {
      const uint8_t next = flags > 0 ? (flags & offered_) : 0;
      if (next == allowed_) return;
      if (!(next & VSP_GAMEPAD_RUMBLE)) stop_rumble(device);
      for (size_t i = 0; i < samples_.size(); ++i) {
        const uint8_t flag = sensors[i];
        if (!((allowed_ ^ next) & flag)) continue;
        samples_[i] = {};
        if (next & flag) {
          if (device.sensor(flag, true)) enabled_ |= flag;
        } else if (enabled_ & flag) {
          // Some drivers retain the last enabled sensor on a stop failure.
          // The owning slot must close its SDL handle instead of leaving it live.
          if (!device.sensor(flag, false)) close_required_ = true;
          enabled_ &= ~flag;
        }
      }
      allowed_ = next;
      if (next & motion) last_motion_ = enabled_ ? Motion::Active : Motion::Failed;
      else if (offered_ & motion) last_motion_ = Motion::Waiting;
    }

  public:
    Motion motion_status() const { return last_motion_; }
    void connected(uint8_t capabilities) {
      supported_ = capabilities;
      last_motion_ = (supported_ & motion) ? Motion::Available : Motion::Unsupported;
    }
    bool bound() const { return bound_; }
    bool close_required() const { return close_required_; }
    bool can_rumble() const { return (allowed_ & VSP_GAMEPAD_RUMBLE) != 0; }
    template<class Device>
    void bind(const Device &device, bool want_motion) {
      if (bound_) return;
      const uint8_t flags = supported_ & (VSP_GAMEPAD_RUMBLE | (want_motion ? motion : 0));
      offered_ = device.offer(flags) ? flags : 0;
      bound_ = true;
      if (supported_ & motion) last_motion_ = want_motion ? Motion::Waiting : Motion::Available;
    }
    // The all-up snapshot must retain the current type while a menu is open.
    // Clear the local queues afterwards without unplugging the virtual pad.
    template<class Device>
    void suspend(const Device &device) {
      if (!bound_) return;
      const auto status = last_motion_;
      authorize(device, 0);
      last_motion_ = status;
      device.offer(0);
      bound_ = false;
      offered_ = 0;
    }
    template<class Device>
    void play(const Device &device, const VibeCGamepadRumble &command) {
      if (close_required_ || !can_rumble() || command.controller_id != device.slot) return;
      // SDL treats a non-zero strength with a zero timeout as indefinite.
      if (!command.duration_ms || !(command.low || command.high)) {
        stop_rumble(device);
        return;
      }
      if (device.rumble(command.low, command.high, std::min<uint16_t>(500, command.duration_ms)))
        rumbling_ = true;
    }
    // SDL provides m/s² including gravity and rad/s in the same right-handed
    // frame as VSP. Keep only the newest sample per sensor per event batch.
    void sample(uint8_t flag, const float *v) {
      if (!(enabled_ & flag) || (flag != VSP_GAMEPAD_ACCEL && flag != VSP_GAMEPAD_GYRO)) return;
      if (!std::isfinite(v[0]) || !std::isfinite(v[1]) || !std::isfinite(v[2])) return;
      auto &s = samples_[flag == VSP_GAMEPAD_ACCEL ? 0 : 1];
      s.xyz = {v[0], v[1], v[2]};
      s.pending = true;
    }
    template<class Device>
    void pump(const Device &device, uint64_t us) {
      if (!bound_ || !offered_) return;
      authorize(device, device.allowed());
      if (!enabled_ || close_required_) return;
      for (size_t i = 0; i < samples_.size(); ++i) {
        auto &s = samples_[i];
        if (!s.pending || (s.sent_us && us < s.sent_us + 8000)) continue;
        device.send(kinds[i], us, s.xyz);
        s.sent_us = us;
        s.pending = false;
      }
    }
  };
}
#endif
