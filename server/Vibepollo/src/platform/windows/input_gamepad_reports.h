/**
 * @file src/platform/windows/input_gamepad_reports.h
 * @brief Stateless XInput (`XUSB_REPORT`) and DualShock 4 (`DS4_REPORT_EX` + IMU calibration)
 *        report converters for `input_gamepad.cpp` (< 230 lines).
 */
#pragma once

#include "input_context_types.h"

#include <algorithm>
#include <cmath>
#include <limits>

namespace platf::gamepad_reports {
  using namespace std::literals;

  inline constexpr float EARTH_G = 9.80665f;
  inline constexpr float DS4_MAX_ACCEL_MPS2 = 200.0f;
  inline constexpr float DS4_MAX_GYRO_DPS = 4000.0f;
  inline constexpr auto DS4_KEEPALIVE_INTERVAL = 100ms;
  inline constexpr auto DS4_MOTION_STALE_TIMEOUT = 750ms;
  inline constexpr auto DS4_MOTION_RE_REQUEST_AFTER = 2s;
  inline constexpr auto DS4_MOTION_RE_REQUEST_COOLDOWN = 5s;

  constexpr int32_t mps2_to_ds4_accel(float x) noexcept {
    return static_cast<int32_t>((x / EARTH_G) * 8192.0f);
  }

  constexpr int32_t dps_to_ds4_gyro(float x) noexcept {
    return static_cast<int32_t>(x * (1024.0f / 64.0f));
  }

  constexpr int32_t apply_calibration(int32_t val, float bias, float scale) noexcept {
    return static_cast<int32_t>((static_cast<float>(val) + bias) / scale);
  }

  inline constexpr DS4_TOUCH ds4_touch_unused = {
    .bPacketCounter = 0,
    .bIsUpTrackingNum1 = 0x80,
    .bTouchData1 = {0x00, 0x00, 0x00},
    .bIsUpTrackingNum2 = 0x80,
    .bTouchData2 = {0x00, 0x00, 0x00},
  };

  inline constexpr DS4_REPORT_EX ds4_report_init_ex = {
    {{.bThumbLX = 0x80,
      .bThumbLY = 0x80,
      .bThumbRX = 0x80,
      .bThumbRY = 0x80,
      .wButtons = DS4_BUTTON_DPAD_NONE,
      .bSpecial = 0,
      .bTriggerL = 0,
      .bTriggerR = 0,
      .wTimestamp = 0,
      .bBatteryLvl = 0xFF,
      .wGyroX = 0,
      .wGyroY = 0,
      .wGyroZ = 0,
      .wAccelX = 0,
      .wAccelY = 0,
      .wAccelZ = 0,
      ._bUnknown1 = {0x00, 0x00, 0x00, 0x00, 0x00},
      .bBatteryLvlSpecial = 0x1A,
      ._bUnknown2 = {0x00, 0x00},
      .bTouchPacketsN = 1,
      .sCurrentTouch = ds4_touch_unused,
      .sPreviousTouch = {ds4_touch_unused, ds4_touch_unused}}}
  };

  inline void ds4_update_motion(gamepad_context_t &gamepad, uint8_t motion_type, float x, float y, float z) noexcept {
    auto &report = gamepad.report.ds4.Report;
    x = std::isfinite(x) ? x : 0.0f;
    y = std::isfinite(y) ? y : 0.0f;
    z = std::isfinite(z) ? z : 0.0f;

    int32_t intX = 0, intY = 0, intZ = 0;
    switch (motion_type) {
      case LI_MOTION_TYPE_ACCEL:
        x = std::clamp(x, -DS4_MAX_ACCEL_MPS2, DS4_MAX_ACCEL_MPS2);
        y = std::clamp(y, -DS4_MAX_ACCEL_MPS2, DS4_MAX_ACCEL_MPS2);
        z = std::clamp(z, -DS4_MAX_ACCEL_MPS2, DS4_MAX_ACCEL_MPS2);
        intX = apply_calibration(mps2_to_ds4_accel(x), -297.0f, 1.010796f);
        intY = apply_calibration(mps2_to_ds4_accel(y), -42.0f, 1.014614f);
        intZ = apply_calibration(mps2_to_ds4_accel(z), -512.0f, 1.024768f);
        break;
      case LI_MOTION_TYPE_GYRO:
        x = std::clamp(x, -DS4_MAX_GYRO_DPS, DS4_MAX_GYRO_DPS);
        y = std::clamp(y, -DS4_MAX_GYRO_DPS, DS4_MAX_GYRO_DPS);
        z = std::clamp(z, -DS4_MAX_GYRO_DPS, DS4_MAX_GYRO_DPS);
        intX = apply_calibration(dps_to_ds4_gyro(x), 1.0f, 0.977596f);
        intY = apply_calibration(dps_to_ds4_gyro(y), 0.0f, 0.972370f);
        intZ = apply_calibration(dps_to_ds4_gyro(z), 0.0f, 0.971550f);
        break;
      default:
        return;
    }

    intX = std::clamp<int32_t>(intX, INT16_MIN, INT16_MAX);
    intY = std::clamp<int32_t>(intY, INT16_MIN, INT16_MAX);
    intZ = std::clamp<int32_t>(intZ, INT16_MIN, INT16_MAX);

    if (motion_type == LI_MOTION_TYPE_ACCEL) {
      report.wAccelX = static_cast<int16_t>(intX);
      report.wAccelY = static_cast<int16_t>(intY);
      report.wAccelZ = static_cast<int16_t>(intZ);
    } else {
      report.wGyroX = static_cast<int16_t>(intX);
      report.wGyroY = static_cast<int16_t>(intY);
      report.wGyroZ = static_cast<int16_t>(intZ);
    }
  }

  inline XUSB_BUTTON x360_buttons(const gamepad_state_t &gamepad_state) noexcept {
    int buttons {};
    const auto flags = gamepad_state.buttonFlags;
    if (flags & DPAD_UP) {
      buttons |= XUSB_GAMEPAD_DPAD_UP;
    }
    if (flags & DPAD_DOWN) {
      buttons |= XUSB_GAMEPAD_DPAD_DOWN;
    }
    if (flags & DPAD_LEFT) {
      buttons |= XUSB_GAMEPAD_DPAD_LEFT;
    }
    if (flags & DPAD_RIGHT) {
      buttons |= XUSB_GAMEPAD_DPAD_RIGHT;
    }
    if (flags & START) {
      buttons |= XUSB_GAMEPAD_START;
    }
    if (flags & BACK) {
      buttons |= XUSB_GAMEPAD_BACK;
    }
    if (flags & LEFT_STICK) {
      buttons |= XUSB_GAMEPAD_LEFT_THUMB;
    }
    if (flags & RIGHT_STICK) {
      buttons |= XUSB_GAMEPAD_RIGHT_THUMB;
    }
    if (flags & LEFT_BUTTON) {
      buttons |= XUSB_GAMEPAD_LEFT_SHOULDER;
    }
    if (flags & RIGHT_BUTTON) {
      buttons |= XUSB_GAMEPAD_RIGHT_SHOULDER;
    }
    if (flags & (HOME | MISC_BUTTON)) {
      buttons |= XUSB_GAMEPAD_GUIDE;
    }
    if (flags & A) {
      buttons |= XUSB_GAMEPAD_A;
    }
    if (flags & B) {
      buttons |= XUSB_GAMEPAD_B;
    }
    if (flags & X) {
      buttons |= XUSB_GAMEPAD_X;
    }
    if (flags & Y) {
      buttons |= XUSB_GAMEPAD_Y;
    }
    return static_cast<XUSB_BUTTON>(buttons);
  }

  inline void x360_update_state(gamepad_context_t &gamepad, const gamepad_state_t &gamepad_state) noexcept {
    auto &report = gamepad.report.x360;
    report.wButtons = x360_buttons(gamepad_state);
    report.bLeftTrigger = gamepad_state.lt;
    report.bRightTrigger = gamepad_state.rt;
    report.sThumbLX = gamepad_state.lsX;
    report.sThumbLY = gamepad_state.lsY;
    report.sThumbRX = gamepad_state.rsX;
    report.sThumbRY = gamepad_state.rsY;
  }

  inline DS4_DPAD_DIRECTIONS ds4_dpad(const gamepad_state_t &gamepad_state) noexcept {
    const auto flags = gamepad_state.buttonFlags;
    if (flags & DPAD_UP) {
      if (flags & DPAD_RIGHT) {
        return DS4_BUTTON_DPAD_NORTHEAST;
      }
      if (flags & DPAD_LEFT) {
        return DS4_BUTTON_DPAD_NORTHWEST;
      }
      return DS4_BUTTON_DPAD_NORTH;
    }
    if (flags & DPAD_DOWN) {
      if (flags & DPAD_RIGHT) {
        return DS4_BUTTON_DPAD_SOUTHEAST;
      }
      if (flags & DPAD_LEFT) {
        return DS4_BUTTON_DPAD_SOUTHWEST;
      }
      return DS4_BUTTON_DPAD_SOUTH;
    }
    if (flags & DPAD_RIGHT) {
      return DS4_BUTTON_DPAD_EAST;
    }
    if (flags & DPAD_LEFT) {
      return DS4_BUTTON_DPAD_WEST;
    }
    return DS4_BUTTON_DPAD_NONE;
  }

  inline DS4_BUTTONS ds4_buttons(const gamepad_state_t &gamepad_state) noexcept {
    int buttons {};
    const auto flags = gamepad_state.buttonFlags;
    if (flags & LEFT_STICK) {
      buttons |= DS4_BUTTON_THUMB_LEFT;
    }
    if (flags & RIGHT_STICK) {
      buttons |= DS4_BUTTON_THUMB_RIGHT;
    }
    if (flags & LEFT_BUTTON) {
      buttons |= DS4_BUTTON_SHOULDER_LEFT;
    }
    if (flags & RIGHT_BUTTON) {
      buttons |= DS4_BUTTON_SHOULDER_RIGHT;
    }
    if (flags & START) {
      buttons |= DS4_BUTTON_OPTIONS;
    }
    if (flags & BACK) {
      buttons |= DS4_BUTTON_SHARE;
    }
    if (flags & A) {
      buttons |= DS4_BUTTON_CROSS;
    }
    if (flags & B) {
      buttons |= DS4_BUTTON_CIRCLE;
    }
    if (flags & X) {
      buttons |= DS4_BUTTON_SQUARE;
    }
    if (flags & Y) {
      buttons |= DS4_BUTTON_TRIANGLE;
    }
    if (gamepad_state.lt > 0) {
      buttons |= DS4_BUTTON_TRIGGER_LEFT;
    }
    if (gamepad_state.rt > 0) {
      buttons |= DS4_BUTTON_TRIGGER_RIGHT;
    }
    return static_cast<DS4_BUTTONS>(buttons);
  }

  inline DS4_SPECIAL_BUTTONS ds4_special_buttons(const gamepad_state_t &gamepad_state) {
    int buttons {};
    if (gamepad_state.buttonFlags & HOME) {
      buttons |= DS4_SPECIAL_BUTTON_PS;
    }
    if (gamepad_state.buttonFlags & (TOUCHPAD_BUTTON | MISC_BUTTON)) {
      buttons |= DS4_SPECIAL_BUTTON_TOUCHPAD;
    }
    if (config::input.gamepad == "ds4"sv && config::input.ds4_back_as_touchpad_click && (gamepad_state.buttonFlags & BACK)) {
      buttons |= DS4_SPECIAL_BUTTON_TOUCHPAD;
    }
    return static_cast<DS4_SPECIAL_BUTTONS>(buttons);
  }

  inline std::uint8_t to_ds4_triggerX(std::int16_t v) noexcept {
    return static_cast<std::uint8_t>((v + std::numeric_limits<std::uint16_t>::max() / 2 + 1) / 257);
  }

  inline std::uint8_t to_ds4_triggerY(std::int16_t v) noexcept {
    const auto new_v = -((std::numeric_limits<std::uint16_t>::max() / 2 + v - 1)) / 257;
    return new_v == 0 ? 0xFF : static_cast<std::uint8_t>(new_v);
  }

  inline void ds4_update_state(gamepad_context_t &gamepad, const gamepad_state_t &gamepad_state) {
    auto &report = gamepad.report.ds4.Report;
    report.wButtons = static_cast<uint16_t>(ds4_buttons(gamepad_state)) | static_cast<uint16_t>(ds4_dpad(gamepad_state));
    report.bSpecial = ds4_special_buttons(gamepad_state);
    report.bTriggerL = gamepad_state.lt;
    report.bTriggerR = gamepad_state.rt;
    report.bThumbLX = to_ds4_triggerX(gamepad_state.lsX);
    report.bThumbLY = to_ds4_triggerY(gamepad_state.lsY);
    report.bThumbRX = to_ds4_triggerX(gamepad_state.rsX);
    report.bThumbRY = to_ds4_triggerY(gamepad_state.rsY);
  }

}  // namespace platf::gamepad_reports
