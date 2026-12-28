#pragma once

#include "src/vibe_quic/vibe_quic_ffi.h"
#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <numbers>

namespace vibe::host_daemon::pad {
  using Clock = std::chrono::steady_clock;
  using Event = VibeCServerGamepadEvent;
  constexpr uint8_t sensors = VSP_GAMEPAD_ACCEL | VSP_GAMEPAD_GYRO;
  constexpr uint8_t extensions = sensors | VSP_GAMEPAD_RUMBLE;
  constexpr unsigned slots = 4;

  constexpr bool neutral(const Event &e) {
    return !(e.button_flags || e.lt || e.rt || e.lx || e.ly || e.rx || e.ry);
  }

  constexpr bool valid(const Event &e) {
    if (e.track_id || e.controller_id >= slots) return false;
    if (e.reserved == VSP_GAMEPAD_REMOVED) return neutral(e);
    return !(e.reserved & ~uint32_t(extensions));
  }

  constexpr uint8_t motion_capability(uint8_t kind) {
    if (kind == VSP_GAMEPAD_MOTION_ACCEL) return VSP_GAMEPAD_ACCEL;
    if (kind == VSP_GAMEPAD_MOTION_GYRO) return VSP_GAMEPAD_GYRO;
    return 0;
  }

  constexpr uint16_t motor(uint8_t magnitude) {
    return static_cast<uint16_t>(magnitude * 257u);
  }

  struct PendingMotion {
    VibeCGamepadMotion motion {};
    Clock::time_point received {};
    bool fresh(Clock::time_point now) const {
      return motion.timestamp_us && now - received < std::chrono::milliseconds(100);
    }
  };

  // DS4 USB hat codes run clockwise from north. Opposite directions cancel.
  constexpr uint16_t buttons(const Event &e) {
    constexpr uint16_t hats[] {7, 0, 1, 6, 8, 2, 5, 4, 3};
    const auto f = e.button_flags;
    const int x = int(bool(f & 8)) - int(bool(f & 4));
    const int y = int(bool(f & 2)) - int(bool(f & 1));
    const auto hat = hats[(y + 1) * 3 + x + 1];
    return static_cast<uint16_t>(hat | (f & 0x300) | ((f & 0xc0) << 8) |
      ((f & 0x10) << 9) | ((f & 0x20) << 7) | ((f & 0x3000) >> 7) |
      ((f & 0x4000) >> 10) | ((f & 0x8000) >> 8) |
      (e.lt ? 0x400 : 0) | (e.rt ? 0x800 : 0));
  }

  constexpr uint8_t axis(int value) {
    return static_cast<uint8_t>((std::clamp(value, -32768, 32767) + 32768) >> 8);
  }

  // Keep the ViGEm DS4 calibration used by Vibepollo's input_gamepad_reports.h.
  // The wire axes already match the virtual controller. Gravity is +Y at rest.
  class Ds4State {
    using Vector = std::array<float, 3>;
    static constexpr Vector gravity {0, 9.80665f, 0};
    struct Sample {
      uint64_t timestamp = 0;
      Clock::time_point arrived {};
      Vector values {};
      bool fresh(Clock::time_point now) const {
        return timestamp && now - arrived < std::chrono::milliseconds(200);
      }
    };
    Sample accel_, gyro_;
    uint8_t counter_ = 0;
    static int16_t calibrated(float value, float bias, float scale) {
      return static_cast<int16_t>(std::clamp((std::trunc(value) + bias) / scale, -32768.f, 32767.f));
    }

  public:
    Clock::time_point expiry(Clock::time_point now) const {
      auto deadline = Clock::time_point::max();
      for (const auto *sample : {&accel_, &gyro_}) {
        if (sample->fresh(now))
          deadline = std::min(deadline, sample->arrived + std::chrono::milliseconds(200));
      }
      return deadline;
    }
    bool accept(const VibeCGamepadMotion &m, uint8_t flags, Clock::time_point now) {
      if (!(motion_capability(m.kind) & flags) || !m.timestamp_us || m.reserved ||
          !std::isfinite(m.x) || !std::isfinite(m.y) || !std::isfinite(m.z)) return false;
      auto &sample = m.kind == VSP_GAMEPAD_MOTION_ACCEL ? accel_ : gyro_;
      if (m.timestamp_us <= sample.timestamp) return false;
      sample = {m.timestamp_us, now, {m.x, m.y, m.z}};
      return true;
    }

    template<typename Report>
    void write(Report &r, const Event &e, Clock::time_point now) {
      if (!(e.reserved & VSP_GAMEPAD_GYRO)) gyro_ = {};
      if (!(e.reserved & VSP_GAMEPAD_ACCEL)) accel_ = {};
      r.bThumbLX = axis(e.lx);
      r.bThumbLY = axis(-int(e.ly));
      r.bThumbRX = axis(e.rx);
      r.bThumbRY = axis(-int(e.ry));
      r.wButtons = buttons(e);
      r.bSpecial = static_cast<uint8_t>(((counter_++ & 63u) << 2) | ((e.button_flags >> 10) & 1));
      r.bTriggerL = e.lt;
      r.bTriggerR = e.rt;
      // Use the host monotonic clock for every report, including button-only
      // updates and the final sensor reset. The DS4 clock wraps at 16 bits.
      const auto ns = std::chrono::duration_cast<std::chrono::nanoseconds>(now.time_since_epoch());
      r.wTimestamp = static_cast<uint16_t>(ns.count() / 5333);
      r.bBatteryLvl = 0xff;
      r.bBatteryLvlSpecial = 0x1a;
      r.bTouchPacketsN = 1;
      r.sCurrentTouch.bIsUpTrackingNum1 = r.sCurrentTouch.bIsUpTrackingNum2 = 0x80;
      const auto a = accel_.fresh(now) ? accel_.values : gravity;
      const auto g = gyro_.fresh(now) ? gyro_.values : Vector {};
      constexpr float counts_per_g = 8192.f / 9.80665f;
      constexpr float counts_per_rad = 16.f * 180.f / std::numbers::pi_v<float>;
      r.wAccelX = calibrated(a[0] * counts_per_g, -297, 1.010796f);
      r.wAccelY = calibrated(a[1] * counts_per_g, -42, 1.014614f);
      r.wAccelZ = calibrated(a[2] * counts_per_g, -512, 1.024768f);
      r.wGyroX = calibrated(g[0] * counts_per_rad, 1, .977596f);
      r.wGyroY = calibrated(g[1] * counts_per_rad, 0, .972370f);
      r.wGyroZ = calibrated(g[2] * counts_per_rad, 0, .971550f);
    }
  };
}
