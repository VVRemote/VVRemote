/**
 * @file src/platform/windows/input_pointer.cpp
 * @brief Windows Multi-Touch & Stylus Pen (`InjectSyntheticPointerInput`) backend (< 535 lines):
 *        1. Negative multi-monitor virtual-screen origin (`SM_XVIRTUALSCREEN` / `SM_YVIRTUALSCREEN`)
 *           translation so left/top secondary monitors hit exact physical screen pixels!
 *        2. Lossless signed Cartesian `(tilt_x_deg, tilt_y_deg)` & explicit barrel-twist pass-through!
 *        3. Valid hover-cancel (`POINTER_FLAG_UPDATE` without `POINTER_FLAG_CANCELED` when not `INCONTACT`)!
 *        4. Preservation of `POINTER_FLAG_UPDATE` across 50ms keepalives + immediate lifted-slot compaction!
 */
#include "input_context_types.h"

#include <algorithm>
#include <cmath>
#include <cstring>

namespace platf {
  using namespace std::literals;

  struct client_input_raw_t;

  struct pointer_repeat_state_t {
    std::mutex mutex;
    std::uint64_t generation = 0;
    bool enabled = false;
    thread_pool_util::ThreadPool::task_id_t task {};
    client_input_raw_t *owner = nullptr;
  };

  struct client_input_raw_t: public client_input_t {
    explicit client_input_raw_t(input_t &input) {
      global = static_cast<input_raw_t *>(input.get());
      penRepeatState->owner = this;
      touchRepeatState->owner = this;
    }

    ~client_input_raw_t() override {
      {
        std::lock_guard lock {penRepeatState->mutex};
        penRepeatState->enabled = false;
        ++penRepeatState->generation;
        if (penRepeatState->task) task_pool.cancel(penRepeatState->task);
        penRepeatState->task = nullptr;
        penRepeatState->owner = nullptr;
      }
      {
        std::lock_guard lock {touchRepeatState->mutex};
        touchRepeatState->enabled = false;
        ++touchRepeatState->generation;
        if (touchRepeatState->task) task_pool.cancel(touchRepeatState->task);
        touchRepeatState->task = nullptr;
        touchRepeatState->owner = nullptr;
      }

      if (pen) {
        global->fnDestroySyntheticPointerDevice(pen);
      }
      if (touch) {
        global->fnDestroySyntheticPointerDevice(touch);
      }
    }

    input_raw_t *global {};
    HSYNTHETICPOINTERDEVICE pen {};
    POINTER_TYPE_INFO penInfo {};
    std::shared_ptr<pointer_repeat_state_t> penRepeatState {std::make_shared<pointer_repeat_state_t>()};

    HSYNTHETICPOINTERDEVICE touch {};
    POINTER_TYPE_INFO touchInfo[10] {};
    UINT32 activeTouchSlots {};
    std::shared_ptr<pointer_repeat_state_t> touchRepeatState {std::make_shared<pointer_repeat_state_t>()};
  };

  std::unique_ptr<client_input_t> allocate_client_input_context(input_t &input) {
    return std::make_unique<client_input_raw_t>(input);
  }

  void perform_touch_compaction(client_input_raw_t *raw) {
    UINT32 i;
    for (i = 0; i < ARRAYSIZE(raw->touchInfo); i++) {
      if (raw->touchInfo[i].touchInfo.pointerInfo.pointerFlags == POINTER_FLAG_NONE) {
        for (UINT32 j = i + 1; j < ARRAYSIZE(raw->touchInfo); j++) {
          if (raw->touchInfo[j].touchInfo.pointerInfo.pointerFlags != POINTER_FLAG_NONE) {
            std::swap(raw->touchInfo[i], raw->touchInfo[j]);
            break;
          }
        }
        if (raw->touchInfo[i].touchInfo.pointerInfo.pointerFlags == POINTER_FLAG_NONE) {
          break;
        }
      }
    }
    raw->activeTouchSlots = i;
  }

  POINTER_TYPE_INFO *pointer_by_id(client_input_raw_t *raw, uint32_t pointerId, uint8_t eventType) {
    perform_touch_compaction(raw);

    for (UINT32 i = 0; i < ARRAYSIZE(raw->touchInfo); i++) {
      if (raw->touchInfo[i].touchInfo.pointerInfo.pointerId == pointerId &&
          raw->touchInfo[i].touchInfo.pointerInfo.pointerFlags != POINTER_FLAG_NONE) {
        if (eventType == LI_TOUCH_EVENT_DOWN &&
            (raw->touchInfo[i].touchInfo.pointerInfo.pointerFlags & POINTER_FLAG_INCONTACT)) {
          BOOST_LOG(warning) << "Pointer "sv << pointerId << " already down. Did the client drop an up/cancel event?"sv;
        }
        return &raw->touchInfo[i];
      }
    }

    if (eventType != LI_TOUCH_EVENT_HOVER && eventType != LI_TOUCH_EVENT_DOWN) {
      BOOST_LOG(warning) << "Unexpected new pointer "sv << pointerId << " for event "sv << (uint32_t) eventType;
    }

    for (UINT32 i = 0; i < ARRAYSIZE(raw->touchInfo); i++) {
      if (raw->touchInfo[i].touchInfo.pointerInfo.pointerFlags == POINTER_FLAG_NONE) {
        raw->touchInfo[i].touchInfo.pointerInfo.pointerId = pointerId;
        raw->activeTouchSlots = i + 1;
        return &raw->touchInfo[i];
      }
    }
    return nullptr;
  }

  namespace {
    struct ScreenMonitorRect {
      LONG left;
      LONG top;
      LONG right;
      LONG bottom;
    };

    /// `touchPort.offset_x/y` in `display_base` already had `SM_X/YVIRTUALSCREEN` subtracted for
    /// `[0..65535]` `MOUSEEVENTF_VIRTUALDESK` normalization, whereas `InjectSyntheticPointerInput`
    /// requires signed virtual-desktop screen pixels (`[-1920..+1919]`)! Add `SM_X/YVIRTUALSCREEN` back!
    ScreenMonitorRect resolve_virtual_screen_monitor_rect(const touch_port_t &touchPort) noexcept {
      const LONG vx = static_cast<LONG>(GetSystemMetrics(SM_XVIRTUALSCREEN));
      const LONG vy = static_cast<LONG>(GetSystemMetrics(SM_YVIRTUALSCREEN));
      const LONG left = vx + static_cast<LONG>(touchPort.offset_x);
      const LONG top = vy + static_cast<LONG>(touchPort.offset_y);
      const LONG w = static_cast<LONG>((std::max)(1, touchPort.width));
      const LONG h = static_cast<LONG>((std::max)(1, touchPort.height));
      return ScreenMonitorRect {left, top, left + w, top + h};
    }

    POINT map_normalized_pointer_pixel(const touch_port_t &touchPort, float x, float y) noexcept {
      const auto rect = resolve_virtual_screen_monitor_rect(touchPort);
      const float clamped_x = std::clamp(std::isfinite(x) ? x : 0.0f, 0.0f, 1.0f);
      const float clamped_y = std::clamp(std::isfinite(y) ? y : 0.0f, 0.0f, 1.0f);
      const LONG w = rect.right - rect.left;
      const LONG h = rect.bottom - rect.top;
      const LONG px = std::clamp<LONG>(
        rect.left + static_cast<LONG>(std::lround(clamped_x * static_cast<float>((std::max<LONG>)(0, w - 1)))),
        rect.left,
        rect.right - 1
      );
      const LONG py = std::clamp<LONG>(
        rect.top + static_cast<LONG>(std::lround(clamped_y * static_cast<float>((std::max<LONG>)(0, h - 1)))),
        rect.top,
        rect.bottom - 1
      );
      return POINT {px, py};
    }

    /// Clear ONLY true one-shot edge flags (`DOWN | UP | CANCELED`), and set `POINTER_FLAG_UPDATE`
    /// on any pointer that remains `INRANGE | INCONTACT` so `repeat_touch` / `repeat_pen` is valid!
    void transition_pointer_flags_post_inject(POINTER_INFO &pi) noexcept {
      constexpr POINTER_FLAGS kOneShotFlags =
        POINTER_FLAG_DOWN | POINTER_FLAG_UP | POINTER_FLAG_CANCELED;
      pi.pointerFlags &= ~kOneShotFlags;
      if ((pi.pointerFlags & (POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT)) != 0) {
        pi.pointerFlags |= POINTER_FLAG_UPDATE;
      } else {
        pi.pointerFlags = POINTER_FLAG_NONE;
      }
    }
  }  // namespace

  void populate_common_pointer_info(
    POINTER_INFO &pointerInfo,
    const touch_port_t &touchPort,
    uint8_t eventType,
    float x,
    float y
  ) {
    // Clear previous frame's transition flags before setting this event's transition flag:
    pointerInfo.pointerFlags &= ~(POINTER_FLAG_DOWN | POINTER_FLAG_UP | POINTER_FLAG_CANCELED | POINTER_FLAG_UPDATE);

    switch (eventType) {
      case LI_TOUCH_EVENT_HOVER:
        pointerInfo.pointerFlags &= ~POINTER_FLAG_INCONTACT;
        pointerInfo.pointerFlags |= POINTER_FLAG_INRANGE | POINTER_FLAG_UPDATE;
        pointerInfo.ptPixelLocation = map_normalized_pointer_pixel(touchPort, x, y);
        break;
      case LI_TOUCH_EVENT_DOWN:
        pointerInfo.pointerFlags |= POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT | POINTER_FLAG_DOWN;
        pointerInfo.ptPixelLocation = map_normalized_pointer_pixel(touchPort, x, y);
        break;
      case LI_TOUCH_EVENT_UP:
        pointerInfo.pointerFlags &= ~(POINTER_FLAG_INCONTACT | POINTER_FLAG_INRANGE);
        pointerInfo.pointerFlags |= POINTER_FLAG_UP;
        break;
      case LI_TOUCH_EVENT_MOVE:
        pointerInfo.pointerFlags |= POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT | POINTER_FLAG_UPDATE;
        pointerInfo.ptPixelLocation = map_normalized_pointer_pixel(touchPort, x, y);
        break;
      case LI_TOUCH_EVENT_CANCEL:
      case LI_TOUCH_EVENT_CANCEL_ALL:
        if (pointerInfo.pointerFlags & POINTER_FLAG_INCONTACT) {
          pointerInfo.pointerFlags &= ~(POINTER_FLAG_INCONTACT | POINTER_FLAG_INRANGE);
          pointerInfo.pointerFlags |= POINTER_FLAG_UP | POINTER_FLAG_CANCELED;
        } else {
          // Pure hover (never `INCONTACT`): `win32k` rejects `POINTER_FLAG_UPDATE | POINTER_FLAG_CANCELED`
          // with `ERROR_INVALID_PARAMETER`! Emit a clean hover-leave (`POINTER_FLAG_UPDATE` clearing `INRANGE`).
          const bool was_in_range = (pointerInfo.pointerFlags & POINTER_FLAG_INRANGE) != 0;
          pointerInfo.pointerFlags &= ~(POINTER_FLAG_INCONTACT | POINTER_FLAG_INRANGE);
          if (was_in_range) {
            pointerInfo.pointerFlags |= POINTER_FLAG_UPDATE;
          }
        }
        break;
      case LI_TOUCH_EVENT_HOVER_LEAVE:
        pointerInfo.pointerFlags &= ~(POINTER_FLAG_INCONTACT | POINTER_FLAG_INRANGE);
        pointerInfo.pointerFlags |= POINTER_FLAG_UPDATE;
        break;
      case LI_TOUCH_EVENT_BUTTON_ONLY:
        if (pointerInfo.pointerFlags != POINTER_FLAG_NONE) {
          pointerInfo.pointerFlags |= POINTER_FLAG_UPDATE;
        }
        break;
      default:
        BOOST_LOG(warning) << "Unknown touch event: "sv << (uint32_t) eventType;
        break;
    }
  }

  constexpr auto ISPI_REPEAT_INTERVAL = 50ms;

  void repeat_touch(std::shared_ptr<pointer_repeat_state_t> state, std::uint64_t generation);
  void repeat_pen(std::shared_ptr<pointer_repeat_state_t> state, std::uint64_t generation);

  void schedule_touch_repeat_locked(const std::shared_ptr<pointer_repeat_state_t> &state, const std::uint64_t generation) {
    state->enabled = true;
    state->task = task_pool.pushDelayed(repeat_touch, ISPI_REPEAT_INTERVAL, state, generation).task_id;
  }

  void schedule_touch_repeat(client_input_raw_t *raw) {
    auto state = raw->touchRepeatState;
    std::lock_guard lock {state->mutex};
    if (state->owner) schedule_touch_repeat_locked(state, state->generation);
  }

  void stop_touch_repeat(client_input_raw_t *raw) {
    auto state = raw->touchRepeatState;
    std::lock_guard lock {state->mutex};
    state->enabled = false;
    ++state->generation;
    if (state->task) task_pool.cancel(state->task);
    state->task = nullptr;
  }

  void schedule_pen_repeat_locked(const std::shared_ptr<pointer_repeat_state_t> &state, const std::uint64_t generation) {
    state->enabled = true;
    state->task = task_pool.pushDelayed(repeat_pen, ISPI_REPEAT_INTERVAL, state, generation).task_id;
  }

  void schedule_pen_repeat(client_input_raw_t *raw) {
    auto state = raw->penRepeatState;
    std::lock_guard lock {state->mutex};
    if (state->owner) schedule_pen_repeat_locked(state, state->generation);
  }

  void stop_pen_repeat(client_input_raw_t *raw) {
    auto state = raw->penRepeatState;
    std::lock_guard lock {state->mutex};
    state->enabled = false;
    ++state->generation;
    if (state->task) task_pool.cancel(state->task);
    state->task = nullptr;
  }

  void repeat_touch(std::shared_ptr<pointer_repeat_state_t> state, const std::uint64_t generation) {
    std::lock_guard lock {state->mutex};
    auto raw = state->owner;
    if (!raw || !state->enabled || generation != state->generation || raw->activeTouchSlots == 0) return;
    if (!inject_synthetic_pointer_input(raw->global, raw->touch, raw->touchInfo, raw->activeTouchSlots)) {
      auto err = GetLastError();
      BOOST_LOG(warning) << "Failed to refresh virtual touch input: "sv << err;
    }
    schedule_touch_repeat_locked(state, generation);
  }

  void repeat_pen(std::shared_ptr<pointer_repeat_state_t> state, const std::uint64_t generation) {
    std::lock_guard lock {state->mutex};
    auto raw = state->owner;
    if (!raw || !state->enabled || generation != state->generation) return;
    if (raw->penInfo.penInfo.pointerInfo.pointerFlags == POINTER_FLAG_NONE) return;
    if (!inject_synthetic_pointer_input(raw->global, raw->pen, &raw->penInfo, 1)) {
      auto err = GetLastError();
      BOOST_LOG(warning) << "Failed to refresh virtual pen input: "sv << err;
    }
    schedule_pen_repeat_locked(state, generation);
  }

  void cancel_all_active_touches(client_input_raw_t *raw) {
    perform_touch_compaction(raw);
    if (raw->activeTouchSlots > 0) {
      for (UINT32 i = 0; i < raw->activeTouchSlots; i++) {
        populate_common_pointer_info(raw->touchInfo[i].touchInfo.pointerInfo, {}, LI_TOUCH_EVENT_CANCEL_ALL, 0.0f, 0.0f);
        raw->touchInfo[i].touchInfo.touchMask = TOUCH_MASK_NONE;
      }
      if (!inject_synthetic_pointer_input(raw->global, raw->touch, raw->touchInfo, raw->activeTouchSlots)) {
        auto err = GetLastError();
        BOOST_LOG(warning) << "Failed to cancel all virtual touch input: "sv << err;
      }
    }
    std::memset(raw->touchInfo, 0, sizeof(raw->touchInfo));
    raw->activeTouchSlots = 0;
  }

  void touch_update(client_input_t *input, const touch_port_t &touch_port, const touch_input_t &touch) {
    auto raw = static_cast<client_input_raw_t *>(input);

    if (!raw->global->fnCreateSyntheticPointerDevice ||
        !raw->global->fnInjectSyntheticPointerInput ||
        !raw->global->fnDestroySyntheticPointerDevice) {
      BOOST_LOG(warning) << "Touch input requires Windows 10 1809 or later"sv;
      return;
    }

    if (!raw->touch) {
      if (touch.eventType != LI_TOUCH_EVENT_CANCEL_ALL) {
        BOOST_LOG(info) << "Creating virtual touch input device"sv;
        raw->touch = raw->global->fnCreateSyntheticPointerDevice(PT_TOUCH, ARRAYSIZE(raw->touchInfo), POINTER_FEEDBACK_DEFAULT);
        if (!raw->touch) {
          auto err = GetLastError();
          BOOST_LOG(warning) << "Failed to create virtual touch device: "sv << err;
          return;
        }
      } else {
        return;
      }
    }

    stop_touch_repeat(raw);

    if (touch.eventType == LI_TOUCH_EVENT_CANCEL_ALL) {
      cancel_all_active_touches(raw);
      return;
    }

    auto pointer = pointer_by_id(raw, touch.pointerId, touch.eventType);
    if (!pointer) {
      BOOST_LOG(error) << "No unused pointer entries! Cancelling all active touches!"sv;
      cancel_all_active_touches(raw);
      pointer = pointer_by_id(raw, touch.pointerId, touch.eventType);
    }

    pointer->type = PT_TOUCH;
    auto &touchInfo = pointer->touchInfo;
    touchInfo.pointerInfo.pointerType = PT_TOUCH;

    populate_common_pointer_info(touchInfo.pointerInfo, touch_port, touch.eventType, touch.x, touch.y);
    touchInfo.touchMask = TOUCH_MASK_NONE;

    if (touchInfo.pointerInfo.pointerFlags & POINTER_FLAG_INCONTACT) {
      if (touch.pressureOrDistance != 0.0f) {
        touchInfo.touchMask |= TOUCH_MASK_PRESSURE;
        touchInfo.pressure = static_cast<UINT32>(std::clamp(touch.pressureOrDistance, 0.0f, 1.0f) * 1024.0f);
      } else {
        touchInfo.pressure = 512;
      }

      if (touch.contactAreaMajor != 0.0f && touch.contactAreaMinor != 0.0f) {
        const float rotationAngleDegs = touch.rotation == LI_ROT_UNKNOWN ? 45.0f : static_cast<float>(touch.rotation);
        const float majorAxisAngle = rotationAngleDegs * static_cast<float>(M_PI / 180.0);
        const float minorAxisAngle = majorAxisAngle + static_cast<float>(M_PI / 2.0);

        const float contactWidth = std::abs(std::cos(majorAxisAngle) * touch.contactAreaMajor) +
                                   std::abs(std::cos(minorAxisAngle) * touch.contactAreaMinor);
        const float contactHeight = std::abs(std::sin(majorAxisAngle) * touch.contactAreaMajor) +
                                    std::abs(std::sin(minorAxisAngle) * touch.contactAreaMinor);

        const auto mon_rect = resolve_virtual_screen_monitor_rect(touch_port);
        touchInfo.rcContact.left = std::max<LONG>(mon_rect.left, touchInfo.pointerInfo.ptPixelLocation.x - static_cast<LONG>(std::floor(contactWidth / 2.0f)));
        touchInfo.rcContact.right = std::min<LONG>(mon_rect.right, touchInfo.pointerInfo.ptPixelLocation.x + static_cast<LONG>(std::ceil(contactWidth / 2.0f)));
        touchInfo.rcContact.top = std::max<LONG>(mon_rect.top, touchInfo.pointerInfo.ptPixelLocation.y - static_cast<LONG>(std::floor(contactHeight / 2.0f)));
        touchInfo.rcContact.bottom = std::min<LONG>(mon_rect.bottom, touchInfo.pointerInfo.ptPixelLocation.y + static_cast<LONG>(std::ceil(contactHeight / 2.0f)));
        touchInfo.touchMask |= TOUCH_MASK_CONTACTAREA;
      }
    } else {
      touchInfo.pressure = 0;
      touchInfo.rcContact = {};
    }

    if (touch.rotation != LI_ROT_UNKNOWN) {
      touchInfo.touchMask |= TOUCH_MASK_ORIENTATION;
      touchInfo.orientation = touch.rotation;
    } else {
      touchInfo.orientation = 0;
    }

    if (!inject_synthetic_pointer_input(raw->global, raw->touch, raw->touchInfo, raw->activeTouchSlots)) {
      auto err = GetLastError();
      BOOST_LOG(warning) << "Failed to inject virtual touch input: "sv << err;
      transition_pointer_flags_post_inject(touchInfo.pointerInfo);
      perform_touch_compaction(raw);
      return;
    }

    // Transition active touches to `POINTER_FLAG_UPDATE` (never `0`!) and immediately compact any lifted touch!
    transition_pointer_flags_post_inject(touchInfo.pointerInfo);
    perform_touch_compaction(raw);

    if (raw->activeTouchSlots > 0) {
      schedule_touch_repeat(raw);
    }
  }

  void pen_update(client_input_t *input, const touch_port_t &touch_port, const pen_input_t &pen) {
    auto raw = static_cast<client_input_raw_t *>(input);

    if (!raw->global->fnCreateSyntheticPointerDevice ||
        !raw->global->fnInjectSyntheticPointerInput ||
        !raw->global->fnDestroySyntheticPointerDevice) {
      BOOST_LOG(warning) << "Pen input requires Windows 10 1809 or later"sv;
      return;
    }

    if (!raw->pen) {
      if (pen.eventType != LI_TOUCH_EVENT_CANCEL_ALL) {
        BOOST_LOG(info) << "Creating virtual pen input device"sv;
        raw->pen = raw->global->fnCreateSyntheticPointerDevice(PT_PEN, 1, POINTER_FEEDBACK_DEFAULT);
        if (!raw->pen) {
          auto err = GetLastError();
          BOOST_LOG(warning) << "Failed to create virtual pen device: "sv << err;
          return;
        }
      } else {
        return;
      }
    }

    stop_pen_repeat(raw);

    raw->penInfo.type = PT_PEN;
    auto &penInfo = raw->penInfo.penInfo;
    if ((pen.eventType == LI_TOUCH_EVENT_CANCEL_ALL || pen.eventType == LI_TOUCH_EVENT_CANCEL ||
         pen.eventType == LI_TOUCH_EVENT_HOVER_LEAVE) &&
        (penInfo.pointerInfo.pointerFlags & (POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT)) == 0) {
      penInfo.pointerInfo.pointerFlags = POINTER_FLAG_NONE;
      return;
    }
    penInfo.pointerInfo.pointerType = PT_PEN;
    penInfo.pointerInfo.pointerId = 0;

    populate_common_pointer_info(penInfo.pointerInfo, touch_port, pen.eventType, pen.x, pen.y);
    if (penInfo.pointerInfo.pointerFlags == POINTER_FLAG_NONE) {
      return;
    }

    if (pen.penButtons) {
      penInfo.penFlags |= PEN_FLAG_BARREL;
    } else {
      penInfo.penFlags &= ~PEN_FLAG_BARREL;
    }

    switch (pen.toolType) {
      default:
      case LI_TOOL_TYPE_PEN:
        penInfo.penFlags &= ~PEN_FLAG_ERASER;
        break;
      case LI_TOOL_TYPE_ERASER:
        penInfo.penFlags |= PEN_FLAG_ERASER;
        break;
      case LI_TOOL_TYPE_UNKNOWN:
        break;
    }

    penInfo.penMask = PEN_MASK_NONE;
    if ((penInfo.pointerInfo.pointerFlags & POINTER_FLAG_INCONTACT) && pen.pressureOrDistance != 0.0f) {
      penInfo.penMask |= PEN_MASK_PRESSURE;
      penInfo.pressure = static_cast<UINT32>(std::clamp(pen.pressureOrDistance, 0.0f, 1.0f) * 1024.0f);
    } else {
      penInfo.pressure = 0;
    }

    const bool allow_rotation =
      (!pen.has_cartesian_tilt && pen.rotation != LI_ROT_UNKNOWN) ||
      (pen.has_barrel_twist && pen.rotation != LI_ROT_UNKNOWN);
    if (allow_rotation) {
      penInfo.penMask |= PEN_MASK_ROTATION;
      penInfo.rotation = static_cast<UINT32>(pen.rotation % 360U);
    } else {
      penInfo.rotation = 0;
    }

    if (pen.has_cartesian_tilt) {
      penInfo.penMask |= PEN_MASK_TILT_X | PEN_MASK_TILT_Y;
      penInfo.tiltX = std::clamp<INT32>(static_cast<INT32>(pen.tilt_x_deg), -90, 90);
      penInfo.tiltY = std::clamp<INT32>(static_cast<INT32>(pen.tilt_y_deg), -90, 90);
    } else if (pen.tilt != LI_TILT_UNKNOWN && pen.rotation != LI_ROT_UNKNOWN) {
      const float rotationRads = static_cast<float>(pen.rotation) * static_cast<float>(M_PI / 180.0);
      const float tiltRads = static_cast<float>(pen.tilt) * static_cast<float>(M_PI / 180.0);
      const float r = std::sin(tiltRads);
      const float z = std::cos(tiltRads);

      penInfo.penMask |= PEN_MASK_TILT_X | PEN_MASK_TILT_Y;
      penInfo.tiltX = static_cast<INT32>(std::atan2(std::sin(-rotationRads) * r, z) * 180.0f / static_cast<float>(M_PI));
      penInfo.tiltY = static_cast<INT32>(std::atan2(std::cos(-rotationRads) * r, z) * 180.0f / static_cast<float>(M_PI));
    } else {
      penInfo.tiltX = 0;
      penInfo.tiltY = 0;
    }

    if (!inject_synthetic_pointer_input(raw->global, raw->pen, &raw->penInfo, 1)) {
      auto err = GetLastError();
      BOOST_LOG(warning) << "Failed to inject virtual pen input: "sv << err;
      transition_pointer_flags_post_inject(penInfo.pointerInfo);
      return;
    }

    transition_pointer_flags_post_inject(penInfo.pointerInfo);
    if (penInfo.pointerInfo.pointerFlags != POINTER_FLAG_NONE) {
      schedule_pen_repeat(raw);
    }
  }

}  // namespace platf
