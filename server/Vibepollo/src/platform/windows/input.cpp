/**
 * @file src/platform/windows/input.cpp
 * @brief Windows Keyboard (16-bit `0xE0` PS/2 scancode + foreground `HKL` + `KEYEVENTF_EXTENDEDKEY`),
 *        Batched UTF-16 Surrogate-Pair Unicode, Unified Pixel-Center Absolute Mouse, `[-32767, +32767]`
 *        Sliced Wheel Scroll, and RAII `std::unique_ptr` Gamepad Allocation (< 600 lines).
 */
#include "input_context_types.h"
#include "keylayout.h"
#include "win32_input_builder.h"

#include <algorithm>
#include <cmath>

namespace platf {
  using namespace std::literals;

  constexpr touch_port_t target_touch_port {
    0,
    0,
    65535,
    65535
  };

  struct vigem_feedback_view_t {
    std::vector<gamepad_context_t> &gamepads;
    std::array<std::atomic_bool, MAX_GAMEPADS> &first_rumble_callback_logged;

    void rumble(target_t::pointer target, std::uint8_t largeMotor, std::uint8_t smallMotor) {
      if (config::input.forward_rumble == false) {
        return;
      }
      for (int x = 0; x < static_cast<int>(gamepads.size()); ++x) {
        auto &gamepad = gamepads[x];

        if (gamepad.gp.get() == target) {
          if (!first_rumble_callback_logged[x].exchange(true, std::memory_order_relaxed)) {
            BOOST_LOG(info) << "ViGEm rumble output callback observed for gamepad slot "sv << x;
          }

          uint16_t normalizedLargeMotor = largeMotor << 8;
          uint16_t normalizedSmallMotor = smallMotor << 8;

          gamepad_feedback_msg_t msg = gamepad_feedback_msg_t::make_rumble(
            gamepad.client_relative_index,
            normalizedLargeMotor,
            normalizedSmallMotor
          );
          msg.from_vigem = true;
          static_cast<void>(raise_gamepad_feedback_deduped(*gamepad.feedback_queue, msg, gamepad.last_rumble));
          return;
        }
      }
    }

    void set_rgb_led(target_t::pointer target, std::uint8_t r, std::uint8_t g, std::uint8_t b) {
      for (int x = 0; x < static_cast<int>(gamepads.size()); ++x) {
        auto &gamepad = gamepads[x];

        if (gamepad.gp.get() == target) {
          gamepad_feedback_msg_t msg = gamepad_feedback_msg_t::make_rgb_led(gamepad.client_relative_index, r, g, b);
          static_cast<void>(raise_gamepad_feedback_deduped(*gamepad.feedback_queue, msg, gamepad.last_rgb_led));
          return;
        }
      }
    }
  };

  void vigem_t::rumble(target_t::pointer target, std::uint8_t largeMotor, std::uint8_t smallMotor) {
    vigem_feedback_view_t {gamepads, first_rumble_callback_logged}.rumble(target, largeMotor, smallMotor);
  }

  void vigem_t::set_rgb_led(target_t::pointer target, std::uint8_t r, std::uint8_t g, std::uint8_t b) {
    vigem_feedback_view_t {gamepads, first_rumble_callback_logged}.set_rgb_led(target, r, g, b);
  }

  static bool vhf_gamepad_selected() {
    return config::input.gamepad == "vhf"sv ||
           config::input.gamepad == "vhf_xbox"sv ||
           config::input.gamepad == "vhf_xbox_one"sv ||
           config::input.gamepad == "vhf_ds4"sv ||
           config::input.gamepad == "vhf_ds5"sv ||
           config::input.gamepad == "vhf_switch"sv ||
           config::input.gamepad == "vhf_steam"sv;
  }

  static vhf_profile_e vhf_desired_profile(const gamepad_arrival_t &metadata) {
    return vhf_gamepad::select_desired_profile(
      config::input.gamepad,
      metadata.type,
      metadata.capabilities,
      config::input.motion_as_ds4,
      config::input.touchpad_as_ds4
    );
  }

  input_t input() {
    input_t result {new input_raw_t {}};
    auto &raw = *(input_raw_t *) result.get();

    raw.vhf = std::make_unique<vhf_gamepad_t>();
    const bool vhf_available = raw.vhf->probe();
    if (config::input.keyboard_mouse_backend == "auto"sv ||
        config::input.keyboard_mouse_backend == "vhf"sv) {
      raw.vhf_keyboard_mouse = raw.vhf->open_keyboard_mouse();
    }

    raw.usbip = std::make_unique<usbip_gamepad_t>();
    const bool usbip_available = raw.usbip->probe();

    raw.vigem = std::make_unique<vigem_t>();
    raw.vigem->vhf_gamepad_available = vhf_available &&
                                       (config::input.gamepad == "auto" || vhf_gamepad_selected());
    raw.vigem->vhf_gamepad_available = raw.vigem->vhf_gamepad_available ||
                                       (usbip_available && (config::input.gamepad == "usbip_ds5" ||
                                                            dualsense_usbip_gamepad::enabled()));
    if (raw.vigem->init()) {
      raw.vigem.reset();
    }

    raw.fnCreateSyntheticPointerDevice = (decltype(CreateSyntheticPointerDevice) *) GetProcAddress(GetModuleHandleA("user32.dll"), "CreateSyntheticPointerDevice");
    raw.fnInjectSyntheticPointerInput = (decltype(InjectSyntheticPointerInput) *) GetProcAddress(GetModuleHandleA("user32.dll"), "InjectSyntheticPointerInput");
    raw.fnDestroySyntheticPointerDevice = (decltype(DestroySyntheticPointerDevice) *) GetProcAddress(GetModuleHandleA("user32.dll"), "DestroySyntheticPointerDevice");

    return result;
  }

  static void send_inputs_batch(const INPUT *inputs, uint32_t count) {
    if (!inputs || count == 0) {
      return;
    }
#ifdef _WIN32
    if (platf::winlogon_broker::dispatch_inputs_uipi_safe(inputs, count)) {
      return;
    }
#endif
    if (SendInput(count, const_cast<INPUT *>(inputs), sizeof(INPUT)) == count) {
      return;
    }
    if (syncThreadDesktop() && SendInput(count, const_cast<INPUT *>(inputs), sizeof(INPUT)) == count) {
      return;
    }
    BOOST_LOG(error) << "Couldn't send input batch ("sv << count << ')';
  }

  void send_input(INPUT &i) {
#ifdef _WIN32
    if (platf::winlogon_broker::dispatch_input_uipi_safe(i)) {
      return;
    }
#endif
    if (SendInput(1, &i, sizeof(INPUT)) == 1) {
      return;
    }
    if (syncThreadDesktop() && SendInput(1, &i, sizeof(INPUT)) == 1) {
      return;
    }
    BOOST_LOG(error) << "Couldn't send input"sv;
  }

  static bool use_vhf_keyboard_mouse(input_raw_t *raw) {
    if (raw->vhf_keyboard_mouse && raw->vhf->keyboard_mouse_fallback_safe()) {
      raw->vhf_keyboard_mouse = false;
    }
    return raw->vhf_keyboard_mouse;
  }

  bool inject_synthetic_pointer_input(input_raw_t *input, HSYNTHETICPOINTERDEVICE device, const POINTER_TYPE_INFO *pointerInfo, UINT32 count) {
#ifdef _WIN32
    if (platf::winlogon_broker::dispatch_pointer_uipi_safe(pointerInfo, count)) {
      return true;
    }
#endif
    if (input->fnInjectSyntheticPointerInput(device, pointerInfo, count)) {
      return true;
    }
    return syncThreadDesktop() && input->fnInjectSyntheticPointerInput(device, pointerInfo, count);
  }

  void abs_mouse(input_t &input, const touch_port_t &touch_port, float x, float y) {
    // Guard against uninitialized zero-dimension viewport division by zero:
    if (touch_port.width <= 0 || touch_port.height <= 0) {
      return;
    }

    INPUT i {};
    i.type = INPUT_MOUSE;
    auto &mi = i.mi;

    mi.dwFlags =
      MOUSEEVENTF_MOVE |
      MOUSEEVENTF_ABSOLUTE |
      MOUSEEVENTF_VIRTUALDESK;

    // Unified Win32 pixel-center formula `((2 * px + 1) * 65535) / (2 * span)` matching
    // `win32_uipi::pixel_to_win32_abs_coord`, landing at exact integer pixel center under Win32 `/ 65536`:
    const double safe_x = std::isfinite(x) ? static_cast<double>(x) : 0.0;
    const double safe_y = std::isfinite(y) ? static_cast<double>(y) : 0.0;
    const std::int64_t span_w = static_cast<std::int64_t>(touch_port.width);
    const std::int64_t span_h = static_cast<std::int64_t>(touch_port.height);
    const std::int64_t px_x = std::clamp<std::int64_t>(
      static_cast<std::int64_t>(std::llround(safe_x + static_cast<double>(touch_port.offset_x))),
      0,
      span_w - 1
    );
    const std::int64_t px_y = std::clamp<std::int64_t>(
      static_cast<std::int64_t>(std::llround(safe_y + static_cast<double>(touch_port.offset_y))),
      0,
      span_h - 1
    );

    const long scaled_x = static_cast<long>(std::clamp<std::int64_t>(
      ((2LL * px_x + 1LL) * 65535LL) / (2LL * span_w),
      0LL,
      65535LL
    ));
    const long scaled_y = static_cast<long>(std::clamp<std::int64_t>(
      ((2LL * px_y + 1LL) * 65535LL) / (2LL * span_h),
      0LL,
      65535LL
    ));

    mi.dx = scaled_x;
    mi.dy = scaled_y;

    auto *raw = (input_raw_t *) input.get();
    if (use_vhf_keyboard_mouse(raw)) {
      if (raw->vhf->keyboard_mouse_absolute(
            static_cast<std::uint16_t>(scaled_x),
            static_cast<std::uint16_t>(scaled_y))) return;
      (void) raw->vhf->keyboard_mouse_fallback([&] { send_input(i); });
      return;
    }
    send_input(i);
  }

  void move_mouse(input_t &input, int deltaX, int deltaY) {
    auto *raw = (input_raw_t *) input.get();
    if (use_vhf_keyboard_mouse(raw)) {
      raw->vhf->keyboard_mouse_relative(deltaX, deltaY, 0, 0);
      return;
    }
    INPUT i {};
    i.type = INPUT_MOUSE;
    auto &mi = i.mi;

    mi.dwFlags = MOUSEEVENTF_MOVE;
    mi.dx = deltaX;
    mi.dy = deltaY;

    send_input(i);
  }

  util::point_t get_mouse_loc(input_t & /*input*/) {
    POINT p {};
    if (!GetCursorPos(&p)) {
      return util::point_t {0.0, 0.0};
    }
    return util::point_t {
      static_cast<double>(p.x),
      static_cast<double>(p.y)
    };
  }

  void button_mouse(input_t &input, int button, bool release) {
    auto *raw = (input_raw_t *) input.get();
    const auto hid_button = vhf_keyboard_mouse::mouse_button(button);
    const auto mask = hid_button ? static_cast<std::uint8_t>(1u << (hid_button - 1)) : 0;
    if (use_vhf_keyboard_mouse(raw) && hid_button != 0) {
      if (release) raw->vhf_held_buttons &= ~mask;
      else raw->vhf_held_buttons |= mask;
      raw->vhf->keyboard_mouse_button(hid_button, !release);
      return;
    }
    if (vhf_keyboard_mouse::consume_removed_button(raw->vhf_held_buttons, mask, release)) return;
    INPUT i {};
    i.type = INPUT_MOUSE;
    auto &mi = i.mi;

    if (button == 1) {
      mi.dwFlags = release ? MOUSEEVENTF_LEFTUP : MOUSEEVENTF_LEFTDOWN;
    } else if (button == 2) {
      mi.dwFlags = release ? MOUSEEVENTF_MIDDLEUP : MOUSEEVENTF_MIDDLEDOWN;
    } else if (button == 3) {
      mi.dwFlags = release ? MOUSEEVENTF_RIGHTUP : MOUSEEVENTF_RIGHTDOWN;
    } else if (button == 4) {
      mi.dwFlags = release ? MOUSEEVENTF_XUP : MOUSEEVENTF_XDOWN;
      mi.mouseData = XBUTTON1;
    } else {
      mi.dwFlags = release ? MOUSEEVENTF_XUP : MOUSEEVENTF_XDOWN;
      mi.mouseData = XBUTTON2;
    }

    send_input(i);
  }

  /// Slices wheel deltas into `[-32767, +32767]` chunks so Win32 `GET_WHEEL_DELTA_WPARAM` (`(short)HIWORD`)
  /// NEVER wraps 16-bit signed integers into violent reverse scrolling on high-velocity trackpad flicks!
  void scroll(input_t &input, int distance) {
    if (distance == 0) {
      return;
    }
    auto *raw = (input_raw_t *) input.get();
    if (use_vhf_keyboard_mouse(raw)) {
      raw->vhf->keyboard_mouse_relative(0, 0, distance, 0);
      return;
    }
    int64_t rem = distance;
    while (rem != 0) {
      const int32_t step = static_cast<int32_t>(std::clamp<int64_t>(rem, -32767LL, 32767LL));
      INPUT i {};
      i.type = INPUT_MOUSE;
      i.mi.dwFlags = MOUSEEVENTF_WHEEL;
      i.mi.mouseData = static_cast<DWORD>(step);
      send_input(i);
      rem -= step;
    }
  }

  void hscroll(input_t &input, int distance) {
    if (distance == 0) {
      return;
    }
    auto *raw = (input_raw_t *) input.get();
    if (use_vhf_keyboard_mouse(raw)) {
      raw->vhf->keyboard_mouse_relative(0, 0, 0, distance);
      return;
    }
    int64_t rem = distance;
    while (rem != 0) {
      const int32_t step = static_cast<int32_t>(std::clamp<int64_t>(rem, -32767LL, 32767LL));
      INPUT i {};
      i.type = INPUT_MOUSE;
      i.mi.dwFlags = MOUSEEVENTF_HWHEEL;
      i.mi.mouseData = static_cast<DWORD>(step);
      send_input(i);
      rem -= step;
    }
  }

  bool mouse_requires_scroll_ticks(input_t &input) {
    return use_vhf_keyboard_mouse((input_raw_t *) input.get());
  }

  bool keyboard_uses_native_repeat(input_t &input, std::uint16_t key) {
    auto *raw = (input_raw_t *) input.get();
    use_vhf_keyboard_mouse(raw);
    const auto [effective_key, _] = win32_input::canonicalize_win32_key_and_flags(key, 0U);
    const auto route = raw->vhf_key_routes.keys[effective_key];
    return route != 0 && route != vhf_keyboard_mouse::win32_fallback;
  }

  void keyboard_update(input_t &input, uint16_t modcode, bool release, uint8_t flags) {
    auto *raw = (input_raw_t *) input.get();
    const bool vhf_active = use_vhf_keyboard_mouse(raw);
    const auto [effective_key, norm_flags] = win32_input::canonicalize_win32_key_and_flags(modcode, flags);
    flags = norm_flags;
    const bool first_press = !release && raw->vhf_key_routes.keys[effective_key] == 0;
    if (vhf_active) {
      const auto route = raw->vhf_key_routes.keys[effective_key];
      if (route == vhf_keyboard_mouse::suppressed_fallback) {
        if (release) raw->vhf_key_routes.keys[effective_key] = 0;
        return;
      }
      std::uint16_t usage = 0;
      if (!release && route == 0) {
        const auto consumer = vhf_keyboard_mouse::consumer_usage(effective_key & 0xFFU);
        if (consumer && raw->vhf->keyboard_mouse_consumer_supported()) {
          usage = vhf_keyboard_mouse::consumer_route | consumer;
        } else {
          usage = (flags & SS_KBE_FLAG_NON_NORMALIZED) ?
#ifdef _WIN32
                    vhf_keyboard_mouse::scan_usage(static_cast<std::uint16_t>(
                      MapVirtualKeyExW(effective_key & 0xFFU, 4 /*MAPVK_VK_TO_VSC_EX*/, win32_input::query_active_foreground_hkl())
                    )) :
#else
                    vhf_keyboard_mouse::scan_usage(static_cast<std::uint16_t>(MapVirtualKeyW(effective_key & 0xFFU, MAPVK_VK_TO_VSC_EX))) :
#endif
                    vhf_keyboard_mouse::key_usage(effective_key);
        }
      }
      const auto transition = raw->vhf_key_routes.update(effective_key, release, usage);
      if (transition.route != 0 && transition.route != vhf_keyboard_mouse::win32_fallback) {
        if (transition.emit) {
          if (transition.route & vhf_keyboard_mouse::consumer_route) {
            raw->vhf->keyboard_mouse_consumer(transition.route & 0xff, !release);
          } else {
            raw->vhf->keyboard_mouse_key(transition.route, !release);
          }
        }
        return;
      }
    } else {
      if (vhf_keyboard_mouse::consume_removed_key(raw->vhf_key_routes, effective_key, release)) return;
    }

    const win32_input::KeybdFlagMap fmap {
      static_cast<int>(INPUT_KEYBOARD),
      static_cast<uint32_t>(KEYEVENTF_EXTENDEDKEY),
      static_cast<uint32_t>(KEYEVENTF_KEYUP),
      static_cast<uint32_t>(KEYEVENTF_UNICODE),
      static_cast<uint32_t>(KEYEVENTF_SCANCODE),
    };
    const win32_input::BuiltKeybdSpec spec = win32_input::build_keyboard_spec_custom(
      effective_key,
      release,
      flags,
      config::input.always_send_scancodes,
      [](uint8_t vk) noexcept -> uint16_t {
#ifdef _WIN32
        return static_cast<uint16_t>(
          MapVirtualKeyExW(vk, 4 /*MAPVK_VK_TO_VSC_EX*/, win32_input::query_active_foreground_hkl())
        );
#else
        return static_cast<uint16_t>(MapVirtualKeyW(vk, MAPVK_VK_TO_VSC_EX));
#endif
      },
      fmap
    );

    INPUT i {};
    i.type = INPUT_KEYBOARD;
    i.ki.wVk = spec.wVk;
    i.ki.wScan = spec.wScan;
    i.ki.dwFlags = spec.dwFlags;

    if (vhf_active && !release) {
      if (!raw->vhf->keyboard_mouse_fallback([&] { send_input(i); }) && first_press) {
        raw->vhf_key_routes.keys[effective_key] = vhf_keyboard_mouse::suppressed_fallback;
      }
    } else {
      send_input(i);
    }
  }

  void unicode(input_t &input, const char *utf8, int size) {
    if (!utf8 || size <= 0) {
      return;
    }
    auto *raw = (input_raw_t *) input.get();
    const bool vhf_active = use_vhf_keyboard_mouse(raw);

    const win32_input::KeybdFlagMap fmap {
      static_cast<int>(INPUT_KEYBOARD),
      static_cast<uint32_t>(KEYEVENTF_EXTENDEDKEY),
      static_cast<uint32_t>(KEYEVENTF_KEYUP),
      static_cast<uint32_t>(KEYEVENTF_UNICODE),
      static_cast<uint32_t>(KEYEVENTF_SCANCODE),
    };

    auto send_unicode = [&] {
      (void) win32_input::emit_utf8_unicode_batches_generic<INPUT, 64>(
        utf8,
        size,
        [](INPUT *batch_ptr, uint32_t batch_count) -> bool {
#ifdef _WIN32
          send_inputs_batch(batch_ptr, batch_count);
#else
          for (uint32_t idx = 0; idx < batch_count; ++idx) {
            send_input(batch_ptr[idx]);
          }
#endif
          return true;
        },
        fmap
      );
    };

    if (vhf_active) {
      (void) raw->vhf->keyboard_mouse_fallback(send_unicode);
    } else {
      send_unicode();
    }
  }

  int alloc_gamepad(input_t &input, const gamepad_id_t &id, const gamepad_arrival_t &metadata, feedback_queue_t feedback_queue) {
    auto raw = (input_raw_t *) input.get();

    if (id.globalIndex < 0 || id.globalIndex >= MAX_GAMEPADS) {
      BOOST_LOG(error) << "Gamepad index out of range: "sv << id.globalIndex;
      return -1;
    }

    if (dualsense_usbip_gamepad::select_composite_dualsense(
          config::input.gamepad,
          vhf_desired_profile(metadata),
          dualsense_usbip_gamepad::enabled(),
          raw->usbip != nullptr && raw->usbip->available())) {
      if (raw->usbip && raw->usbip->alloc(id, metadata, feedback_queue) == 0) {
        raw->gamepad_backend[id.globalIndex] = gamepad_backend_e::usbip;
        return 0;
      }
      BOOST_LOG(error) << "Gamepad " << id.globalIndex << " could not create the requested DualSense USB/audio controller";
      return -1;
    }

    const bool vigem_available = raw->vigem != nullptr && raw->vigem->available();
    const bool vhf_available = raw->vhf != nullptr && raw->vhf->available();
    const bool automatic_vhf_fallback =
      config::input.gamepad == "auto"sv &&
      vhf_gamepad::select_automatic_backend(vigem_available, vhf_available) == vhf_gamepad::backend_e::vhf;
    const bool steam_client_prefers_vhf =
      config::input.gamepad == "auto"sv && vhf_available &&
      vhf_gamepad::is_steam_controller_client(metadata.type, metadata.capabilities);

    if (vhf_gamepad_selected() || automatic_vhf_fallback || steam_client_prefers_vhf) {
      const auto desired = vhf_desired_profile(metadata);

      if (config::input.gamepad == "vhf_steam"sv && desired != vhf_profile_e::steam_controller) {
        BOOST_LOG(info) << "Gamepad " << id.globalIndex << " is not a Steam Controller (2026) client controller (type "sv
                        << static_cast<int>(metadata.type) << ", capabilities "sv << metadata.capabilities
                        << "); vhf_steam is kept for Steam Controllers and this one gets the automatic choice"sv;
      }

      if (vhf_available) {
        BOOST_LOG(info) << "Gamepad " << id.globalIndex << " will use the Vibepollo virtual gamepad driver"sv
                        << (automatic_vhf_fallback ? " (automatic fallback)"sv :
                            steam_client_prefers_vhf ? " (Steam Controller client)"sv : ""sv);

        if (raw->vhf->alloc(id, feedback_queue, desired, metadata.capabilities) == 0) {
          raw->gamepad_backend[id.globalIndex] = gamepad_backend_e::vhf;
          return 0;
        }
      }

      const bool explicit_profile = config::input.gamepad != "vhf"sv && config::input.gamepad != "auto"sv;
      if (vhf_available && desired != vhf_profile_e::automatic && !explicit_profile) {
        BOOST_LOG(warning) << "Gamepad " << id.globalIndex
                           << " could not get the profile its controller type suggests; retrying with the driver's automatic profile"sv;
        if (raw->vhf->alloc(id, feedback_queue, vhf_profile_e::automatic, metadata.capabilities) == 0) {
          raw->gamepad_backend[id.globalIndex] = gamepad_backend_e::vhf;
          return 0;
        }
      }

      if (automatic_vhf_fallback) {
        BOOST_LOG(error) << "Gamepad " << id.globalIndex << " could not be created on the Vibepollo virtual gamepad driver"sv;
        return -1;
      }

      if (explicit_profile && desired != vhf_profile_e::automatic && !steam_client_prefers_vhf) {
        BOOST_LOG(error) << "Gamepad " << id.globalIndex << " could not create the requested Vibepollo controller profile; refusing to substitute another profile"sv;
        return -1;
      }

      BOOST_LOG(error) << "Gamepad " << id.globalIndex << " could not be created on the Vibepollo virtual gamepad driver; falling back to ViGEmBus"sv;
    }

    if (!raw->vigem) {
      return 0;
    }

    VIGEM_TARGET_TYPE selectedGamepadType;
    if (config::input.gamepad == "x360"sv) {
      selectedGamepadType = Xbox360Wired;
    } else if (config::input.gamepad == "ds4"sv) {
      selectedGamepadType = DualShock4Wired;
    } else if (metadata.type == LI_CTYPE_PS) {
      selectedGamepadType = DualShock4Wired;
    } else if (metadata.type == LI_CTYPE_XBOX) {
      selectedGamepadType = Xbox360Wired;
    } else if (config::input.motion_as_ds4 && (metadata.capabilities & (LI_CCAP_ACCEL | LI_CCAP_GYRO))) {
      selectedGamepadType = DualShock4Wired;
    } else if (config::input.touchpad_as_ds4 && (metadata.capabilities & LI_CCAP_TOUCHPAD)) {
      selectedGamepadType = DualShock4Wired;
    } else {
      selectedGamepadType = Xbox360Wired;
    }

    const auto result = raw->vigem->alloc_gamepad_internal(id, feedback_queue, selectedGamepadType);
    if (result == 0) {
      raw->gamepad_backend[id.globalIndex] = gamepad_backend_e::vigem;
    }
    return result;
  }

  void freeInput(void *p) {
    delete static_cast<input_raw_t *>(p);
  }

  platform_caps::caps_t get_capabilities() {
    platform_caps::caps_t caps = 0;
    const bool composite_dualsense = config::input.gamepad == "usbip_ds5"sv || dualsense_usbip_gamepad::enabled();
    if (vhf_gamepad::supports_controller_touch(config::input.gamepad, composite_dualsense)) {
      caps |= platform_caps::controller_touch;
    }

    if (GetProcAddress(GetModuleHandleA("user32.dll"), "CreateSyntheticPointerDevice") != nullptr) {
      if (config::input.native_pen_touch) {
        caps |= platform_caps::pen_touch;
      }
    } else {
      BOOST_LOG(warning) << "Touch input requires Windows 10 1809 or later"sv;
    }
    return caps;
  }

}  // namespace platf
