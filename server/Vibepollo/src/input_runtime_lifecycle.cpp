/**
 * @file src/input_runtime_lifecycle.cpp
 * @brief Standalone compilation unit for packet wire validation, display shortcut dispatch,
 *        serialized worker message pump (`passthrough_next_message`), guide permission transitions,
 *        and global `input::init` / `probe_gamepads` / `alloc` lifecycle (< 320 lines).
 */
#include "input_internal.h"

#include <chrono>
#include <string>
#include <string_view>

#include "config.h"
#include "input_validation_policy.h"
#include "logging.h"
#include "utility.h"

using namespace std::literals;

namespace input {

  namespace {

    class platform_mouse_backend_t: public mouse_input::backend_t {
    public:
      explicit platform_mouse_backend_t(platf::input_t &input):
          _input(input) {}

      mouse_input::point_t position() const override {
        auto &in = const_cast<platf::input_t &>(_input);
        const auto pos = platf::get_mouse_loc(in);
        return {static_cast<int>(pos.x), static_cast<int>(pos.y)};
      }

      void move_relative(mouse_input::point_t delta) override {
        platf::move_mouse(_input, delta.x, delta.y);
      }

      void move_absolute(const mouse_input::viewport_t &viewport, mouse_input::absolute_position_t position) override {
        const platf::touch_port_t port {viewport.offset_x, viewport.offset_y, viewport.width, viewport.height};
        platf::abs_mouse(_input, port, position.x, position.y);
      }

    private:
      platf::input_t &_input;
    };

    std::unique_ptr<platform_mouse_backend_t> g_mouse_backend;

    class deinit_t: public platf::deinit_t {
    public:
      ~deinit_t() override {
        mouse_controller.reset();
        g_mouse_backend.reset();
        platf_input.reset();
      }
    };

    void input_geometry_refresh_tick(std::weak_ptr<input_t> weak_input) {
      auto input = weak_input.lock();
      if (!input) {
        return;
      }
      bool schedule_worker = false;
      {
        std::lock_guard<std::mutex> lock(input->input_queue_lock);
        if (input->input_closed) {
          return;
        }
        schedule_worker = geometry::request_serialized_worker_wake(input->input_queue_task_scheduled);
      }
      if (schedule_worker) {
        task_pool.push(passthrough_next_message, input);
      }
      task_pool.pushDelayed(input_geometry_refresh_tick, 50ms, weak_input);
    }

  }  // namespace

  std::optional<packet_size_bounds_t> packet_size_bounds(std::uint32_t magic) {
    switch (magic) {
      case MOUSE_MOVE_REL_MAGIC_GEN5:
        return packet_size_bounds_t {sizeof(NV_REL_MOUSE_MOVE_PACKET), sizeof(NV_REL_MOUSE_MOVE_PACKET)};
      case MOUSE_MOVE_ABS_MAGIC:
        return packet_size_bounds_t {sizeof(NV_ABS_MOUSE_MOVE_PACKET), sizeof(NV_ABS_MOUSE_MOVE_PACKET)};
      case MOUSE_BUTTON_DOWN_EVENT_MAGIC_GEN5:
      case MOUSE_BUTTON_UP_EVENT_MAGIC_GEN5:
        return packet_size_bounds_t {sizeof(NV_MOUSE_BUTTON_PACKET), sizeof(NV_MOUSE_BUTTON_PACKET)};
      case SCROLL_MAGIC_GEN5:
        return packet_size_bounds_t {sizeof(NV_SCROLL_PACKET), sizeof(NV_SCROLL_PACKET)};
      case SS_HSCROLL_MAGIC:
        return packet_size_bounds_t {sizeof(SS_HSCROLL_PACKET), sizeof(SS_HSCROLL_PACKET)};
      case KEY_DOWN_EVENT_MAGIC:
      case KEY_UP_EVENT_MAGIC:
        return packet_size_bounds_t {sizeof(NV_KEYBOARD_PACKET), sizeof(NV_KEYBOARD_PACKET)};
      case UTF8_TEXT_EVENT_MAGIC:
        return packet_size_bounds_t {sizeof(NV_INPUT_HEADER), sizeof(NV_UNICODE_PACKET)};
      case MULTI_CONTROLLER_MAGIC_GEN5:
        return packet_size_bounds_t {sizeof(NV_MULTI_CONTROLLER_PACKET), sizeof(NV_MULTI_CONTROLLER_PACKET)};
      case SS_TOUCH_MAGIC:
        return packet_size_bounds_t {sizeof(SS_TOUCH_PACKET), sizeof(SS_TOUCH_PACKET)};
      case SS_PEN_MAGIC:
        return packet_size_bounds_t {sizeof(SS_PEN_PACKET), sizeof(SS_PEN_PACKET)};
      case SS_CONTROLLER_ARRIVAL_MAGIC:
        return packet_size_bounds_t {sizeof(SS_CONTROLLER_ARRIVAL_PACKET), sizeof(SS_CONTROLLER_ARRIVAL_PACKET)};
      case SS_CONTROLLER_TOUCH_MAGIC:
        return packet_size_bounds_t {sizeof(SS_CONTROLLER_TOUCH_PACKET), sizeof(SS_CONTROLLER_TOUCH_PACKET)};
      case SS_CONTROLLER_MOTION_MAGIC:
        return packet_size_bounds_t {sizeof(SS_CONTROLLER_MOTION_PACKET), sizeof(SS_CONTROLLER_MOTION_PACKET)};
      case SS_CONTROLLER_BATTERY_MAGIC:
        return packet_size_bounds_t {sizeof(SS_CONTROLLER_BATTERY_PACKET), sizeof(SS_CONTROLLER_BATTERY_PACKET)};
      case SS_STEAM_CONTROLLER_ATTRIBUTES_MAGIC:
        return packet_size_bounds_t {sizeof(SS_STEAM_CONTROLLER_ATTRIBUTES_PACKET), sizeof(SS_STEAM_CONTROLLER_ATTRIBUTES_PACKET)};
      default:
        return std::nullopt;
    }
  }

  std::optional<validated_input_packet_t> validate_packet(const std::vector<std::uint8_t> &input_data) {
    const auto payload = std::string_view {reinterpret_cast<const char *>(input_data.data()), input_data.size()};
    const auto declared_size = util::packet::read_u32_be(payload, 0);
    const auto magic = util::packet::read_u32_le(payload, sizeof(std::uint32_t));
    if (!declared_size || !magic) {
      BOOST_LOG(warning) << "Ignoring short input packet (" << input_data.size() << " bytes)";
      return std::nullopt;
    }
    const auto total_size = static_cast<std::size_t>(*declared_size) + sizeof(std::uint32_t);
    if (total_size != input_data.size()) {
      BOOST_LOG(warning) << "Ignoring malformed input packet for magic 0x" << util::hex(*magic).to_string_view()
                         << " (declared=" << total_size << ", actual=" << input_data.size() << ')';
      return std::nullopt;
    }
    const auto bounds = packet_size_bounds(*magic);
    if (!bounds) {
      BOOST_LOG(warning) << "Ignoring unknown input packet magic 0x" << util::hex(*magic).to_string_view();
      return std::nullopt;
    }
    if (total_size < bounds->min_total_size || total_size > bounds->max_total_size) {
      auto expected_size = std::to_string(bounds->min_total_size);
      if (bounds->min_total_size != bounds->max_total_size) {
        expected_size += "-" + std::to_string(bounds->max_total_size);
      }
      BOOST_LOG(warning) << "Ignoring malformed input packet for magic 0x" << util::hex(*magic).to_string_view()
                         << " (size=" << total_size << ", expected " << expected_size << ')';
      return std::nullopt;
    }
    return validated_input_packet_t {*magic, total_size};
  }

  int apply_shortcut(short keyCode) {
    constexpr auto VK_F1_LOCAL = 0x70;
    constexpr auto VK_F13_LOCAL = 0x7C;
    BOOST_LOG(verbose) << "Apply Shortcut: 0x"sv << util::hex(static_cast<std::uint8_t>(keyCode)).to_string_view();
    if (keyCode >= VK_F1_LOCAL && keyCode <= VK_F13_LOCAL) {
      mail::man->event<int>(mail::switch_display)->raise(keyCode - VK_F1_LOCAL);
      return 1;
    }
    if (keyCode == 0x4E /* VKEY_N */) {
      display_cursor = !display_cursor;
      return 1;
    }
    return 0;
  }

  void start_input_geometry_refresh(const std::shared_ptr<input_t> &input) {
    task_pool.pushDelayed(input_geometry_refresh_tick, 50ms, std::weak_ptr<input_t> {input});
  }

  [[nodiscard]] std::unique_ptr<platf::deinit_t> init_global_input_runtime() {
    platf_input = platf::input();
    g_mouse_backend = std::make_unique<platform_mouse_backend_t>(platf_input);
    mouse_controller = std::make_unique<mouse_input::controller_t>(*g_mouse_backend);
    return std::make_unique<deinit_t>();
  }

  bool probe_gamepads_impl() {
    auto in = static_cast<platf::input_t *>(platf_input.get());
    const auto gamepads = platf::supported_gamepads(in);
    for (auto &gamepad : gamepads) {
      if (gamepad.is_enabled && gamepad.name != "auto") {
        return false;
      }
    }
    return true;
  }

  void passthrough_next_message(std::shared_ptr<input_t> input) {
    refresh_input_geometry(input);

    queued_input_packet_t entry;
    PNV_INPUT_HEADER payload;
    {
      std::lock_guard<std::mutex> lg(input->input_queue_lock);
      if (input->input_queue.empty()) {
        input->input_queue_task_scheduled.store(false, std::memory_order_release);
        return;
      }
      entry = std::move(input->input_queue.front());
      payload = reinterpret_cast<PNV_INPUT_HEADER>(entry.data.data());
      input->input_queue.pop_front();

      auto i = input->input_queue.begin();
      while (!entry.data.empty() && i != input->input_queue.end()) {
        const auto &batchable_entry = *i;
        if (batchable_entry.data.empty()) {
          break;
        }
        auto batch_result = batch(payload, (PNV_INPUT_HEADER) batchable_entry.data.data());
        if (batch_result == batch_result_e::terminate_batch) {
          break;
        }
        if (batch_result == batch_result_e::batched) {
          i = input->input_queue.erase(i);
        } else {
          ++i;
        }
      }
    }

    if (entry.data.empty()) {
      for (auto &gamepad : input->gamepads) {
        if (gamepad.guide_key_down) {
          gamepad.guide_key_down = false;
          send_gamepad_state(gamepad);
        }
      }
    } else {
      input::print(static_cast<void *>(payload));
      switch (util::endian::little(payload->magic)) {
        case MOUSE_MOVE_REL_MAGIC_GEN5:
          passthrough(input, (PNV_REL_MOUSE_MOVE_PACKET) payload);
          break;
        case MOUSE_MOVE_ABS_MAGIC:
          passthrough(input, (PNV_ABS_MOUSE_MOVE_PACKET) payload);
          break;
        case MOUSE_BUTTON_DOWN_EVENT_MAGIC_GEN5:
        case MOUSE_BUTTON_UP_EVENT_MAGIC_GEN5:
          passthrough(input, (PNV_MOUSE_BUTTON_PACKET) payload);
          break;
        case SCROLL_MAGIC_GEN5:
          passthrough(input, (PNV_SCROLL_PACKET) payload);
          break;
        case SS_HSCROLL_MAGIC:
          passthrough(input, (PSS_HSCROLL_PACKET) payload);
          break;
        case KEY_DOWN_EVENT_MAGIC:
        case KEY_UP_EVENT_MAGIC:
          {
            const auto permission_state = input->guide_permission_state.load(std::memory_order_acquire);
            const bool guide_press_allowed = entry.guide_press_allowed &&
                                             (permission_state & 1) != 0 &&
                                             entry.guide_permission_state == permission_state;
            passthrough(input, (PNV_KEYBOARD_PACKET) payload, guide_press_allowed);
            break;
          }
        case UTF8_TEXT_EVENT_MAGIC:
          passthrough(input, (PNV_UNICODE_PACKET) payload);
          break;
        case MULTI_CONTROLLER_MAGIC_GEN5:
          passthrough(input, (PNV_MULTI_CONTROLLER_PACKET) payload);
          break;
        case SS_TOUCH_MAGIC:
          passthrough(input, (PSS_TOUCH_PACKET) payload);
          break;
        case SS_PEN_MAGIC:
          passthrough(input, (PSS_PEN_PACKET) payload);
          break;
        case controller_speaker_pcm::binding_magic:
          if (config::input.controller) {
            input->speaker_bindings.bind(entry.data, [&](std::uint16_t slot) {
              return slot < input->gamepads.size() && input->gamepads[slot].id < 0;
            });
          }
          break;
        case SS_CONTROLLER_ARRIVAL_MAGIC:
          passthrough(input, (PSS_CONTROLLER_ARRIVAL_PACKET) payload);
          break;
        case SS_CONTROLLER_TOUCH_MAGIC:
          passthrough(input, (PSS_CONTROLLER_TOUCH_PACKET) payload);
          break;
        case SS_CONTROLLER_MOTION_MAGIC:
          passthrough(input, (PSS_CONTROLLER_MOTION_PACKET) payload);
          break;
        case SS_CONTROLLER_BATTERY_MAGIC:
          passthrough(input, (PSS_CONTROLLER_BATTERY_PACKET) payload);
          break;
        case SS_STEAM_CONTROLLER_ATTRIBUTES_MAGIC:
          passthrough(input, (PSS_STEAM_CONTROLLER_ATTRIBUTES_PACKET) payload);
          break;
      }
    }

    bool schedule_next = false;
    {
      std::lock_guard<std::mutex> lg(input->input_queue_lock);
      if (!input->input_queue.empty()) {
        schedule_next = true;
      } else {
        input->input_queue_task_scheduled.store(false, std::memory_order_release);
      }
    }
    if (schedule_next) {
      task_pool.push(passthrough_next_message, std::move(input));
    }
  }

  void update_guide_button_permissions(const std::shared_ptr<input_t> &input, const crypto::PERM &permission) {
    if (!input || input->guide_button_key == 0) {
      return;
    }
    const bool allowed = (permission & crypto::PERM::input_kbd) != crypto::PERM::_no &&
                         (permission & crypto::PERM::input_controller) != crypto::PERM::_no;
    bool schedule_input_task = false;
    {
      std::lock_guard<std::mutex> lg(input->input_queue_lock);
      if (input->input_closed) {
        return;
      }
      const auto previous = input->guide_permission_state.load(std::memory_order_relaxed);
      if (((previous & 1) != 0) == allowed) {
        return;
      }
      const uint64_t current = ((previous + 2) & ~uint64_t {1}) | uint64_t {allowed};
      input->guide_permission_state.store(current, std::memory_order_release);
      if (!allowed) {
        input->input_queue.push_back({{}, current, false});
        schedule_input_task = !input->input_queue_task_scheduled.exchange(true, std::memory_order_acq_rel);
      }
    }
    if (schedule_input_task) {
      task_pool.push(passthrough_next_message, input);
    }
  }

#ifdef SUNSHINE_TESTS
  bool validate_packet_for_tests(const std::vector<std::uint8_t> &input_data) {
    return validate_packet(input_data).has_value();
  }

  std::optional<platf::touch_port_t> monitor_touch_port_for_tests(
    const input::touch_port_t &touch_port,
    std::pair<float, float> &coords
  ) {
    return monitor_touch_port(touch_port, coords);
  }
#endif

  [[nodiscard]] std::unique_ptr<platf::deinit_t> init() {
    return init_global_input_runtime();
  }

  bool probe_gamepads() {
    return probe_gamepads_impl();
  }

  bool has_gamepad(const std::shared_ptr<input_t> &input) {
    return input && input->allocated_gamepads.load(std::memory_order_relaxed) != 0;
  }

  std::shared_ptr<input_t> alloc(safe::mail_t mail, guide_button_config_t guide_button, bool persist_gamepads) {
    auto input = std::make_shared<input_t>(
      mail->event<input::touch_port_t>(mail::touch_port),
      mail->queue<platf::gamepad_feedback_msg_t>(mail::gamepad_feedback, platf::GAMEPAD_FEEDBACK_QUEUE_CAPACITY, false),
      guide_button
    );
    input->persist_gamepads = persist_gamepads;
    start_input_geometry_refresh(input);
    task_pool.pushDelayed([]() {
      if (mouse_controller) {
        mouse_controller->move_relative({1, 1});
        mouse_controller->move_relative({-1, -1});
      }
    },
                          100ms);
    return input;
  }

}  // namespace input
