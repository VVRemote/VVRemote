#include "host_gamepad_feedback.h"
#include "test_host_linux_rumble.h"
#include "test_host_vigem_output.h"

#include <limits>

namespace {
  using namespace vibe::host_daemon;
  using namespace std::chrono_literals;

  struct Report {
    uint8_t bThumbLX, bThumbLY, bThumbRX, bThumbRY, bSpecial, bTriggerL, bTriggerR;
    uint8_t bBatteryLvl, bBatteryLvlSpecial, bTouchPacketsN;
    uint16_t wButtons, wTimestamp;
    int16_t wAccelX, wAccelY, wAccelZ, wGyroX, wGyroY, wGyroZ;
    struct { uint8_t bIsUpTrackingNum1, bIsUpTrackingNum2; } sCurrentTouch;
  };

  bool reports() {
    static_assert(pad::motor(0) == 0 && pad::motor(127) == 32639 && pad::motor(255) == 65535);
    static_assert(pad::buttons({}) == 8);
    static_assert(pad::buttons({.button_flags = 9}) == 1);
    static_assert(pad::buttons({.button_flags = 6}) == 5);
    static_assert(pad::buttons({.button_flags = 15}) == 8);
    static_assert(pad::buttons({.button_flags = 0x1000}) == 0x28);
    static_assert(pad::buttons({.button_flags = 0x8000}) == 0x88);
    static_assert(pad::buttons({.button_flags = 0xffff, .lt = 1, .rt = 2}) == 0xfff8);
    static_assert(!pad::valid({.controller_id = 4}));
    static_assert(!pad::valid({.track_id = 1}));
    static_assert(!pad::valid({.reserved = 9}));
    static_assert(!pad::valid({.lt = 1, .reserved = VSP_GAMEPAD_REMOVED}));
    static_assert(pad::valid({.controller_id = 3, .reserved = VSP_GAMEPAD_REMOVED}));
    static_assert(pad::valid({.reserved = 7}));
    pad::Event event {.button_flags = 0x1401, .lx = -32768, .ly = -32768,
                      .rx = 32767, .ry = 32767, .lt = 42, .rt = 255, .reserved = 7};
    pad::Ds4State ds;
    const pad::Clock::time_point start {};
    Report r {};
    ds.write(r, event, start);
    if (r.bThumbLX || r.bThumbLY != 255 || r.bThumbRX != 255 || r.bThumbRY ||
        r.wButtons != 0x0c20 || r.bSpecial != 1 || r.bTriggerL != 42 || r.bTriggerR != 255 ||
        r.sCurrentTouch.bIsUpTrackingNum1 != 128 || r.sCurrentTouch.bIsUpTrackingNum2 != 128) return false;
    const auto resting = r;
    VibeCGamepadMotion a {200, 9.80665f, -9.80665f, 0, 0, VSP_GAMEPAD_MOTION_ACCEL, 0};
    const pad::PendingMotion pending {a, start};
    if (!pending.fresh(start + 99ms) || pending.fresh(start + 100ms)) return false;
    VibeCGamepadMotion g {100, std::numbers::pi_v<float>, -std::numbers::pi_v<float>, 0,
                          0, VSP_GAMEPAD_MOTION_GYRO, 0};
    if (ds.accept(a, VSP_GAMEPAD_GYRO, start) || ds.accept(g, VSP_GAMEPAD_ACCEL, start)) return false;
    if (!ds.accept(a, 7, start) || !ds.accept(g, 7, start) || ds.accept(a, 7, start)) return false;
    if (ds.expiry(start) != start + 200ms) return false;
    g.timestamp_us = 99;
    if (ds.accept(g, 7, start)) return false;
    ds.write(r, event, start + 10ms);
    if (r.wTimestamp != 1875 || r.wButtons != resting.wButtons || (r.bSpecial >> 2) != 1 ||
        r.wAccelX < 7800 || r.wAccelY > -8100 || r.wGyroX < 2940 || r.wGyroX > 2950 ||
        r.wGyroY > -2950 || r.wGyroZ != 0) return false;
    g.timestamp_us = 101;
    g.x = std::numeric_limits<float>::quiet_NaN();
    if (ds.accept(g, 7, start)) return false;
    g.x = 500;
    g.y = -500;
    if (!ds.accept(g, 7, start + 50ms)) return false;
    if (ds.expiry(start + 200ms) != start + 250ms ||
        ds.expiry(start + 250ms) != pad::Clock::time_point::max()) return false;
    ds.write(r, event, start + 200ms);
    if (r.wAccelX != resting.wAccelX || r.wAccelY != resting.wAccelY ||
        r.wGyroX != 32767 || r.wGyroY != -32768) return false;
    ds.write(r, event, start + 250ms);
    if (r.wGyroX != resting.wGyroX || r.wGyroY != resting.wGyroY) return false;
    ds.write(r, {}, start + 300ms);
    return r.bThumbLX == 128 && r.bThumbLY == 128 && r.wButtons == 8 && !(r.bSpecial & 3);
  }

  bool bounded_queue() {
    pad::InputQueue q;
    q.push({.controller_id = 1, .reserved = VSP_GAMEPAD_REMOVED});
    q.push({.controller_id = 2});
    for (unsigned i = 0; i < 2048; ++i) q.push({.button_flags = i});
    q.push({.controller_id = 3});
    if (q.take().reserved != VSP_GAMEPAD_REMOVED || q.take().controller_id != 2) return false;
    unsigned count = 2, latest = 0;
    while (!q.empty()) {
      const auto event = q.take();
      ++count;
      if (event.controller_id == 3) return q.empty() && count == 128 && latest == 2047;
      latest = event.button_flags;
    }
    return false;
  }

  bool replacement() {
    pad::InputQueue queue;
    queue.push({.button_flags = 1, .controller_id = 2});
    queue.push({.controller_id = 2, .reserved = VSP_GAMEPAD_REMOVED});
    queue.push({.button_flags = 2, .controller_id = 2});
    for (unsigned i = 0; i < 1024; ++i) queue.push({.controller_id = 3, .reserved = VSP_GAMEPAD_REMOVED});
    const auto removed = queue.take();
    const auto latest = queue.take();
    return removed.controller_id == 2 && removed.reserved == VSP_GAMEPAD_REMOVED &&
           latest.controller_id == 2 && latest.button_flags == 2;
  }

  bool feedback() {
    static unsigned sets = 0, sends = 0;
    static uint8_t flags = 0;
    static bool valid = true, rate_limited = false;
    static pad::Motors motors {};
    GamepadChannel c {22, 55,
      [](uint64_t server, uint64_t session, uint8_t id, uint8_t f) {
        valid &= server == 22 && session == 55 && id == 2;
        flags = f;
        ++sets;
        return 0;
      },
      [](uint64_t server, uint64_t session, uint8_t id, uint16_t low, uint16_t high, uint16_t duration) {
        valid &= server == 22 && session == 55 && id == 2 && (flags & VSP_GAMEPAD_RUMBLE);
        valid &= (low || high) ? duration == 250 : duration == 0;
        if (rate_limited) return 1;
        motors = {low, high};
        ++sends;
        return 0;
      }, nullptr};
    const pad::Clock::time_point t {};
    pad::Feedback f;
    f.publish(c, 2, {}, t);
    if (sets || sends) return false;
    f.publish(c, 2, {7, 0, {500, 600}}, t);
    if (sets != 1 || flags || sends) return false;
    pad::Output both {7, 1, {65535, 42}};
    rate_limited = true;
    f.publish(c, 2, both, t);
    if (sets != 2 || flags != 1 || sends) return false;
    rate_limited = false;
    f.publish(c, 2, both, t + 8ms);
    f.publish(c, 2, both, t + 107ms);
    if (sends != 1 || motors != both.motors) return false;
    f.publish(c, 2, both, t + 108ms);
    if (sends != 2) return false;
    f.publish(c, 2, both, t + 250ms, true);
    if (sends != 2) return false;
    both.observe({7, 1, {}, 10}, true);
    f.publish(c, 2, both, t + 251ms, true);
    if (sends != 3 || motors != pad::Motors {}) return false;
    both.observe({7, 1, {42, 100}, 11}, true);
    f.publish(c, 2, both, t + 400ms, true);
    if (sends != 3 || both.motors != pad::Motors {}) return false;
    f.publish(c, 2, {}, t + 410ms);
    if (sets != 3 || flags || sends != 3 || motors != pad::Motors {}) return false;
    f.publish(c, 2, {VSP_GAMEPAD_GYRO, 7, {123, 0}}, t + 1s);
    f.publish(c, 2, {VSP_GAMEPAD_GYRO, 7, {123, 0}, 10}, t + 2s);
    return valid && sets == 5 && flags == VSP_GAMEPAD_GYRO && f.allowed() == flags && sends == 3;
  }
}

int main() {
  if (!reports()) return 1;
  if (!bounded_queue()) return 2;
  if (!feedback()) return 3;
  if (!test_host_linux_rumble()) return 4;
  if (!replacement()) return 5;
#if defined(_WIN32) && defined(VV_VIGEM_PINNED)
  if (!vibe::host_daemon::pad::test_vigem_output()) return 6;
#endif
  return 0;
}
