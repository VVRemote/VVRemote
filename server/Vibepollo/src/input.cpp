/**
 * @file src/input.cpp
 * @brief Core keyboard (`0xE0`-extended + `utf8_carry.reset()`), mouse, scroll, gamepad state,
 *        queue ingress, and disconnect cleanup compilation unit (zero mid-file `#include`s, < 720 lines).
 */
#include "input_internal.h"

#include <bitset>
#include <chrono>
#include <cmath>
#include <thread>
#include <unordered_map>

#include "config.h"
#include "input_scroll_policy.h"
#include "logging.h"
#include "utility.h"

using namespace std::literals;

namespace input {

  constexpr auto VKEY_SHIFT = 0x10, VKEY_LSHIFT = 0xA0, VKEY_RSHIFT = 0xA1;
  constexpr auto VKEY_CONTROL = 0x11, VKEY_LCONTROL = 0xA2, VKEY_RCONTROL = 0xA3;
  constexpr auto VKEY_MENU = 0x12, VKEY_LMENU = 0xA4, VKEY_RMENU = 0xA5;

  template<std::size_t N>
  int alloc_id(std::bitset<N> &gamepad_mask) {
    for (int x = 0; x < static_cast<int>(gamepad_mask.size()); ++x) {
      if (!gamepad_mask[x]) {
        gamepad_mask[x] = true;
        return x;
      }
    }
    return -1;
  }

  template<std::size_t N>
  void free_id(std::bitset<N> &gamepad_mask, int id) {
    gamepad_mask[id] = false;
  }

  static std::unordered_map<uint16_t, host_key_t> host_keys;
  static std::array<std::uint8_t, BUTTON_X2 + 1> mouse_press {};
  static std::array<input_t *, BUTTON_X2 + 1> mouse_press_owner {};

  platf::input_t platf_input;
  std::unique_ptr<mouse_input::controller_t> mouse_controller;
  static std::bitset<platf::MAX_GAMEPADS> gamepadMask {};

  void free_gamepad(platf::input_t &platf_input, int id) {
    platf::gamepad_update(platf_input, id, platf::gamepad_state_t {});
    platf::free_gamepad(platf_input, id);
    free_id(gamepadMask, id);
  }

  void send_gamepad_state(const gamepad_t &gamepad) {
    auto state = gamepad.gamepad_state;
    if (gamepad.guide_key_down) {
      state.buttonFlags |= platf::HOME;
    }
    platf::gamepad_update(platf_input, gamepad.id, state);
  }

  void reset_gamepad(gamepad_t &gamepad) {
    if (gamepad.back_timeout_id) {
      task_pool.cancel(gamepad.back_timeout_id);
      gamepad.back_timeout_id = nullptr;
    }
    if (gamepad.id >= 0) {
      free_gamepad(platf_input, gamepad.id);
      gamepad.id = -1;
    }
    gamepad.alloc_failed = false;
    gamepad.arrival_type = 0;
    gamepad.arrival_capabilities = 0;
    gamepad.pending_steam_attributes.reset();
    gamepad.gamepad_state = {};
    gamepad.guide_key_down = false;
    gamepad.back_button_state = button_state_e::NONE;
  }

  void passthrough(std::shared_ptr<input_t> &input, PNV_REL_MOUSE_MOVE_PACKET packet) {
    if (!config::input.mouse) {
      return;
    }
    input->mouse_left_button_delay = false;
    mouse_controller->move_relative({util::endian::big(packet->deltaX), util::endian::big(packet->deltaY)});
  }

  std::optional<std::pair<float, float>> client_to_touchport(
    std::shared_ptr<input_t> &input,
    const std::pair<float, float> &val,
    const std::pair<float, float> &size
  ) {
    auto &touch_port = input->touch_port;
    if (!touch_port) {
      BOOST_LOG(verbose) << "Ignoring absolute input while capture geometry is unavailable"sv;
      return std::nullopt;
    }
    auto scalarX = touch_port.width / size.first;
    auto scalarY = touch_port.height / size.second;
    float x = std::clamp(val.first, 0.0f, size.first) * scalarX;
    float y = std::clamp(val.second, 0.0f, size.second) * scalarY;
    auto offsetX = touch_port.client_offsetX;
    auto offsetY = touch_port.client_offsetY;
    x = (std::clamp(x, offsetX, (size.first * scalarX) - offsetX) - offsetX) * touch_port.scalar_inv;
    y = (std::clamp(y, offsetY, (size.second * scalarY) - offsetY) - offsetY) * touch_port.scalar_inv;
#ifdef __linux__
    float final_x = (x + touch_port.offset_x * touch_port.scalar_tpcoords) / touch_port.scalar_tpcoords;
    float final_y = (y + touch_port.offset_y * touch_port.scalar_tpcoords) / touch_port.scalar_tpcoords;
#else
    float final_x = x / touch_port.scalar_tpcoords;
    float final_y = y / touch_port.scalar_tpcoords;
#endif
    return std::pair {final_x, final_y};
  }

  void passthrough(std::shared_ptr<input_t> &input, PNV_MOUSE_BUTTON_PACKET packet) {
    auto release = util::endian::little(packet->header.magic) == MOUSE_BUTTON_UP_EVENT_MAGIC_GEN5;
    if (!config::input.mouse && !release) {
      return;
    }
    auto button = util::endian::big(packet->button);
    if (button <= 0 || button >= static_cast<int>(mouse_press.size())) {
      return;
    }
    if (button > 0 && button < static_cast<int>(mouse_press.size())) {
      if (release && mouse_press_owner[button] != input.get()) {
        return;
      }
      if (mouse_press[button] != release) {
        return;
      }
      mouse_press[button] = !release;
    }
    if (button == BUTTON_LEFT && release && input->mouse_left_button_delay && !input->mouse_left_button_timeout) {
      auto f = [input]() {
        input->mouse_left_button_timeout = nullptr;
        if (mouse_press[BUTTON_LEFT] || mouse_press_owner[BUTTON_LEFT] != input.get()) {
          return;
        }
        platf::button_mouse(platf_input, BUTTON_LEFT, true);
        mouse_press_owner[BUTTON_LEFT] = nullptr;
      };
      input->mouse_left_button_timeout = task_pool.pushDelayed(std::move(f), 10ms).task_id;
      return;
    }
    if (button == BUTTON_RIGHT && !release && input->mouse_left_button_delay && input->mouse_left_button_timeout) {
      platf::button_mouse(platf_input, BUTTON_RIGHT, false);
      platf::button_mouse(platf_input, BUTTON_RIGHT, true);
      mouse_press[BUTTON_RIGHT] = false;
      mouse_press_owner[BUTTON_RIGHT] = nullptr;
      return;
    }
    platf::button_mouse(platf_input, button, release);
    if (button > 0 && button < static_cast<int>(mouse_press_owner.size())) {
      mouse_press_owner[button] = release ? nullptr : input.get();
    }
  }

  short map_keycode(short keycode) {
    auto it = config::input.keybindings.find(keycode);
    return (it != std::end(config::input.keybindings)) ? it->second : keycode;
  }

  inline void update_shortcutFlags(int *flags, short keyCode, bool release) {
    switch (keyCode) {
      case VKEY_SHIFT:
      case VKEY_LSHIFT:
      case VKEY_RSHIFT:
        if (release) {
          *flags &= ~input_t::SHIFT;
        } else {
          *flags |= input_t::SHIFT;
        }
        break;
      case VKEY_CONTROL:
      case VKEY_LCONTROL:
      case VKEY_RCONTROL:
        if (release) {
          *flags &= ~input_t::CTRL;
        } else {
          *flags |= input_t::CTRL;
        }
        break;
      case VKEY_MENU:
      case VKEY_LMENU:
      case VKEY_RMENU:
        if (release) {
          *flags &= ~input_t::ALT;
        } else {
          *flags |= input_t::ALT;
        }
        break;
    }
  }

  bool is_modifier(uint16_t keyCode) {
    switch (keyCode) {
      case VKEY_SHIFT:
      case VKEY_LSHIFT:
      case VKEY_RSHIFT:
      case VKEY_CONTROL:
      case VKEY_LCONTROL:
      case VKEY_RCONTROL:
      case VKEY_MENU:
      case VKEY_LMENU:
      case VKEY_RMENU:
        return true;
      default:
        return false;
    }
  }

  uint16_t host_keycode(uint16_t key) {
    switch (key) {
      case VKEY_SHIFT:
        return VKEY_LSHIFT;
      case VKEY_CONTROL:
        return VKEY_LCONTROL;
      case VKEY_MENU:
        return VKEY_LMENU;
      default:
        return key;
    }
  }

  void refresh_shortcut_flags(input_t &input) {
    input.shortcutFlags = 0;
    for (const auto &[key, held] : input.keys) {
      update_shortcutFlags(&input.shortcutFlags, held.host_key, false);
    }
  }

  void release_key(const held_key_t &key) {
    auto it = host_keys.find(host_keycode(key.host_key));
    if (it != host_keys.end() && --it->second.owners == 0) {
      platf::keyboard_update(platf_input, it->second.key, true, it->second.flags);
      host_keys.erase(it);
    }
  }

  void send_key_and_modifiers(const held_key_t &key, int shortcut_flags) {
    uint8_t synthetic = 0;
    const auto inject = [&](uint8_t mask, int shortcut, uint16_t generic, uint16_t left, uint16_t right) {
      if ((key.modifiers & mask) && !(shortcut_flags & shortcut) &&
          !host_keys.contains(left) && !host_keys.contains(right)) {
        synthetic |= mask;
        platf::keyboard_update(platf_input, generic, false, key.flags);
      }
    };
    inject(MODIFIER_SHIFT, input_t::SHIFT, VKEY_SHIFT, VKEY_LSHIFT, VKEY_RSHIFT);
    inject(MODIFIER_CTRL, input_t::CTRL, VKEY_CONTROL, VKEY_LCONTROL, VKEY_RCONTROL);
    inject(MODIFIER_ALT, input_t::ALT, VKEY_MENU, VKEY_LMENU, VKEY_RMENU);
    platf::keyboard_update(platf_input, key.host_key, false, key.flags);
    if (synthetic & MODIFIER_SHIFT) {
      platf::keyboard_update(platf_input, VKEY_SHIFT, true, key.flags);
    }
    if (synthetic & MODIFIER_CTRL) {
      platf::keyboard_update(platf_input, VKEY_CONTROL, true, key.flags);
    }
    if (synthetic & MODIFIER_ALT) {
      platf::keyboard_update(platf_input, VKEY_MENU, true, key.flags);
    }
  }

  void repeat_key(std::shared_ptr<input_t> input, uint16_t key_code) {
    auto it = input->keys.find(key_code);
    if (it == input->keys.end()) {
      input->key_press_repeat_id = nullptr;
      return;
    }
    auto held = it->second;
    const auto &host = host_keys.at(host_keycode(held.host_key));
    held.host_key = host.key;
    held.flags = host.flags;
    bool native_repeat = false;
#ifdef _WIN32
    native_repeat = platf::keyboard_uses_native_repeat(platf_input, host.key);
#endif
    if (!native_repeat) {
      send_key_and_modifiers(held, input->shortcutFlags);
    }
    input->key_press_repeat_id = task_pool.pushDelayed(repeat_key, config::input.key_repeat_period, input, key_code).task_id;
  }

  bool passthrough_guide_key(input_t &input, uint16_t key_code, bool release, bool guide_press_allowed = true) {
    if (input.guide_button_key == 0 || key_code != input.guide_button_key) {
      return false;
    }
    if (input.guide_key_pressed == !release) {
      return true;
    }
    input.guide_key_pressed = !release;
    if (input.guide_button_controller < 0 ||
        input.guide_button_controller >= static_cast<int>(input.gamepads.size())) {
      return true;
    }
    auto &gamepad = input.gamepads[input.guide_button_controller];
    if (release) {
      if (gamepad.guide_key_down) {
        gamepad.guide_key_down = false;
        send_gamepad_state(gamepad);
      }
    } else if (guide_press_allowed && config::input.keyboard && config::input.controller && gamepad.id >= 0) {
      gamepad.guide_key_down = true;
      send_gamepad_state(gamepad);
    }
    return true;
  }

  void passthrough(std::shared_ptr<input_t> &input, PNV_KEYBOARD_PACKET packet, bool guide_press_allowed = true) {
    input->utf8_carry.reset();
    constexpr uint8_t kSsKbeFlagExtended = 0x02U;
    const bool release = util::endian::little(packet->header.magic) == KEY_UP_EVENT_MAGIC;
    const uint16_t raw_packet_key = static_cast<uint16_t>(util::endian::little(packet->keyCode));
    const uint16_t raw_high = static_cast<uint16_t>(raw_packet_key & 0xFF00U);
    const bool is_clean_edge_high = ((raw_high & ~0x8300U) == 0U);
    const bool is_pause_e1 = (is_clean_edge_high && ((raw_high & 0x0200U) != 0U)) || (raw_high == 0xE100U);
    const uint16_t base_vk =
      (is_pause_e1 && (raw_packet_key & 0x00FFU) == 0U) ? uint16_t {0x0013U} : static_cast<uint16_t>(raw_packet_key & 0x00FFU);
    const bool never_extended = is_pause_e1 || (base_vk == 0x0013U) || (base_vk == 0x00A1U);
    const bool is_extended_key =
      !never_extended &&
      (((packet->flags & kSsKbeFlagExtended) != 0) ||
       (is_clean_edge_high && ((raw_high & 0x0100U) != 0U)) ||
       (raw_high == 0xE000U));
    const uint8_t effective_kbe_flags = is_extended_key ? static_cast<uint8_t>(packet->flags | kSsKbeFlagExtended) : static_cast<uint8_t>(packet->flags & ~kSsKbeFlagExtended);
    const uint16_t key_code =
      (base_vk == 0x000DU && is_extended_key) ? static_cast<uint16_t>(0x0100U | base_vk) : base_vk;
    if (passthrough_guide_key(*input, key_code, release, guide_press_allowed)) {
      return;
    }
    auto it = input->keys.find(key_code);
    if (release) {
      if (it == input->keys.end()) {
        return;
      }
      if (input->repeating_key == key_code) {
        task_pool.cancel(input->key_press_repeat_id);
        input->key_press_repeat_id = nullptr;
      }
      release_key(it->second);
      input->keys.erase(it);
      refresh_shortcut_flags(*input);
      return;
    }
    if (!config::input.keyboard || it != input->keys.end()) {
      return;
    }
    if (input->shortcutFlags == input_t::SHORTCUT && apply_shortcut(key_code) > 0) {
      return;
    }

    uint8_t synthetic_modifiers = 0;
    if (!is_modifier(key_code)) {
      int client_modifier_flags = 0;
      for (const auto &[client_key, held] : input->keys) {
        update_shortcutFlags(&client_modifier_flags, client_key, false);
      }
      if (input->guide_key_pressed) {
        update_shortcutFlags(&client_modifier_flags, input->guide_button_key, false);
      }
      if ((packet->modifiers & MODIFIER_SHIFT) && !(client_modifier_flags & input_t::SHIFT)) {
        synthetic_modifiers |= MODIFIER_SHIFT;
      }
      if ((packet->modifiers & MODIFIER_CTRL) && !(client_modifier_flags & input_t::CTRL)) {
        synthetic_modifiers |= MODIFIER_CTRL;
      }
      if ((packet->modifiers & MODIFIER_ALT) && !(client_modifier_flags & input_t::ALT)) {
        synthetic_modifiers |= MODIFIER_ALT;
      }
    }
    const uint16_t mapped_host_key =
      (key_code == 0x010DU && config::input.keybindings.find(0x010D) == std::end(config::input.keybindings)) ? static_cast<uint16_t>(0x0100U | (static_cast<uint16_t>(map_keycode(0x000D)) & 0x00FFU)) : static_cast<uint16_t>(map_keycode(static_cast<short>(key_code)));
    held_key_t held {mapped_host_key, effective_kbe_flags, synthetic_modifiers};
    input->keys.emplace(key_code, held);
    auto &host = host_keys[host_keycode(held.host_key)];
    if (host.owners++ == 0) {
      host.key = held.host_key;
      host.flags = held.flags;
      send_key_and_modifiers(held, input->shortcutFlags);
    }
    refresh_shortcut_flags(*input);
    task_pool.cancel(input->key_press_repeat_id);
    input->key_press_repeat_id = nullptr;
    input->repeating_key = key_code;
    bool native_repeat = false;
#ifdef _WIN32
    native_repeat = platf::keyboard_uses_native_repeat(platf_input, host.key);
#endif
    if (!native_repeat && config::input.key_repeat_delay.count() > 0) {
      input->key_press_repeat_id = task_pool.pushDelayed(repeat_key, config::input.key_repeat_delay, input, key_code).task_id;
    }
  }

  void passthrough(std::shared_ptr<input_t> &input, PNV_SCROLL_PACKET packet) {
    if (!config::input.mouse) {
      return;
    }
    bool full_ticks_only = !config::input.high_resolution_scrolling;
#ifdef _WIN32
    full_ticks_only = full_ticks_only || platf::mouse_requires_scroll_ticks(platf_input);
#endif
    if (!full_ticks_only) {
      const auto delta = scroll_policy::pass_through(input->accumulated_vscroll_delta, util::endian::big(packet->scrollAmt1));
      platf::scroll(platf_input, delta);
    } else {
      const auto full_ticks = scroll_policy::accumulate(input->accumulated_vscroll_delta, util::endian::big(packet->scrollAmt1));
      if (full_ticks) {
        platf::scroll(platf_input, full_ticks);
      }
    }
  }

  void passthrough(std::shared_ptr<input_t> &input, PSS_HSCROLL_PACKET packet) {
    if (!config::input.mouse) {
      return;
    }
    bool full_ticks_only = !config::input.high_resolution_scrolling;
#ifdef _WIN32
    full_ticks_only = full_ticks_only || platf::mouse_requires_scroll_ticks(platf_input);
#endif
    if (!full_ticks_only) {
      const auto delta = scroll_policy::pass_through(input->accumulated_hscroll_delta, util::endian::big(packet->scrollAmount));
      platf::hscroll(platf_input, delta);
    } else {
      const auto full_ticks = scroll_policy::accumulate(input->accumulated_hscroll_delta, util::endian::big(packet->scrollAmount));
      if (full_ticks) {
        platf::hscroll(platf_input, full_ticks);
      }
    }
  }

  void forward_steam_attributes(const gamepad_t &gamepad, platf::steam_controller_attributes_t attributes) {
    if (gamepad.arrival_type != LI_CTYPE_STEAM || !(gamepad.arrival_capabilities & LI_CCAP_STEAM_ATTRIBUTES)) {
      BOOST_LOG(debug) << "Ignoring Steam Controller attributes for controller ["sv
                       << static_cast<std::uint32_t>(attributes.id.clientRelativeIndex)
                       << "]: not announced as a Steam Controller with LI_CCAP_STEAM_ATTRIBUTES"sv;
      return;
    }
    attributes.id.globalIndex = gamepad.id;
    platf::gamepad_attributes(platf_input, attributes);
  }

  void passthrough(std::shared_ptr<input_t> &input, PSS_CONTROLLER_ARRIVAL_PACKET packet) {
    if (!config::input.controller) {
      return;
    }
    if (packet->controllerNumber >= input->gamepads.size()) {
      BOOST_LOG(warning) << "ControllerNumber out of range ["sv << packet->controllerNumber << ']';
      return;
    }
    const auto speaker_owner = input->speaker_bindings.take(packet->controllerNumber);
    auto &gamepad = input->gamepads[packet->controllerNumber];
    if (gamepad.id >= 0) {
      BOOST_LOG(warning) << "ControllerNumber already allocated ["sv << packet->controllerNumber << ']';
      return;
    }
    gamepad.alloc_failed = false;
    gamepad.arrival_type = packet->type;
    gamepad.arrival_capabilities = util::endian::little(packet->capabilities);

    platf::gamepad_arrival_t arrival {
      packet->type,
      util::endian::little(packet->capabilities),
      util::endian::little(packet->supportedButtonFlags),
      input->persist_gamepads,
      speaker_owner,
    };

    auto id = alloc_id(gamepadMask);
    if (id < 0) {
      gamepad.alloc_failed = true;
      gamepad.pending_steam_attributes.reset();
      return;
    }
    if (platf::alloc_gamepad(platf_input, {id, packet->controllerNumber}, arrival, input->feedback_queue)) {
      free_id(gamepadMask, id);
      gamepad.alloc_failed = true;
      gamepad.pending_steam_attributes.reset();
      return;
    }
    gamepad.id = id;
    input->allocated_gamepads.fetch_or(1u << packet->controllerNumber, std::memory_order_relaxed);
    if (gamepad.pending_steam_attributes) {
      auto attributes = *gamepad.pending_steam_attributes;
      gamepad.pending_steam_attributes.reset();
      forward_steam_attributes(gamepad, attributes);
    }
  }

  void copy_steam_attribute_string(std::array<char, 16> &dst, const char (&src)[16]) {
    dst.fill('\0');
    for (std::size_t i = 0; i < dst.size() - 1 && src[i] != '\0'; ++i) {
      const auto c = static_cast<unsigned char>(src[i]);
      dst[i] = (c >= 0x20 && c <= 0x7E) ? static_cast<char>(c) : '?';
    }
  }

  void passthrough(std::shared_ptr<input_t> &input, PSS_STEAM_CONTROLLER_ATTRIBUTES_PACKET packet) {
    if (!config::input.controller) {
      return;
    }
    if (packet->controllerNumber >= input->gamepads.size()) {
      BOOST_LOG(warning) << "ControllerNumber out of range ["sv << static_cast<std::uint32_t>(packet->controllerNumber) << ']';
      return;
    }
    auto &gamepad = input->gamepads[packet->controllerNumber];
    platf::steam_controller_attributes_t attributes {};
    attributes.id = {gamepad.id, packet->controllerNumber};
    attributes.transport = packet->transport;
    attributes.valid_mask = packet->validMask;
    attributes.firmware_build_time = util::endian::little(packet->firmwareBuildTime);
    attributes.bootloader_build_time = util::endian::little(packet->bootloaderBuildTime);
    attributes.board_revision = util::endian::little(packet->boardRevision);
    attributes.capabilities = util::endian::little(packet->capabilities);
    attributes.radio_firmware_build_time = util::endian::little(packet->radioFirmwareBuildTime);
    attributes.dongle_firmware_build_time = util::endian::little(packet->dongleFirmwareBuildTime);
    copy_steam_attribute_string(attributes.build_id, packet->buildId);
    copy_steam_attribute_string(attributes.unit_serial, packet->unitSerial);
    copy_steam_attribute_string(attributes.board_serial, packet->boardSerial);

    if (gamepad.id < 0) {
      if (!gamepad.alloc_failed) {
        gamepad.pending_steam_attributes = attributes;
      }
      return;
    }
    forward_steam_attributes(gamepad, attributes);
  }

  void passthrough(std::shared_ptr<input_t> &input, PNV_MULTI_CONTROLLER_PACKET packet) {
    if (packet->controllerNumber < 0 ||
        packet->controllerNumber >= static_cast<short>(input->gamepads.size())) {
      BOOST_LOG(warning) << "ControllerNumber out of range ["sv << packet->controllerNumber << ']';
      return;
    }
    for (std::size_t i = 0; i < input->gamepads.size(); ++i) {
      if (!(packet->activeGamepadMask & (1 << i)) &&
          (input->gamepads[i].id >= 0 || input->gamepads[i].back_timeout_id || input->gamepads[i].alloc_failed ||
           input->gamepads[i].pending_steam_attributes)) {
        reset_gamepad(input->gamepads[i]);
        input->allocated_gamepads.fetch_and(~(1u << i), std::memory_order_relaxed);
      }
    }
    if (!config::input.controller) {
      return;
    }

    auto &gamepad = input->gamepads[packet->controllerNumber];
    if ((packet->activeGamepadMask & (1 << packet->controllerNumber)) && gamepad.id < 0 && !gamepad.alloc_failed) {
      auto id = alloc_id(gamepadMask);
      if (id < 0) {
        gamepad.alloc_failed = true;
        gamepad.pending_steam_attributes.reset();
        return;
      }
      if (platf::alloc_gamepad(
            platf_input,
            {id, static_cast<uint8_t>(packet->controllerNumber)},
            {0, 0, 0, input->persist_gamepads},
            input->feedback_queue
          )) {
        free_id(gamepadMask, id);
        gamepad.alloc_failed = true;
        gamepad.pending_steam_attributes.reset();
        BOOST_LOG(warning) << "ControllerNumber ["sv << packet->controllerNumber
                           << "] could not be allocated; ignoring its input until the client removes and re-adds it"sv;
        return;
      }
      gamepad.id = id;
      input->allocated_gamepads.fetch_or(1u << packet->controllerNumber, std::memory_order_relaxed);
    }
    if (gamepad.id < 0) {
      if (!gamepad.alloc_failed && (packet->activeGamepadMask & (1 << packet->controllerNumber))) {
        BOOST_LOG(warning) << "ControllerNumber ["sv << packet->controllerNumber << "] not allocated"sv;
      }
      return;
    }

    std::uint16_t bf = packet->buttonFlags;
    std::uint32_t bf2 = static_cast<std::uint16_t>(packet->buttonFlags2);
    platf::gamepad_state_t gamepad_state {
      bf | (bf2 << 16),
      packet->leftTrigger,
      packet->rightTrigger,
      packet->leftStickX,
      packet->leftStickY,
      packet->rightStickX,
      packet->rightStickY
    };

    auto bf_new = gamepad_state.buttonFlags;
    switch (gamepad.back_button_state) {
      case button_state_e::UP:
        if (!(platf::BACK & bf_new)) {
          gamepad.back_button_state = button_state_e::NONE;
        }
        gamepad_state.buttonFlags &= ~platf::BACK;
        break;
      case button_state_e::DOWN:
        if (platf::BACK & bf_new) {
          gamepad.back_button_state = button_state_e::NONE;
        }
        gamepad_state.buttonFlags |= platf::BACK;
        break;
      case button_state_e::NONE:
        break;
    }

    bf = gamepad_state.buttonFlags ^ gamepad.gamepad_state.buttonFlags;
    bf_new = gamepad_state.buttonFlags;
    if (platf::BACK & bf) {
      if (platf::BACK & bf_new) {
        if (config::input.back_button_timeout >= 0ms) {
          auto f = [input, controller = packet->controllerNumber]() {
            auto &gp = input->gamepads[controller];
            auto &st = gp.gamepad_state;
            gp.back_button_state = button_state_e::UP;
            st.buttonFlags &= ~platf::BACK;
            send_gamepad_state(gp);
            st.buttonFlags |= platf::HOME;
            send_gamepad_state(gp);
            std::this_thread::sleep_for(std::chrono::milliseconds(100));
            st.buttonFlags &= ~platf::HOME;
            send_gamepad_state(gp);
            gp.back_timeout_id = nullptr;
          };
          gamepad.back_timeout_id = task_pool.pushDelayed(std::move(f), config::input.back_button_timeout).task_id;
        }
      } else if (gamepad.back_timeout_id) {
        task_pool.cancel(gamepad.back_timeout_id);
        gamepad.back_timeout_id = nullptr;
      }
    }

    gamepad.gamepad_state = gamepad_state;
    send_gamepad_state(gamepad);
  }

  void passthrough(std::shared_ptr<input_t> &input, std::vector<std::uint8_t> &&input_data, const crypto::PERM &permission) {
    bool schedule_input_task = false;
    if (!(permission & crypto::PERM::_all_inputs)) {
      return;
    }
    const auto packet = validate_packet(input_data);
    if (!packet) {
      return;
    }

    if ((permission & crypto::PERM::_all_inputs) != crypto::PERM::_all_inputs) {
      switch (packet->magic) {
        case MULTI_CONTROLLER_MAGIC_GEN5:
        case SS_CONTROLLER_ARRIVAL_MAGIC:
        case SS_CONTROLLER_TOUCH_MAGIC:
        case SS_CONTROLLER_MOTION_MAGIC:
        case SS_CONTROLLER_BATTERY_MAGIC:
        case SS_STEAM_CONTROLLER_ATTRIBUTES_MAGIC:
          if (!(permission & crypto::PERM::input_controller)) {
            return;
          }
          break;
        case MOUSE_MOVE_REL_MAGIC_GEN5:
        case MOUSE_MOVE_ABS_MAGIC:
        case MOUSE_BUTTON_DOWN_EVENT_MAGIC_GEN5:
        case MOUSE_BUTTON_UP_EVENT_MAGIC_GEN5:
        case SCROLL_MAGIC_GEN5:
        case SS_HSCROLL_MAGIC:
          if (!(permission & crypto::PERM::input_mouse)) {
            return;
          }
          break;
        case KEY_DOWN_EVENT_MAGIC:
        case KEY_UP_EVENT_MAGIC:
        case UTF8_TEXT_EVENT_MAGIC:
          if (!(permission & crypto::PERM::input_kbd)) {
            return;
          }
          break;
        case SS_TOUCH_MAGIC:
          if (!(permission & crypto::PERM::input_touch)) {
            return;
          }
          break;
        case SS_PEN_MAGIC:
          if (!(permission & crypto::PERM::input_pen)) {
            return;
          }
          break;
        default:
          return;
      }
    }
    {
      std::lock_guard<std::mutex> lg(input->input_queue_lock);
      if (input->input_closed) {
        return;
      }
      input->input_queue.push_back({
        std::move(input_data),
        input->guide_permission_state.load(std::memory_order_acquire),
        (permission & crypto::PERM::input_controller) != crypto::PERM::_no,
      });
      schedule_input_task = geometry::request_serialized_worker_wake(input->input_queue_task_scheduled);
    }
    if (schedule_input_task) {
      task_pool.push(passthrough_next_message, input);
    }
  }

  void reset(std::shared_ptr<input_t> &input) {
    if (!input) {
      return;
    }
    {
      std::lock_guard<std::mutex> lg(input->input_queue_lock);
      if (input->input_closed) {
        return;
      }
      input->input_closed = true;
      input->input_queue.clear();
    }

    task_pool.push([input]() {
      task_pool.cancel(input->key_press_repeat_id);
      input->key_press_repeat_id = nullptr;
      task_pool.cancel(input->mouse_left_button_timeout);
      input->mouse_left_button_timeout = nullptr;
      for (int x = 1; x < static_cast<int>(mouse_press.size()); ++x) {
        if (mouse_press_owner[x] == input.get()) {
          platf::button_mouse(platf_input, x, true);
          mouse_press[x] = false;
          mouse_press_owner[x] = nullptr;
        }
      }
      for (const auto &[client_key, held] : input->keys) {
        release_key(held);
      }
      input->keys.clear();
      input->shortcutFlags = 0;
      input->guide_key_pressed = false;
      for (auto &gamepad : input->gamepads) {
        reset_gamepad(gamepad);
      }
      input->allocated_gamepads.store(0, std::memory_order_relaxed);
      if (input->client_context) {
        platf::touch_input_t touch {};
        touch.eventType = LI_TOUCH_EVENT_CANCEL_ALL;
        platf::touch_update(input->client_context.get(), {}, touch);
        platf::pen_input_t pen {};
        pen.eventType = LI_TOUCH_EVENT_CANCEL_ALL;
        platf::pen_update(input->client_context.get(), {}, pen);
        input->client_context.reset();
      }
      input->accumulated_vscroll_delta = 0;
      input->accumulated_hscroll_delta = 0;
      input->utf8_carry.reset();
      BOOST_LOG(debug) << "Released disconnected client's keyboard, mouse, controllers, touch and pen input";
    });
  }

}  // namespace input
