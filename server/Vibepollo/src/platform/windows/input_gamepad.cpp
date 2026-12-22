/**
 * @file src/platform/windows/input_gamepad.cpp
 * @brief Windows virtual gamepad runtime routing across ViGEmBus (X360 / DS4 motion/touch/battery),
 *        Vibepollo VHF driver, and DualSense USB/IP composite audio/haptics controller (< 465 lines).
 */
#include "input_context_types.h"
#include "input_gamepad_reports.h"

#include <algorithm>
#include <cassert>
#include <cstring>

namespace platf {
  using namespace std::literals;
  using namespace platf::gamepad_reports;

  namespace {
    bool vhf_owns_gamepad(const input_raw_t *raw, int nr) noexcept {
      return nr >= 0 && nr < MAX_GAMEPADS && raw->gamepad_backend[nr] == gamepad_backend_e::vhf;
    }

    bool usbip_owns_gamepad(const input_raw_t *raw, int nr) noexcept {
      return nr >= 0 && nr < MAX_GAMEPADS && raw->gamepad_backend[nr] == gamepad_backend_e::usbip;
    }
  }  // namespace

  void CALLBACK x360_notify(
    client_t::pointer /*client*/,
    target_t::pointer target,
    std::uint8_t largeMotor,
    std::uint8_t smallMotor,
    std::uint8_t /*led_number*/,
    void *userdata
  ) {
    task_pool.push(&vigem_t::rumble, static_cast<vigem_t *>(userdata), target, largeMotor, smallMotor);
  }

  void CALLBACK ds4_notify(
    client_t::pointer /*client*/,
    target_t::pointer target,
    std::uint8_t largeMotor,
    std::uint8_t smallMotor,
    DS4_LIGHTBAR_COLOR led_color,
    void *userdata
  ) {
    task_pool.push(&vigem_t::rumble, static_cast<vigem_t *>(userdata), target, largeMotor, smallMotor);
    task_pool.push(&vigem_t::set_rgb_led, static_cast<vigem_t *>(userdata), target, led_color.Red, led_color.Green, led_color.Blue);
  }

  int vigem_t::init() {
    client_t probe_client {vigem_alloc()};
    const VIGEM_ERROR status = vigem_connect(probe_client.get());
    if (!VIGEM_SUCCESS(status)) {
      if (vhf_gamepad_available) {
        BOOST_LOG(info) << "ViGEmBus is not installed; the Vibepollo virtual gamepad driver is available."sv;
      } else {
        BOOST_LOG(warning) << "ViGEmBus is not installed or running; gamepad emulation will be unavailable until installed."sv;
      }
    } else {
      driver_available = true;
      vigem_disconnect(probe_client.get());
    }
    gamepads.resize(MAX_GAMEPADS);
    return 0;
  }

  int vigem_t::alloc_gamepad_internal(const gamepad_id_t &id, feedback_queue_t &feedback_queue, VIGEM_TARGET_TYPE gp_type) {
    auto &gamepad = gamepads[id.globalIndex];
    assert(!gamepad.gp);
    first_rumble_callback_logged[id.globalIndex].store(false, std::memory_order_relaxed);

    gamepad.client_relative_index = id.clientRelativeIndex;
    gamepad.last_report_ts = std::chrono::steady_clock::now();
    gamepad.last_accel_motion_ts = gamepad.last_report_ts;
    gamepad.last_gyro_motion_ts = gamepad.last_report_ts;
    gamepad.last_motion_request_ts = gamepad.last_report_ts;

    if (!client) {
      client.reset(vigem_alloc());
      const auto status = vigem_connect(client.get());
      if (!VIGEM_SUCCESS(status)) {
        BOOST_LOG(warning) << "Couldn't setup connection to ViGEm for gamepad support ["sv << util::hex(status).to_string_view() << ']';
        client.reset();
        return -1;
      }
    }

    if (gp_type == Xbox360Wired) {
      gamepad.gp.reset(vigem_target_x360_alloc());
      XUSB_REPORT_INIT(&gamepad.report.x360);
    } else {
      gamepad.gp.reset(vigem_target_ds4_alloc());
      gamepad.report.ds4 = ds4_report_init_ex;
      ds4_update_motion(gamepad, LI_MOTION_TYPE_ACCEL, 0.0f, EARTH_G, 0.0f);
      ds4_update_motion(gamepad, LI_MOTION_TYPE_GYRO, 0.0f, 0.0f, 0.0f);
      static_cast<void>(raise_gamepad_feedback(*feedback_queue, gamepad_feedback_msg_t::make_motion_event_state(gamepad.client_relative_index, LI_MOTION_TYPE_ACCEL, 100)));
      static_cast<void>(raise_gamepad_feedback(*feedback_queue, gamepad_feedback_msg_t::make_motion_event_state(gamepad.client_relative_index, LI_MOTION_TYPE_GYRO, 100)));
      gamepad.last_motion_request_ts = std::chrono::steady_clock::now();
      gamepad.available_pointers = 0x3;
    }

    auto status = vigem_target_add(client.get(), gamepad.gp.get());
    if (!VIGEM_SUCCESS(status)) {
      BOOST_LOG(error) << "Couldn't add Gamepad to ViGEm connection ["sv << util::hex(status).to_string_view() << ']';
      return -1;
    }

    gamepad.feedback_queue = std::move(feedback_queue);
    status = (gp_type == Xbox360Wired)
               ? vigem_target_x360_register_notification(client.get(), gamepad.gp.get(), x360_notify, this)
               : vigem_target_ds4_register_notification(client.get(), gamepad.gp.get(), ds4_notify, this);
    if (!VIGEM_SUCCESS(status)) {
      BOOST_LOG(warning) << "Couldn't register notifications for rumble support ["sv << util::hex(status).to_string_view() << ']';
    }
    return 0;
  }

  void vigem_t::free_target(int nr) {
    auto &gamepad = gamepads[nr];
    if (gamepad.repeat_task) {
      task_pool.cancel(gamepad.repeat_task);
      gamepad.repeat_task = nullptr;
    }
    if (gamepad.gp && vigem_target_is_attached(gamepad.gp.get())) {
      const auto status = vigem_target_remove(client.get(), gamepad.gp.get());
      if (!VIGEM_SUCCESS(status)) {
        BOOST_LOG(warning) << "Couldn't detach gamepad from ViGEm ["sv << util::hex(status).to_string_view() << ']';
      }
    }
    gamepad.gp.reset();

    bool disconnect = true;
    for (auto &gp : gamepads) {
      if (gp.gp && vigem_target_is_attached(gp.gp.get())) {
        disconnect = false;
        break;
      }
    }
    if (disconnect && client) {
      vigem_disconnect(client.get());
      client.reset();
    }
  }

  vigem_t::~vigem_t() {
    if (client) {
      for (auto &gamepad : gamepads) {
        if (gamepad.gp && vigem_target_is_attached(gamepad.gp.get())) {
          const auto status = vigem_target_remove(client.get(), gamepad.gp.get());
          if (!VIGEM_SUCCESS(status)) {
            BOOST_LOG(warning) << "Couldn't detach gamepad from ViGEm ["sv << util::hex(status).to_string_view() << ']';
          }
        }
      }
      vigem_disconnect(client.get());
    }
  }

  void ds4_update_ts_and_send(vigem_t *vigem, int nr);

  static void ds4_keepalive_send(vigem_t *vigem, int nr) {
    auto &gamepad = vigem->gamepads[nr];
    gamepad.repeat_task = nullptr;
    ds4_update_ts_and_send(vigem, nr);
  }

  void ds4_update_ts_and_send(vigem_t *vigem, int nr) {
    auto &gamepad = vigem->gamepads[nr];
    if (!gamepad.gp || !vigem_target_is_attached(gamepad.gp.get())) {
      return;
    }
    const auto now = std::chrono::steady_clock::now();
    const auto gyro_stale = now - gamepad.last_gyro_motion_ts;
    if (gyro_stale > DS4_MOTION_STALE_TIMEOUT) {
      auto &report = gamepad.report.ds4.Report;
      if (report.wGyroX != 0 || report.wGyroY != 0 || report.wGyroZ != 0) {
        ds4_update_motion(gamepad, LI_MOTION_TYPE_GYRO, 0.0f, 0.0f, 0.0f);
      }
      if (gyro_stale > DS4_MOTION_RE_REQUEST_AFTER &&
          now - gamepad.last_motion_request_ts > DS4_MOTION_RE_REQUEST_COOLDOWN &&
          gamepad.feedback_queue) {
        static_cast<void>(raise_gamepad_feedback(*gamepad.feedback_queue, gamepad_feedback_msg_t::make_motion_event_state(gamepad.client_relative_index, LI_MOTION_TYPE_ACCEL, 100)));
        static_cast<void>(raise_gamepad_feedback(*gamepad.feedback_queue, gamepad_feedback_msg_t::make_motion_event_state(gamepad.client_relative_index, LI_MOTION_TYPE_GYRO, 100)));
        gamepad.last_motion_request_ts = now;
      }
    }

    const auto delta_ns = std::chrono::duration_cast<std::chrono::nanoseconds>(now - gamepad.last_report_ts);
    gamepad.report.ds4.Report.wTimestamp += static_cast<uint16_t>(delta_ns.count() / 5333);

    const auto status = vigem_target_ds4_update_ex(vigem->client.get(), gamepad.gp.get(), gamepad.report.ds4);
    if (!VIGEM_SUCCESS(status)) {
      BOOST_LOG(warning) << "Couldn't send gamepad input to ViGEm ["sv << util::hex(status).to_string_view() << ']';
      return;
    }

    gamepad.last_report_ts = now;
    if (gamepad.repeat_task) {
      task_pool.delay(gamepad.repeat_task, DS4_KEEPALIVE_INTERVAL);
    } else {
      gamepad.repeat_task = task_pool.pushDelayed(ds4_keepalive_send, DS4_KEEPALIVE_INTERVAL, vigem, nr).task_id;
    }
  }

  void free_gamepad(input_t &input, int nr) {
    auto raw = static_cast<input_raw_t *>(input.get());
    if (nr < 0 || nr >= MAX_GAMEPADS) {
      return;
    }
    const auto backend = raw->gamepad_backend[nr];
    raw->gamepad_backend[nr] = gamepad_backend_e::none;

    if (backend == gamepad_backend_e::usbip) {
      if (raw->usbip) raw->usbip->free(nr);
      return;
    }
    if (backend == gamepad_backend_e::vhf) {
      if (raw->vhf) raw->vhf->free(nr);
      return;
    }
    if (raw->vigem) {
      raw->vigem->free_target(nr);
    }
  }

  void gamepad_update(input_t &input, int nr, const gamepad_state_t &gamepad_state) {
    auto raw = static_cast<input_raw_t *>(input.get());
    if (usbip_owns_gamepad(raw, nr)) {
      raw->usbip->update(nr, gamepad_state);
      return;
    }
    if (vhf_owns_gamepad(raw, nr)) {
      raw->vhf->update(nr, gamepad_state);
      return;
    }
    if (!raw->vigem || nr < 0 || nr >= MAX_GAMEPADS) {
      return;
    }
    auto &gamepad = raw->vigem->gamepads[nr];
    if (!gamepad.gp) {
      return;
    }
    if (vigem_target_get_type(gamepad.gp.get()) == Xbox360Wired) {
      x360_update_state(gamepad, gamepad_state);
      const auto status = vigem_target_x360_update(raw->vigem->client.get(), gamepad.gp.get(), gamepad.report.x360);
      if (!VIGEM_SUCCESS(status)) {
        BOOST_LOG(warning) << "Couldn't send gamepad input to ViGEm ["sv << util::hex(status).to_string_view() << ']';
      }
    } else {
      ds4_update_state(gamepad, gamepad_state);
      ds4_update_ts_and_send(raw->vigem.get(), nr);
    }
  }

  void gamepad_touch(input_t &input, const gamepad_touch_t &touch) {
    auto raw = static_cast<input_raw_t *>(input.get());
    if (usbip_owns_gamepad(raw, touch.id.globalIndex)) {
      raw->usbip->touch(touch.id.globalIndex, touch);
      return;
    }
    if (vhf_owns_gamepad(raw, touch.id.globalIndex)) {
      raw->vhf->touch(touch.id.globalIndex, touch);
      return;
    }
    if (!raw->vigem || touch.id.globalIndex < 0 || touch.id.globalIndex >= MAX_GAMEPADS) {
      return;
    }
    auto &gamepad = raw->vigem->gamepads[touch.id.globalIndex];
    if (!gamepad.gp || vigem_target_get_type(gamepad.gp.get()) != DualShock4Wired) {
      return;
    }

    auto &report = gamepad.report.ds4.Report;
    uint8_t pointerIndex = 0;
    if (touch.eventType == LI_TOUCH_EVENT_DOWN) {
      if (gamepad.available_pointers & 0x1) {
        gamepad.pointer_id_map[touch.pointerId] = pointerIndex = 0;
        gamepad.available_pointers &= ~(1 << pointerIndex);
        report.sCurrentTouch.bIsUpTrackingNum1 &= ~0x80;
        report.sCurrentTouch.bIsUpTrackingNum1++;
      } else if (gamepad.available_pointers & 0x2) {
        gamepad.pointer_id_map[touch.pointerId] = pointerIndex = 1;
        gamepad.available_pointers &= ~(1 << pointerIndex);
        report.sCurrentTouch.bIsUpTrackingNum2 &= ~0x80;
        report.sCurrentTouch.bIsUpTrackingNum2++;
      } else {
        return;
      }
    } else if (touch.eventType == LI_TOUCH_EVENT_CANCEL_ALL) {
      report.sCurrentTouch.bIsUpTrackingNum1 |= 0x80;
      report.sCurrentTouch.bIsUpTrackingNum2 |= 0x80;
      gamepad.pointer_id_map.clear();
      gamepad.available_pointers = 0x3;
    } else {
      auto it = gamepad.pointer_id_map.find(touch.pointerId);
      if (it == gamepad.pointer_id_map.end()) {
        return;
      }
      pointerIndex = it->second;
      if (touch.eventType == LI_TOUCH_EVENT_UP || touch.eventType == LI_TOUCH_EVENT_CANCEL) {
        gamepad.pointer_id_map.erase(it);
        if (pointerIndex == 0) report.sCurrentTouch.bIsUpTrackingNum1 |= 0x80;
        else report.sCurrentTouch.bIsUpTrackingNum2 |= 0x80;
        gamepad.available_pointers |= (1 << pointerIndex);
      } else if (touch.eventType != LI_TOUCH_EVENT_MOVE) {
        return;
      }
    }

    const uint16_t x = static_cast<uint16_t>(std::clamp(touch.x, 0.0f, 1.0f) * 1920.0f);
    const uint16_t y = static_cast<uint16_t>(std::clamp(touch.y, 0.0f, 1.0f) * 943.0f);
    const uint8_t touchData[3] = {
      static_cast<uint8_t>(x & 0xFF),
      static_cast<uint8_t>(((x >> 8) & 0x0F) | ((y & 0x0F) << 4)),
      static_cast<uint8_t>((y >> 4) & 0xFF)
    };
    report.sCurrentTouch.bPacketCounter++;
    if (touch.eventType != LI_TOUCH_EVENT_CANCEL_ALL) {
      std::memcpy(
        pointerIndex == 0 ? report.sCurrentTouch.bTouchData1 : report.sCurrentTouch.bTouchData2,
        touchData,
        sizeof(touchData)
      );
    }
    ds4_update_ts_and_send(raw->vigem.get(), touch.id.globalIndex);
  }

  void gamepad_motion(input_t &input, const gamepad_motion_t &motion) {
    auto raw = static_cast<input_raw_t *>(input.get());
    if (usbip_owns_gamepad(raw, motion.id.globalIndex)) {
      raw->usbip->motion(motion.id.globalIndex, motion);
      return;
    }
    if (vhf_owns_gamepad(raw, motion.id.globalIndex)) {
      raw->vhf->motion(motion.id.globalIndex, motion);
      return;
    }
    if (!raw->vigem || motion.id.globalIndex < 0 || motion.id.globalIndex >= MAX_GAMEPADS) {
      return;
    }
    auto &gamepad = raw->vigem->gamepads[motion.id.globalIndex];
    if (!gamepad.gp || vigem_target_get_type(gamepad.gp.get()) != DualShock4Wired) {
      return;
    }
    const auto now = std::chrono::steady_clock::now();
    if (motion.motionType == LI_MOTION_TYPE_ACCEL) gamepad.last_accel_motion_ts = now;
    else if (motion.motionType == LI_MOTION_TYPE_GYRO) gamepad.last_gyro_motion_ts = now;

    ds4_update_motion(gamepad, motion.motionType, motion.x, motion.y, motion.z);
    ds4_update_ts_and_send(raw->vigem.get(), motion.id.globalIndex);
  }

  void gamepad_attributes(input_t &input, const steam_controller_attributes_t &attributes) {
    auto raw = static_cast<input_raw_t *>(input.get());
    if (vhf_owns_gamepad(raw, attributes.id.globalIndex)) {
      raw->vhf->attributes(attributes.id.globalIndex, attributes);
    }
  }

  void gamepad_battery(input_t &input, const gamepad_battery_t &battery) {
    auto raw = static_cast<input_raw_t *>(input.get());
    if (usbip_owns_gamepad(raw, battery.id.globalIndex)) {
      raw->usbip->battery(battery.id.globalIndex, battery);
      return;
    }
    if (vhf_owns_gamepad(raw, battery.id.globalIndex)) {
      raw->vhf->battery(battery.id.globalIndex, battery);
      return;
    }
    if (!raw->vigem || battery.id.globalIndex < 0 || battery.id.globalIndex >= MAX_GAMEPADS) {
      return;
    }
    auto &gamepad = raw->vigem->gamepads[battery.id.globalIndex];
    if (!gamepad.gp || vigem_target_get_type(gamepad.gp.get()) != DualShock4Wired) {
      return;
    }

    auto &report = gamepad.report.ds4.Report;
    switch (battery.state) {
      case LI_BATTERY_STATE_CHARGING:
      case LI_BATTERY_STATE_DISCHARGING:
        if (battery.state == LI_BATTERY_STATE_CHARGING) report.bBatteryLvlSpecial |= 0x10;
        else report.bBatteryLvlSpecial &= ~0x10;
        if ((report.bBatteryLvlSpecial & 0xF) > 0xA) {
          report.bBatteryLvlSpecial = (report.bBatteryLvlSpecial & ~0xF) | 0x5;
        }
        break;
      case LI_BATTERY_STATE_FULL:
        report.bBatteryLvlSpecial = 0x1B;
        report.bBatteryLvl = 0xFF;
        break;
      case LI_BATTERY_STATE_NOT_PRESENT:
      case LI_BATTERY_STATE_NOT_CHARGING:
        report.bBatteryLvlSpecial = 0x1F;
        break;
      default:
        break;
    }
    if (battery.percentage != LI_BATTERY_PERCENTAGE_UNKNOWN) {
      report.bBatteryLvl = static_cast<BYTE>(battery.percentage * 255 / 100);
      if ((report.bBatteryLvlSpecial & 0x10) && (report.bBatteryLvlSpecial & 0xF) <= 0xA) {
        report.bBatteryLvlSpecial = static_cast<BYTE>((report.bBatteryLvlSpecial & ~0xF) | ((battery.percentage + 5) / 10));
      }
    }
    ds4_update_ts_and_send(raw->vigem.get(), battery.id.globalIndex);
  }

  std::vector<supported_gamepad_t> &supported_gamepads(input_t *input) {
    if (!input) {
      static std::vector gps {
        supported_gamepad_t {"auto", true, ""},
        supported_gamepad_t {"x360", false, ""},
        supported_gamepad_t {"ds4", false, ""},
        supported_gamepad_t {"vhf", false, ""},
        supported_gamepad_t {"vhf_xbox", false, ""},
        supported_gamepad_t {"vhf_xbox_one", false, ""},
        supported_gamepad_t {"vhf_ds4", false, ""},
        supported_gamepad_t {"vhf_ds5", false, ""},
        supported_gamepad_t {"usbip_ds5", false, ""},
        supported_gamepad_t {"vhf_switch", false, ""},
        supported_gamepad_t {"vhf_steam", false, ""},
      };
      return gps;
    }

    auto raw = reinterpret_cast<input_raw_t *>(input);
    const auto enabled = raw->vigem != nullptr && raw->vigem->available();
    const auto reason = enabled ? "" : "gamepads.vigem-not-available";
    const auto vhf_enabled = raw->vhf != nullptr && raw->vhf->available();
    const auto vhf_reason = vhf_enabled ? "" : "gamepads.vhf-not-available";
    const auto usbip_enabled = raw->usbip != nullptr && raw->usbip->available();
    const auto usbip_reason = usbip_enabled ? "" : "gamepads.usbip-not-available";

    static std::vector gps {
      supported_gamepad_t {"auto", enabled || vhf_enabled, enabled || vhf_enabled ? "" : reason},
      supported_gamepad_t {"x360", enabled, reason},
      supported_gamepad_t {"ds4", enabled, reason},
      supported_gamepad_t {"vhf", vhf_enabled, vhf_reason},
      supported_gamepad_t {"vhf_xbox", vhf_enabled, vhf_reason},
      supported_gamepad_t {"vhf_xbox_one", vhf_enabled, vhf_reason},
      supported_gamepad_t {"vhf_ds4", vhf_enabled, vhf_reason},
      supported_gamepad_t {"vhf_ds5", vhf_enabled, vhf_reason},
      supported_gamepad_t {"usbip_ds5", usbip_enabled, usbip_reason},
      supported_gamepad_t {"vhf_switch", vhf_enabled, vhf_reason},
      supported_gamepad_t {"vhf_steam", vhf_enabled, vhf_reason}
    };

    const bool any_backend = enabled || vhf_enabled || usbip_enabled;
    for (auto &[name, is_enabled, reason_disabled] : gps) {
      if (is_enabled) continue;
      if (any_backend) {
        BOOST_LOG(debug) << "Gamepad " << name << " is unavailable (" << reason_disabled << ')';
      } else {
        BOOST_LOG(warning) << "Gamepad " << name << " is disabled due to " << reason_disabled;
      }
    }
    return gps;
  }

}  // namespace platf
