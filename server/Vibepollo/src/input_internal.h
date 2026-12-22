/**
 * @file src/input_internal.h
 * @brief Internal shared data structures and cross-TU declarations for Vibepollo's modularized
 *        input subsystem (`input.cpp`, `input_runtime_lifecycle.cpp`, `input_packet_batcher.cpp`,
 *        `input_touch_sensor_handlers.cpp`, `input_packet_printer.cpp`) (< 230 lines).
 */
#pragma once

#include <algorithm>
#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <list>
#include <memory>
#include <mutex>
#include <optional>
#include <unordered_map>
#include <utility>
#include <vector>

extern "C" {
#include <moonlight-common-c/src/Input.h>
#include <moonlight-common-c/src/Limelight.h>
}

#include "globals.h"
#include "input.h"
#include "input_geometry_policy.h"
#include "input_packet_buffer.h"
#include "mouse_input.h"
#include "platform/common.h"
#include "thread_pool.h"

namespace input {

  inline constexpr auto MAX_GAMEPADS =
    std::min(static_cast<std::size_t>(platf::MAX_GAMEPADS), sizeof(std::int16_t) * 8);

  enum class button_state_e {
    NONE,
    DOWN,
    UP
  };

  enum class batch_result_e {
    batched,
    not_batchable,
    terminate_batch,
  };

  struct held_key_t {
    uint16_t host_key;
    uint8_t flags;
    uint8_t modifiers;
  };

  struct host_key_t {
    unsigned owners = 0;
    uint16_t key = 0;
    uint8_t flags = 0;
  };

  struct packet_size_bounds_t {
    std::size_t min_total_size = 0;
    std::size_t max_total_size = 0;
  };

  struct validated_input_packet_t {
    std::uint32_t magic = 0;
    std::size_t total_size = 0;
  };

  extern platf::input_t platf_input;
  extern std::unique_ptr<mouse_input::controller_t> mouse_controller;

  void free_gamepad(platf::input_t &platf_in, int id);

  struct gamepad_t {
    gamepad_t() :
        gamepad_state {},
        back_timeout_id {},
        id {-1},
        back_button_state {button_state_e::NONE} {}

    ~gamepad_t() {
      if (id >= 0) {
        task_pool.push([gid = this->id]() { free_gamepad(platf_input, gid); });
      }
    }

    platf::gamepad_state_t gamepad_state;
    bool guide_key_down = false;
    thread_pool_util::ThreadPool::task_id_t back_timeout_id;
    int id;
    bool alloc_failed {};
    std::uint8_t arrival_type {};
    std::uint16_t arrival_capabilities {};
    std::optional<platf::steam_controller_attributes_t> pending_steam_attributes;
    button_state_e back_button_state;
  };

  struct queued_input_packet_t {
    input::inline_packet_bytes_t data;
    uint64_t guide_permission_state = 1;
    bool guide_press_allowed = true;
  };

  struct input_t {
    enum shortkey_e {
      CTRL = 0x1,
      ALT = 0x2,
      SHIFT = 0x4,
      SHORTCUT = CTRL | ALT | SHIFT
    };

    input_t(
      safe::mail_raw_t::event_t<input::touch_port_t> touch_port_event,
      platf::feedback_queue_t feedback_queue,
      input::guide_button_config_t guide_button
    ) :
        shortcutFlags {},
        guide_button_key {guide_button.key},
        guide_button_controller {guide_button.controller},
        gamepads(MAX_GAMEPADS),
        client_context {platf::allocate_client_input_context(platf_input)},
        touch_port_event {std::move(touch_port_event)},
        feedback_queue {std::move(feedback_queue)},
        input_queue_task_scheduled {false},
        mouse_left_button_timeout {},
        touch_port {{0, 0, 0, 0}, 0, 0, 1.0f, 1.0f, 0, 0},
        accumulated_vscroll_delta {},
        accumulated_hscroll_delta {} {}

    int shortcutFlags;
    std::unordered_map<uint16_t, held_key_t> keys;
    task_pool_util::TaskPool::task_id_t key_press_repeat_id {};
    uint16_t repeating_key = 0;

    const int guide_button_key;
    const int guide_button_controller;
    bool guide_key_pressed = false;

    std::vector<gamepad_t> gamepads;
    std::atomic_uint32_t allocated_gamepads {0};
    controller_speaker_pcm::owner_bindings speaker_bindings;
    std::unique_ptr<platf::client_input_t> client_context;

    safe::mail_raw_t::event_t<input::touch_port_t> touch_port_event;
    platf::feedback_queue_t feedback_queue;
    bool persist_gamepads = false;

    std::atomic_uint64_t guide_permission_state {1};
    std::list<queued_input_packet_t> input_queue;
    std::mutex input_queue_lock;
    std::atomic_bool input_queue_task_scheduled;
    bool input_closed = false;

    geometry::transport_t geometry_transport;
    std::uint64_t observed_touch_port_event_generation {};

    thread_pool_util::ThreadPool::task_id_t mouse_left_button_timeout;
    bool mouse_left_button_delay = true;

    input::touch_port_t touch_port;
    int32_t accumulated_vscroll_delta;
    int32_t accumulated_hscroll_delta;
    utf8_carry_decoder_t utf8_carry {};
  };

  // Shared helpers across input translation units:
  float from_netfloat(netfloat f);
  float from_clamped_netfloat(netfloat f, float min, float max);
  void print(void *payload);

  batch_result_e batch(PNV_INPUT_HEADER dest, PNV_INPUT_HEADER src);

  std::optional<packet_size_bounds_t> packet_size_bounds(std::uint32_t magic);
  std::optional<validated_input_packet_t> validate_packet(const std::vector<std::uint8_t> &input_data);
  int apply_shortcut(short keyCode);
  void start_input_geometry_refresh(const std::shared_ptr<input_t> &input);
  [[nodiscard]] std::unique_ptr<platf::deinit_t> init_global_input_runtime();
  bool probe_gamepads_impl();

  void send_gamepad_state(const gamepad_t &gamepad);
  std::optional<std::pair<float, float>> client_to_touchport(
    std::shared_ptr<input_t> &input,
    const std::pair<float, float> &val,
    const std::pair<float, float> &size
  );
  std::optional<platf::touch_port_t> monitor_touch_port(
    const input::touch_port_t &touch_port,
    std::pair<float, float> &coords
  );
  void refresh_input_geometry(const std::shared_ptr<input_t> &input);
  void passthrough_next_message(std::shared_ptr<input_t> input);

  void passthrough(std::shared_ptr<input_t> &input, PNV_REL_MOUSE_MOVE_PACKET packet);
  void passthrough(std::shared_ptr<input_t> &input, PNV_ABS_MOUSE_MOVE_PACKET packet);
  void passthrough(std::shared_ptr<input_t> &input, PNV_MOUSE_BUTTON_PACKET packet);
  void passthrough(std::shared_ptr<input_t> &input, PNV_KEYBOARD_PACKET packet, bool guide_press_allowed);
  void passthrough(std::shared_ptr<input_t> &input, PNV_SCROLL_PACKET packet);
  void passthrough(std::shared_ptr<input_t> &input, PSS_HSCROLL_PACKET packet);
  void passthrough(std::shared_ptr<input_t> &input, PNV_UNICODE_PACKET packet);
  void passthrough(PNV_UNICODE_PACKET packet);
  void passthrough(std::shared_ptr<input_t> &input, PNV_MULTI_CONTROLLER_PACKET packet);
  void passthrough(std::shared_ptr<input_t> &input, PSS_TOUCH_PACKET packet);
  void passthrough(std::shared_ptr<input_t> &input, PSS_PEN_PACKET packet);
  void passthrough(std::shared_ptr<input_t> &input, PSS_CONTROLLER_ARRIVAL_PACKET packet);
  void passthrough(std::shared_ptr<input_t> &input, PSS_CONTROLLER_TOUCH_PACKET packet);
  void passthrough(std::shared_ptr<input_t> &input, PSS_CONTROLLER_MOTION_PACKET packet);
  void passthrough(std::shared_ptr<input_t> &input, PSS_CONTROLLER_BATTERY_PACKET packet);
  void passthrough(std::shared_ptr<input_t> &input, PSS_STEAM_CONTROLLER_ATTRIBUTES_PACKET packet);

}  // namespace input
