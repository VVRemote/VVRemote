/**
 * @file src/input_touch_sensor_handlers.cpp
 * @brief Standalone compilation unit for touch, pen, absolute mouse, cross-packet NUL-safe UTF-8 Unicode,
 *        controller touch/motion/battery, and capture geometry refresh handlers (< 350 lines).
 */
#include "input_internal.h"

#include <cmath>

#include "config.h"
#include "logging.h"
#include "utility.h"

namespace input {

  namespace {

    geometry::contact_event_e geometry_contact_event(const std::uint8_t event_type) {
      switch (event_type) {
        case LI_TOUCH_EVENT_HOVER: return geometry::contact_event_e::hover;
        case LI_TOUCH_EVENT_DOWN: return geometry::contact_event_e::down;
        case LI_TOUCH_EVENT_MOVE: return geometry::contact_event_e::move;
        case LI_TOUCH_EVENT_UP: return geometry::contact_event_e::up;
        case LI_TOUCH_EVENT_CANCEL: return geometry::contact_event_e::cancel;
        case LI_TOUCH_EVENT_CANCEL_ALL: return geometry::contact_event_e::cancel_all;
        default: return geometry::contact_event_e::other;
      }
    }

    void cancel_geometry_contacts(input_t &input) {
      if (!input.client_context) return;
      platf::touch_input_t touch {};
      touch.eventType = LI_TOUCH_EVENT_CANCEL_ALL;
      platf::touch_update(input.client_context.get(), {}, touch);
      platf::pen_input_t pen {};
      pen.eventType = LI_TOUCH_EVENT_CANCEL_ALL;
      platf::pen_update(input.client_context.get(), {}, pen);
    }

    float multiply_polar_by_cartesian_scalar(float r, float angle, const std::pair<float, float> &scalar) {
      const float x = (r * std::cos(angle)) * scalar.first;
      const float y = (r * std::sin(angle)) * scalar.second;
      return std::sqrt((x * x) + (y * y));
    }

    std::pair<float, float> scale_client_contact_area(
      const std::pair<float, float> &val,
      uint16_t rotation,
      const std::pair<float, float> &scalar
    ) {
      const float angle =
        rotation == LI_ROT_UNKNOWN ? static_cast<float>(M_PI / 4.0) : static_cast<float>(rotation * (M_PI / 180.0));
      const float major = val.first;
      const float minor = val.second != 0.0f ? val.second : val.first;
      return {
        multiply_polar_by_cartesian_scalar(major, angle, scalar),
        multiply_polar_by_cartesian_scalar(minor, angle + static_cast<float>(M_PI / 2.0), scalar),
      };
    }

  }  // namespace

  void refresh_input_geometry(const std::shared_ptr<input_t> &input) {
    if (!input) return;
    {
      std::lock_guard<std::mutex> lock(input->input_queue_lock);
      if (input->input_closed) return;
    }
    const auto latest = input->touch_port_event->view_if_newer(input->observed_touch_port_event_generation);
    if (!latest) return;
    const platf::input_geometry_snapshot_t snapshot {
      latest->capture_generation,
      latest->geometry_sequence,
      latest->geometry_valid,
      latest->geometry_target,
      latest->offset_x,
      latest->offset_y,
      latest->env_width,
      latest->env_height,
    };
    input->geometry_transport.refresh_from_event(snapshot, input->touch_port, *latest, [&] {
      cancel_geometry_contacts(*input);
    });
  }

  void passthrough(std::shared_ptr<input_t> &input, PNV_ABS_MOUSE_MOVE_PACKET packet) {
    using namespace std::literals;
    if (!config::input.mouse) return;
    input->mouse_left_button_delay = true;

    const float x = util::endian::big(packet->x);
    const float y = util::endian::big(packet->y);
    if (!packet->width || !packet->height) {
      BOOST_LOG(warning) << "Moonlight passed invalid dimensions"sv;
      return;
    }

    const auto width = static_cast<float>(util::endian::big(packet->width));
    const auto height = static_cast<float>(util::endian::big(packet->height));
    auto tpcoords = client_to_touchport(input, {x, y}, {width, height});
    if (!tpcoords) return;

    auto &touch_port = input->touch_port;
    const int dim_x = (touch_port.env_logical_width != 0 && touch_port.env_logical_height != 0)
                        ? touch_port.env_logical_width
                        : touch_port.env_width;
    const int dim_y = (touch_port.env_logical_width != 0 && touch_port.env_logical_height != 0)
                        ? touch_port.env_logical_height
                        : touch_port.env_height;

    mouse_controller->move_absolute(
      {touch_port.offset_x, touch_port.offset_y, dim_x, dim_y},
      {tpcoords->first, tpcoords->second}
    );
  }

  void passthrough(std::shared_ptr<input_t> &input, PNV_UNICODE_PACKET packet) {
    if (!config::input.keyboard) return;
    const int raw_size = static_cast<int>(util::endian::big(packet->header.size)) -
                         static_cast<int>(sizeof(packet->header.magic));
    if (raw_size <= 0) return;
    input->utf8_carry.consume(packet->text, raw_size, [](const char *clean_utf8, int clean_len) {
      platf::unicode(platf_input, clean_utf8, clean_len);
    });
  }

  void passthrough(PNV_UNICODE_PACKET packet) {
    if (!config::input.keyboard) return;
    const int raw_size = static_cast<int>(util::endian::big(packet->header.size)) -
                         static_cast<int>(sizeof(packet->header.magic));
    if (raw_size <= 0) return;
    utf8_carry_decoder_t one_shot {};
    one_shot.consume(packet->text, raw_size, [](const char *clean_utf8, int clean_len) {
      platf::unicode(platf_input, clean_utf8, clean_len);
    });
  }

  std::optional<platf::touch_port_t> monitor_touch_port(
    const input::touch_port_t &touch_port,
    std::pair<float, float> &coords
  ) {
    using namespace std::literals;
    const float monitor_logical_w = (touch_port.width * touch_port.scalar_inv) / touch_port.scalar_tpcoords;
    const float monitor_logical_h = (touch_port.height * touch_port.scalar_inv) / touch_port.scalar_tpcoords;
    if (monitor_logical_w <= 0.0f || monitor_logical_h <= 0.0f) {
      BOOST_LOG(warning) << "Ignoring touch/pen input due to invalid logical touch dimensions"sv;
      return std::nullopt;
    }
#ifdef __linux__
    coords.first = (coords.first - touch_port.offset_x) / monitor_logical_w;
    coords.second = (coords.second - touch_port.offset_y) / monitor_logical_h;
#else
    coords.first = coords.first / monitor_logical_w;
    coords.second = coords.second / monitor_logical_h;
#endif
    return platf::touch_port_t {
      touch_port.offset_x,
      touch_port.offset_y,
      static_cast<int>(monitor_logical_w),
      static_cast<int>(monitor_logical_h),
      0,
      0,
      touch_port.output_name,
    };
  }

  void passthrough(std::shared_ptr<input_t> &input, PSS_TOUCH_PACKET packet) {
    if (!config::input.mouse) return;
    const auto event = geometry_contact_event(packet->eventType);
    const auto pointer_id = util::endian::little(packet->pointerId);
    if (event == geometry::contact_event_e::cancel_all) {
      input->geometry_transport.touch(event, pointer_id, static_cast<bool>(input->touch_port));
      platf::touch_input_t cancel {};
      cancel.eventType = LI_TOUCH_EVENT_CANCEL_ALL;
      platf::touch_update(input->client_context.get(), {}, cancel);
      return;
    }
    if (input->geometry_transport.touch(event, pointer_id, static_cast<bool>(input->touch_port)) ==
        geometry::contact_result_e::suppress) {
      return;
    }

    auto coords = client_to_touchport(
      input,
      {from_clamped_netfloat(packet->x, 0.0f, 1.0f) * 65535.f,
       from_clamped_netfloat(packet->y, 0.0f, 1.0f) * 65535.f},
      {65535.f, 65535.f}
    );
    if (!coords) return;

    auto abs_port = monitor_touch_port(input->touch_port, *coords);
    if (!abs_port) return;

    auto rotation = util::endian::little(packet->rotation);
    if (rotation != LI_ROT_UNKNOWN) rotation %= 360;

    auto contact_area = scale_client_contact_area(
      {from_clamped_netfloat(packet->contactAreaMajor, 0.0f, 1.0f) * 65535.f,
       from_clamped_netfloat(packet->contactAreaMinor, 0.0f, 1.0f) * 65535.f},
      rotation,
      {abs_port->width / 65535.f, abs_port->height / 65535.f}
    );

    platf::touch_input_t touch {
      packet->eventType,
      rotation,
      pointer_id,
      coords->first,
      coords->second,
      from_clamped_netfloat(packet->pressureOrDistance, 0.0f, 1.0f),
      contact_area.first,
      contact_area.second,
    };
    platf::touch_update(input->client_context.get(), *abs_port, touch);
  }

  void passthrough(std::shared_ptr<input_t> &input, PSS_PEN_PACKET packet) {
    if (!config::input.mouse) return;
    const auto event = geometry_contact_event(packet->eventType);
    if (event == geometry::contact_event_e::cancel_all) {
      input->geometry_transport.pen(event, static_cast<bool>(input->touch_port));
      platf::pen_input_t cancel {};
      cancel.eventType = LI_TOUCH_EVENT_CANCEL_ALL;
      platf::pen_update(input->client_context.get(), {}, cancel);
      return;
    }
    if (input->geometry_transport.pen(event, static_cast<bool>(input->touch_port)) ==
        geometry::contact_result_e::suppress) {
      return;
    }

    auto coords = client_to_touchport(
      input,
      {from_clamped_netfloat(packet->x, 0.0f, 1.0f) * 65535.f,
       from_clamped_netfloat(packet->y, 0.0f, 1.0f) * 65535.f},
      {65535.f, 65535.f}
    );
    if (!coords) return;

    auto abs_port = monitor_touch_port(input->touch_port, *coords);
    if (!abs_port) return;

    auto rotation = util::endian::little(packet->rotation);
    if (rotation != LI_ROT_UNKNOWN) rotation %= 360;

    auto contact_area = scale_client_contact_area(
      {from_clamped_netfloat(packet->contactAreaMajor, 0.0f, 1.0f) * 65535.f,
       from_clamped_netfloat(packet->contactAreaMinor, 0.0f, 1.0f) * 65535.f},
      rotation,
      {abs_port->width / 65535.f, abs_port->height / 65535.f}
    );

    platf::pen_input_t pen {
      packet->eventType,
      packet->toolType,
      packet->penButtons,
      packet->tilt,
      rotation,
      coords->first,
      coords->second,
      from_clamped_netfloat(packet->pressureOrDistance, 0.0f, 1.0f),
      contact_area.first,
      contact_area.second,
    };
    platf::pen_update(input->client_context.get(), *abs_port, pen);
  }

  void passthrough(std::shared_ptr<input_t> &input, PSS_CONTROLLER_TOUCH_PACKET packet) {
    using namespace std::literals;
    if (!config::input.controller) return;
    if (packet->controllerNumber < 0 || packet->controllerNumber >= input->gamepads.size()) {
      BOOST_LOG(warning) << "ControllerNumber out of range ["sv << packet->controllerNumber << ']';
      return;
    }
    auto &gamepad = input->gamepads[packet->controllerNumber];
    if (gamepad.id < 0) {
      BOOST_LOG(warning) << "ControllerNumber ["sv << packet->controllerNumber << "] not allocated"sv;
      return;
    }
    platf::gamepad_touch_t touch {
      {gamepad.id, packet->controllerNumber},
      packet->eventType,
      util::endian::little(packet->pointerId),
      from_clamped_netfloat(packet->x, 0.0f, 1.0f),
      from_clamped_netfloat(packet->y, 0.0f, 1.0f),
      from_clamped_netfloat(packet->pressure, 0.0f, 1.0f),
      packet->touchpadIndex,
    };
    platf::gamepad_touch(platf_input, touch);
  }

  void passthrough(std::shared_ptr<input_t> &input, PSS_CONTROLLER_MOTION_PACKET packet) {
    using namespace std::literals;
    if (!config::input.controller) return;
    if (packet->controllerNumber < 0 || packet->controllerNumber >= input->gamepads.size()) {
      BOOST_LOG(warning) << "ControllerNumber out of range ["sv << packet->controllerNumber << ']';
      return;
    }
    auto &gamepad = input->gamepads[packet->controllerNumber];
    if (gamepad.id < 0) {
      BOOST_LOG(warning) << "ControllerNumber ["sv << packet->controllerNumber << "] not allocated"sv;
      return;
    }
    platf::gamepad_motion_t motion {
      {gamepad.id, packet->controllerNumber},
      packet->motionType,
      from_netfloat(packet->x),
      from_netfloat(packet->y),
      from_netfloat(packet->z),
    };
    platf::gamepad_motion(platf_input, motion);
  }

  void passthrough(std::shared_ptr<input_t> &input, PSS_CONTROLLER_BATTERY_PACKET packet) {
    using namespace std::literals;
    if (!config::input.controller) return;
    if (packet->controllerNumber < 0 || packet->controllerNumber >= input->gamepads.size()) {
      BOOST_LOG(warning) << "ControllerNumber out of range ["sv << packet->controllerNumber << ']';
      return;
    }
    auto &gamepad = input->gamepads[packet->controllerNumber];
    if (gamepad.id < 0) {
      BOOST_LOG(warning) << "ControllerNumber ["sv << packet->controllerNumber << "] not allocated"sv;
      return;
    }
    platf::gamepad_battery_t battery {
      {gamepad.id, packet->controllerNumber},
      packet->batteryState,
      packet->batteryPercentage,
    };
    platf::gamepad_battery(platf_input, battery);
  }

}  // namespace input
