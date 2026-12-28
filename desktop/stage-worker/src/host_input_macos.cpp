#include "host_input_macos.h"

#include <CoreGraphics/CoreGraphics.h>
#include <IOKit/hidsystem/IOLLEvent.h>
#include <dispatch/dispatch.h>
#include <mutex>

namespace vibe::host_daemon::mac {
  namespace {
    using Clock = std::chrono::steady_clock;
    using namespace std::chrono_literals;

    // Keep both side-specific and generic flags, including when the user
    // holds both Shift keys and releases just one of them.
    struct Modifier {
      int key;
      CGEventFlags generic, device;
    };

    constexpr Modifier modifiers[] = {
      {56, kCGEventFlagMaskShift, NX_DEVICELSHIFTKEYMASK},
      {60, kCGEventFlagMaskShift, NX_DEVICERSHIFTKEYMASK},
      {59, kCGEventFlagMaskControl, NX_DEVICELCTLKEYMASK},
      {62, kCGEventFlagMaskControl, NX_DEVICERCTLKEYMASK},
      {58, kCGEventFlagMaskAlternate, NX_DEVICELALTKEYMASK},
      {61, kCGEventFlagMaskAlternate, NX_DEVICERALTKEYMASK},
      {55, kCGEventFlagMaskCommand, NX_DEVICELCMDKEYMASK},
      {54, kCGEventFlagMaskCommand, NX_DEVICERCMDKEYMASK},
    };

    struct Click {
      bool down = false;
      unsigned count = 0;
      CGPoint at {};
      Clock::time_point when {};
    };

    constexpr CGEventFlags kPreservedIntrinsicEventFlags =
      kCGEventFlagMaskSecondaryFn | kCGEventFlagMaskNumericPad |
      kCGEventFlagMaskHelp | kCGEventFlagMaskNonCoalesced;

    void post(CGEventRef event, CGEventFlags flags) noexcept {
      const CGEventFlags intrinsic = CGEventGetFlags(event) & kPreservedIntrinsicEventFlags;
      CGEventSetFlags(event, intrinsic | flags);
      CGEventPost(kCGHIDEventTap, event);
      CFRelease(event);
    }
  }  // namespace

  struct Input::Impl {
    std::mutex mutex;
    CGEventSourceRef source = nullptr;
    CGEventFlags flags = 0;
    std::array<bool, 128> keys {};
    std::array<Click, 5> clicks {};
    CGPoint pointer {};
    Wheel wheel_x, wheel_y;
    int pixels_per_detent = 50;
    Clock::time_point last_move {}, check_access {};
    bool paused = false, granted = false, requested = false;

    ~Impl() {
      if (source) {
        CFRelease(source);
      }
    }

    bool ready() noexcept {
      if (paused) {
        return false;
      }
      const auto now = Clock::now();
      if (now >= check_access) {
        granted = CGPreflightPostEventAccess();
        check_access = now + (granted ? 2s : 500ms);
        if (!granted) {
          // Never request Accessibility on launch, discovery or pairing.
          // No input is queued for playback after permission is granted.
          if (!requested) {
            requested = true;
            dispatch_async_f(dispatch_get_main_queue(), nullptr, [](void *) {
              (void) CGRequestPostEventAccess();
            });
          }
          keys = {};
          clicks = {};
          flags = 0;
        }
      }
      if (!granted) {
        return false;
      }
      if (!source) {
        source = CGEventSourceCreate(kCGEventSourceStatePrivate);
        if (!source) {
          return false;
        }
        CGEventSourceSetLocalEventsSuppressionInterval(source, 0);
        const double pixels = CGEventSourceGetPixelsPerLine(source);
        if (pixels >= 1 && pixels <= 100) {
          pixels_per_detent = int(std::lround(5 * pixels));
        }
        flags = CGEventSourceFlagsState(kCGEventSourceStateHIDSystemState) & kCGEventFlagMaskAlphaShift;
      }
      return true;
    }

    bool locate(Clock::time_point now) noexcept {
      // A press can be received immediately after a move, while WindowServer
      // is still processing the posted move. Preserve the target of that tap.
      if (now - last_move < 24ms) {
        return true;
      }
      auto event = CGEventCreate(nullptr);
      if (!event) {
        return false;
      }
      pointer = CGEventGetLocation(event);
      CFRelease(event);
      return true;
    }

    void button(int code, bool release) noexcept {
      auto &click = clicks[code];
      if (click.down == !release) {
        return;
      }
      const auto now = Clock::now();
      if (!locate(now) && !release) {
        return;
      }
      const auto button = static_cast<CGMouseButton>(code);
      const auto type = button == kCGMouseButtonLeft  ? (release ? kCGEventLeftMouseUp : kCGEventLeftMouseDown) :
                        button == kCGMouseButtonRight ? (release ? kCGEventRightMouseUp : kCGEventRightMouseDown) :
                                                        (release ? kCGEventOtherMouseUp : kCGEventOtherMouseDown);
      auto event = CGEventCreateMouseEvent(source, type, pointer, button);
      if (!event) {
        return;
      }
      if (!release) {
        const bool near = std::abs(pointer.x - click.at.x) <= 4 && std::abs(pointer.y - click.at.y) <= 4;
        click.count = near && now - click.when < 500ms ? std::min(click.count + 1, 3U) : 1;
        click.at = pointer;
        click.when = now;
      }
      click.down = !release;
      CGEventSetIntegerValueField(event, kCGMouseEventClickState, click.count);
      CGEventSetIntegerValueField(event, kCGMouseEventButtonNumber, code);
      post(event, flags);
    }

    void key(int code, bool release, bool repeat) noexcept {
      if ((release || repeat) && !keys[code]) {
        return;
      }
      if (!release && !repeat && keys[code]) {
        return;
      }
      auto event = CGEventCreateKeyboardEvent(source, CGKeyCode(code), !release);
      if (!event) {
        return;
      }
      keys[code] = !release;
      bool is_modifier = code == 57;
      if (code == 57 && !release) {
        flags ^= kCGEventFlagMaskAlphaShift;
      }
      flags &= kCGEventFlagMaskAlphaShift;
      for (const auto &mod : modifiers) {
        is_modifier |= code == mod.key;
        if (keys[mod.key]) {
          flags |= mod.generic | mod.device;
        }
      }
      if (is_modifier) {
        CGEventSetType(event, kCGEventFlagsChanged);
      }
      if (repeat) {
        CGEventSetIntegerValueField(event, kCGKeyboardEventAutorepeat, 1);
      }
      post(event, flags);
    }

    void release_all() noexcept {
      if (source && granted) {
        for (int i = 0; i < int(clicks.size()); ++i) {
          if (clicks[i].down) {
            button(i, true);
          }
        }
        for (int i = 0; i < int(keys.size()); ++i) {
          if (keys[i]) {
            key(i, true, false);
          }
        }
      }
      flags &= kCGEventFlagMaskAlphaShift;
      clicks = {};
      keys = {};
      wheel_x = wheel_y = {};
      last_move = {};
    }
  };

  Input::Input():
      impl_(std::make_unique<Impl>()) {}

  Input::~Input() {
    release_all();
  }

  void Input::move(int x, int y, const StreamViewport *absolute) noexcept {
    auto &s = *impl_;
    std::lock_guard guard(s.mutex);
    if (!s.ready()) {
      return;
    }
    const auto now = Clock::now();
    const auto bounds = CGDisplayBounds(CGMainDisplayID());
    if (bounds.size.width < 2 || bounds.size.height < 2 || !s.locate(now)) {
      return;
    }
    auto target = s.pointer;
    if (absolute) {
      const auto &v = *absolute;
      if (v.content_w < 2 || v.content_h < 2 || v.width < 2 || v.height < 2) {
        return;
      }
      target.x = bounds.origin.x + to_points(v.pixel_x(x / 65535.f) - v.x, v.width, bounds.size.width);
      target.y = bounds.origin.y + to_points(v.pixel_y(y / 65535.f) - v.y, v.height, bounds.size.height);
    } else {
      target.x = std::clamp(target.x + x, bounds.origin.x, CGRectGetMaxX(bounds) - 1);
      target.y = std::clamp(target.y + y, bounds.origin.y, CGRectGetMaxY(bounds) - 1);
    }
    if (absolute && CGPointEqualToPoint(target, s.pointer)) {
      return;
    }
    CGMouseButton button = kCGMouseButtonLeft;
    CGEventType type = kCGEventMouseMoved;
    for (int i = 0; i < int(s.clicks.size()); ++i) {
      if (!s.clicks[i].down) {
        continue;
      }
      button = static_cast<CGMouseButton>(i);
      type = i == 0 ? kCGEventLeftMouseDragged : i == 1 ? kCGEventRightMouseDragged :
                                                          kCGEventOtherMouseDragged;
      break;
    }
    auto event = CGEventCreateMouseEvent(s.source, type, target, button);
    if (!event) {
      return;
    }
    CGEventSetIntegerValueField(event, kCGMouseEventDeltaX, absolute ? std::lround(target.x - s.pointer.x) : x);
    CGEventSetIntegerValueField(event, kCGMouseEventDeltaY, absolute ? std::lround(target.y - s.pointer.y) : y);
    post(event, s.flags);
    s.pointer = target;
    s.last_move = now;
  }

  void Input::button(int number, bool release) noexcept {
    const int code = mouse_button(number);
    if (code < 0) {
      return;
    }
    std::lock_guard guard(impl_->mutex);
    if (impl_->ready()) {
      impl_->button(code, release);
    }
  }

  void Input::scroll(int vertical, int horizontal) noexcept {
    auto &s = *impl_;
    std::lock_guard guard(s.mutex);
    if (!s.ready()) {
      return;
    }
    const auto y = s.wheel_y.pixels(vertical, s.pixels_per_detent);
    const auto x = -s.wheel_x.pixels(horizontal, s.pixels_per_detent);
    if (!x && !y) {
      return;
    }
    auto event = CGEventCreateScrollWheelEvent2(s.source, kCGScrollEventUnitPixel, 2, y, x, 0);
    if (!event) {
      return;
    }
    CGEventSetIntegerValueField(event, kCGScrollWheelEventIsContinuous, 1);
    post(event, s.flags);
  }

  void Input::key(uint16_t modcode, bool release, bool repeat) noexcept {
    const int code = key_code(modcode);
    if (code < 0) {
      return;
    }
    std::lock_guard guard(impl_->mutex);
    if (impl_->ready()) {
      impl_->key(code, release, repeat);
    }
  }

  void Input::text(std::string_view utf8) noexcept {
    if (utf8.empty() || utf8.find('\0') != std::string_view::npos) {
      return;
    }
    std::lock_guard guard(impl_->mutex);
    if (!impl_->ready()) {
      return;
    }
    auto text = CFStringCreateWithBytes(nullptr, reinterpret_cast<const UInt8 *>(utf8.data()), CFIndex(utf8.size()), kCFStringEncodingUTF8, false);
    if (!text) {
      return;
    }
    const auto length = CFStringGetLength(text);
    // A Quartz key event accepts at most 20 UTF-16 units. Keep surrogate
    // pairs intact, and avoid replacing the user's clipboard for IME commits.
    for (CFIndex offset = 0; offset < length;) {
      UniChar chunk[20] {};
      auto count = std::min<CFIndex>(20, length - offset);
      CFStringGetCharacters(text, CFRangeMake(offset, count), chunk);
      if (chunk[count - 1] >= 0xd800 && chunk[count - 1] <= 0xdbff) {
        --count;
      }
      if (!count) {
        break;
      }
      auto down = CGEventCreateKeyboardEvent(impl_->source, 0, true);
      auto up = CGEventCreateKeyboardEvent(impl_->source, 0, false);
      if (!down || !up) {
        if (down) {
          CFRelease(down);
        }
        if (up) {
          CFRelease(up);
        }
        break;
      }
      CGEventKeyboardSetUnicodeString(down, count, chunk);
      CGEventKeyboardSetUnicodeString(up, count, chunk);
      post(down, 0);
      post(up, 0);
      offset += count;
    }
    CFRelease(text);
  }

  void Input::pause(bool paused) noexcept {
    std::lock_guard guard(impl_->mutex);
    impl_->paused = paused;
    if (paused) {
      impl_->release_all();
    }
  }

  void Input::release_all() noexcept {
    std::lock_guard guard(impl_->mutex);
    impl_->release_all();
  }
}  // namespace vibe::host_daemon::mac
