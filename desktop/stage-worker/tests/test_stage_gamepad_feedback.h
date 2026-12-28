#pragma once

#if defined(VIBE_WITH_VSP_QUIC_FFI) && defined(VIBE_HAS_SDL2)
  void check_gamepad_feedback() {
    using namespace vibe::stage;
    using Motion = StageGamepadFeedback::Motion;
    struct Pad {
      uint8_t slot = 2;
      int grant = 0;
      bool sensors_work = true, stop_works = true;
      mutable uint8_t offered = 0, sensors = 0;
      mutable unsigned checks = 0, changes = 0;
      mutable std::vector<VibeCGamepadRumble> motors;
      mutable std::vector<VibeCGamepadMotion> samples;
      bool offer(uint8_t flags) const { offered = flags; return true; }
      int allowed() const { ++checks; return grant; }
      bool sensor(uint8_t flag, bool enable) const {
        ++changes;
        if (enable ? !sensors_work : !stop_works) return false;
        if (enable) sensors |= flag;
        else sensors &= ~flag;
        return true;
      }
      bool rumble(uint16_t low, uint16_t high, uint16_t ms) const {
        motors.push_back({low, high, ms, slot, 0});
        return true;
      }
      void send(uint8_t kind, uint64_t us, const std::array<float,3> &v) const {
        samples.push_back({us, v[0], v[1], v[2], slot, kind, 0});
      }
    } pad;
    StagePeripheralInput input;
    VIBE_STAGE_CHECK(!input.motion_requested() && input.motion_status() == Motion::Unsupported);
    StageGamepadFeedback feedback;
    constexpr auto all = VSP_GAMEPAD_RUMBLE | VSP_GAMEPAD_ACCEL | VSP_GAMEPAD_GYRO;
    feedback.connected(all);
    feedback.pump(pad, 1);
    VIBE_STAGE_CHECK(!pad.checks && !pad.sensors && feedback.motion_status() == Motion::Available);
    feedback.bind(pad, false);
    pad.grant = all;
    feedback.pump(pad, 2);
    VIBE_STAGE_CHECK(pad.offered == VSP_GAMEPAD_RUMBLE && !pad.sensors);
    feedback.play(pad, {1, 2, 300, 1, 0});
    VIBE_STAGE_CHECK(pad.motors.empty());
    feedback.play(pad, {65535, 12, 5000, 2, 0});
    VIBE_STAGE_CHECK(pad.motors.size() == 1 && pad.motors.back().duration_ms == 500);
    VIBE_STAGE_CHECK(pad.motors.back().low == 65535 && pad.motors.back().high == 12);
    feedback.play(pad, {1, 2, 0, 2, 0});
    VIBE_STAGE_CHECK(!pad.motors.back().low && !pad.motors.back().high && !pad.motors.back().duration_ms);
    feedback.suspend(pad);
    feedback.bind(pad, true);
    pad.grant = 0;
    feedback.pump(pad, 3);
    VIBE_STAGE_CHECK(pad.offered == all && !pad.sensors && feedback.motion_status() == Motion::Waiting);
    const float accel[] {0.5f, 9.81f, -0.2f}, gyro[] {2.f, -0.5f, 0.25f}, malformed[] {NAN, 0.f, 0.f};
    feedback.sample(VSP_GAMEPAD_ACCEL, accel);
    pad.grant = all;
    feedback.pump(pad, 4);
    VIBE_STAGE_CHECK(pad.samples.empty() && pad.sensors == (VSP_GAMEPAD_ACCEL | VSP_GAMEPAD_GYRO));
    feedback.sample(VSP_GAMEPAD_ACCEL, gyro);
    feedback.sample(VSP_GAMEPAD_ACCEL, accel);
    feedback.sample(VSP_GAMEPAD_ACCEL, malformed);
    feedback.sample(VSP_GAMEPAD_GYRO, gyro);
    feedback.pump(pad, 10000);
    VIBE_STAGE_CHECK(pad.samples.size() == 2 && pad.samples[0].kind == VSP_GAMEPAD_MOTION_ACCEL);
    VIBE_STAGE_CHECK(pad.samples[0].y == accel[1] && pad.samples[0].controller_id == 2);
    VIBE_STAGE_CHECK(pad.samples[1].kind == VSP_GAMEPAD_MOTION_GYRO && pad.samples[1].y == gyro[1]);
    feedback.sample(VSP_GAMEPAD_GYRO, gyro);
    feedback.pump(pad, 17999);
    VIBE_STAGE_CHECK(pad.samples.size() == 2);
    feedback.pump(pad, 18000);
    VIBE_STAGE_CHECK(pad.samples.size() == 3 && pad.samples.back().timestamp_us == 18000);

    // Revocation and local focus loss both discard queued sensor data and stop motors.
    feedback.play(pad, {20, 60, 400, 2, 0});
    feedback.sample(VSP_GAMEPAD_GYRO, gyro);
    pad.grant = VSP_GAMEPAD_ACCEL;
    feedback.pump(pad, 26000);
    VIBE_STAGE_CHECK(pad.sensors == VSP_GAMEPAD_ACCEL && !pad.motors.back().duration_ms);
    pad.grant = all;
    feedback.pump(pad, 34000);
    feedback.play(pad, {20, 60, 400, 2, 0});
    feedback.sample(VSP_GAMEPAD_ACCEL, accel);
    feedback.suspend(pad);
    const auto polls = pad.checks;
    feedback.pump(pad, 42000);
    feedback.play(pad, {500, 600, 200, 2, 0});
    VIBE_STAGE_CHECK(!pad.sensors && !pad.offered && !pad.motors.back().duration_ms && pad.checks == polls);
    feedback.bind(pad, true);
    feedback.pump(pad, 50000);
    VIBE_STAGE_CHECK(pad.samples.size() == 3 && feedback.motion_status() == Motion::Active);
    feedback.suspend(pad);

    // An unsupported replacement in the same slot cannot inherit the old grant.
    feedback.connected(VSP_GAMEPAD_ACCEL);
    pad.sensors_work = false;
    feedback.bind(pad, true);
    const auto calls = pad.changes;
    feedback.pump(pad, 60000);
    feedback.pump(pad, 70000);
    VIBE_STAGE_CHECK(!feedback.can_rumble() && !pad.sensors && pad.changes == calls + 1);
    VIBE_STAGE_CHECK(feedback.motion_status() == Motion::Failed);
    feedback.suspend(pad);
    pad.sensors_work = true;
    pad.stop_works = false;
    feedback.bind(pad, true);
    feedback.pump(pad, 80000);
    VIBE_STAGE_CHECK(!feedback.close_required() && pad.sensors == VSP_GAMEPAD_ACCEL);
    feedback.suspend(pad);
    VIBE_STAGE_CHECK(feedback.close_required() && !feedback.bound());
  }
#endif
