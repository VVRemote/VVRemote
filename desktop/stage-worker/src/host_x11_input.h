#pragma once

#include "linux_utf8.h"

#include <algorithm>
#include <array>
#include <chrono>
#include <cstdlib>
#include <vector>
#include <X11/extensions/XTest.h>
#include <X11/keysym.h>
#include <X11/XKBlib.h>
#include <X11/Xlib.h>

namespace vibe::host_daemon {
  // Accessed under the bridge's repeat mutex. An UP uses the actual X
  // keycode accepted at DOWN, even if the keyboard layout changed later.
  class HostX11Input {
    Display *display_ = XOpenDisplay(nullptr);
    std::array<KeyCode, 512> held_ {};
    std::array<bool, 10> buttons_ {};
    int wheel_x_ = 0, wheel_y_ = 0;
    bool enabled_ = false;

    struct Keyboard {
      int first = 0, last = 0, stride = 0;
      KeySym *map = nullptr;
      XModifierKeymap *modifiers = nullptr;
      char down[32] {};

      explicit Keyboard(Display *display) {
        XDisplayKeycodes(display, &first, &last);
        if (first <= 0 || last < first || last > 255) {
          return;
        }
        modifiers = XGetModifierMapping(display);
        if (!modifiers || !XQueryKeymap(display, down)) {
          return;
        }
        map = XGetKeyboardMapping(display, KeyCode(first), last - first + 1, &stride);
      }

      ~Keyboard() {
        if (modifiers) {
          XFreeModifiermap(modifiers);
        }
        if (map) {
          XFree(map);
        }
      }

      bool available(int code) const {
        if (!map || code < first || code > last || (down[code / 8] & (1 << (code % 8)))) {
          return false;
        }
        for (int i = 0; i < 8 * modifiers->max_keypermod; ++i) {
          if (modifiers->modifiermap[i] == code) {
            return false;
          }
        }
        return true;
      }

      bool matches(int code, KeySym sym) const {
        if (!available(code) || stride < 1) {
          return false;
        }
        const auto *row = map + (code - first) * stride;
        return row[0] == sym && std::all_of(row, row + stride, [sym](KeySym v) {
                 return v == sym || v == NoSymbol;
               });
      }
    };

    // X11 keyboard events carry a keycode, not a Unicode scalar. Use only
    // completely empty non-modifier slots and give clients time to process
    // MappingNotify + KeyPress before returning those slots to NoSymbol.
    std::array<KeySym, 256> borrowed_ {};
    using Clock = std::chrono::steady_clock;
    Clock::time_point retire_ {};
    std::vector<uint32_t> pending_;
    Window focus_ = None;

    void discard_text() noexcept {
      std::fill(pending_.begin(), pending_.end(), 0);
      pending_.clear();
    }

    void restore_symbols() noexcept {
      if (retire_ == Clock::time_point {}) {
        return;
      }
      Keyboard current(display_);
      if (!current.map) {
        return;
      }
      KeySym empty[] {NoSymbol, NoSymbol};
      for (int code = 1; code < 256; ++code) {
        if (!borrowed_[code]) {
          continue;
        }
        // A change of layout during the commit takes precedence.
        if (current.matches(code, borrowed_[code])) {
          XChangeKeyboardMapping(display_, code, 2, empty, 1);
        }
        borrowed_[code] = NoSymbol;
      }
      XFlush(display_);
      retire_ = {};
    }

    static KeySym symbol(uint32_t c) noexcept {
      if (c == '\t') {
        return XK_Tab;
      }
      if (c == '\n' || c == '\r') {
        return XK_Return;
      }
      if (c < 0x20 || (c >= 0x7f && c < 0xa0)) {
        return NoSymbol;
      }
      return c < 0x100 ? KeySym(c) : KeySym(0x01000000u | c);
    }

    void refresh_layout() noexcept {
      XEvent event {};
      while (XCheckTypedEvent(display_, MappingNotify, &event)) {
        XRefreshKeyboardMapping(&event.xmapping);
      }
    }

  public:
    HostX11Input() {
      int event = 0, error = 0, major = 0, minor = 0;
      if (display_ && !XTestQueryExtension(display_, &event, &error, &major, &minor)) {
        XCloseDisplay(display_);
        display_ = nullptr;
      }
    }

    ~HostX11Input() {
      if (!display_) {
        return;
      }
      clear();
      XCloseDisplay(display_);
    }

    HostX11Input(const HostX11Input &) = delete;
    HostX11Input &operator=(const HostX11Input &) = delete;

    void enable(bool valid_viewport) noexcept {
      enabled_ = display_ && valid_viewport;
      if (!enabled_) {
        clear();
      }
    }

    void move(int x, int y, bool absolute) noexcept {
      if (!enabled_) {
        return;
      }
      if (absolute) {
        XTestFakeMotionEvent(display_, DefaultScreen(display_), x, y, CurrentTime);
      } else {
        XTestFakeRelativeMotionEvent(display_, x, y, CurrentTime);
      }
      XFlush(display_);
    }

    void button(int number, bool release) noexcept {
      if (!enabled_ || number < 1 || number > 5) {
        return;
      }
      const int button = number < 4 ? number : number + 4;
      if (buttons_[button] != release) {
        return;
      }
      if (!release && button <= 3) {
        Window root, child;
        int x, y, wx, wy;
        unsigned mask = 0;
        if (!XQueryPointer(display_, DefaultRootWindow(display_), &root, &child, &x, &y, &wx, &wy, &mask) ||
            (mask & (Button1Mask << (button - 1)))) {
          return;
        }
      }
      if (XTestFakeButtonEvent(display_, button, !release, CurrentTime)) {
        buttons_[button] = !release;
      }
      XFlush(display_);
    }

    void scroll(int delta, bool horizontal) noexcept {
      if (!enabled_) {
        return;
      }
      auto &wheel = horizontal ? wheel_x_ : wheel_y_;
      wheel += std::clamp(delta, -1920, 1920);
      const int button = horizontal ? (wheel > 0 ? 7 : 6) : (wheel > 0 ? 4 : 5);
      const int clicks = std::abs(wheel) / 120;
      wheel %= 120;
      for (int i = 0; i < clicks; ++i) {
        XTestFakeButtonEvent(display_, button, True, CurrentTime);
        XTestFakeButtonEvent(display_, button, False, CurrentTime);
      }
      if (clicks) {
        XFlush(display_);
      }
    }

    void key(uint16_t vk, KeySym sym, bool release) noexcept {
      if (!enabled_ || vk >= held_.size()) {
        return;
      }
      auto &held = held_[vk];
      if (release) {
        if (!held) {
          return;
        }
        const auto code = held;
        held = 0;
        // VK_SHIFT and VK_LSHIFT, for example, can share a physical key.
        if (std::find(held_.begin(), held_.end(), code) != held_.end()) {
          return;
        }
        if (!XTestFakeKeyEvent(display_, code, False, CurrentTime)) {
          held = code;
        }
      } else {
        if (!held) {
          if (!sym) {
            return;
          }
          refresh_layout();
          const auto code = XKeysymToKeycode(display_, sym);
          if (!code || borrowed_[code]) {
            return;
          }
          if (std::find(held_.begin(), held_.end(), code) != held_.end()) {
            held = code;
            return;
          }
          char keys[32] {};
          if (!XQueryKeymap(display_, keys) || (keys[code / 8] & (1 << (code % 8)))) {
            return;
          }
          if (!XTestFakeKeyEvent(display_, code, True, CurrentTime)) {
            return;
          }
          held = code;
        } else {
          XTestFakeKeyEvent(display_, held, True, CurrentTime);
        }
      }
      XFlush(display_);
    }

    bool held(uint16_t vk) const noexcept {
      return vk < held_.size() && held_[vk];
    }

    void release_keys() noexcept {
      if (!display_) {
        return;
      }
      std::array<bool, 256> released {};
      for (auto &code : held_) {
        if (!code) {
          continue;
        }
        if (released[code] || XTestFakeKeyEvent(display_, code, False, CurrentTime)) {
          released[code] = true;
          code = 0;
        }
      }
      XFlush(display_);
    }

    void clear() noexcept {
      if (!display_) {
        return;
      }
      discard_text();
      release_keys();
      for (unsigned b = 1; b < buttons_.size(); ++b) {
        if (buttons_[b] && XTestFakeButtonEvent(display_, b, False, CurrentTime)) {
          buttons_[b] = false;
        }
      }
      wheel_x_ = wheel_y_ = 0;
      restore_symbols();
      XFlush(display_);
    }

    void tick() noexcept {
      if (Clock::now() < retire_) {
        return;
      }
      restore_symbols();
      if (!pending_.empty()) {
        emit_text_batch();
      }
    }

    void text(std::string_view utf8) noexcept {
      if (!enabled_ || utf8.empty() || utf8.size() > 4096) {
        return;
      }
      Window target = None;
      int revert = 0;
      if (!XGetInputFocus(display_, &target, &revert) || target == None) {
        return;
      }
      if (target != focus_) {
        discard_text();
      }
      focus_ = target;
      // Bound pending commits to one bridge pump (16 * 4096 input bytes).
      const auto before = pending_.size();
      if (before + utf8.size() > 16 * 4096) {
        return;
      }
      try {
        pending_.reserve(before + utf8.size());
      } catch (...) {
        return;
      }
      bool after_cr = false;
      if (!linux_text::visit(utf8, [&](uint32_t c) {
            if (!(after_cr && c == '\n')) {
              pending_.push_back(uint32_t(symbol(c)));
            }
            after_cr = c == '\r';
            return pending_.back() != NoSymbol;
          })) {
        pending_.resize(before);
        return;
      }
      if (before == 0) {
        release_keys();
        emit_text_batch();
      }
    }

  private:
    // Never sleep in the transport callback. If all spare codes are in use,
    // the next held-input tick continues this commit for the same window.
    void emit_text_batch() noexcept {
      refresh_layout();
      Keyboard keys(display_);
      XkbStateRec state {};
      Window target = None;
      int revert = 0;
      if (!keys.map || XkbGetState(display_, XkbUseCoreKbd, &state) != Success ||
          (state.mods & (ControlMask | Mod1Mask | Mod4Mask)) ||
          !XGetInputFocus(display_, &target, &revert) || target != focus_) {
        discard_text();
        return;
      }
      for (int c = keys.first; c <= keys.last; ++c) {
        if (borrowed_[c] && !keys.matches(c, borrowed_[c])) {
          borrowed_[c] = NoSymbol;
        }
      }
      int spare = keys.last;
      std::size_t at = 0;
      for (; at < pending_.size() && at < 128; ++at) {
        const KeySym sym = pending_[at];
        KeyCode code = XKeysymToKeycode(display_, sym);
        KeySym resolved = NoSymbol;
        unsigned ignored = 0;
        if (!keys.available(code) || !XkbLookupKeySym(display_, code, XkbBuildCoreState(state.mods, state.group), &ignored, &resolved) || resolved != sym) {
          auto it = std::find(borrowed_.begin(), borrowed_.end(), sym);
          if (it != borrowed_.end()) {
            code = KeyCode(it - borrowed_.begin());
          } else {
            while (spare >= keys.first && (borrowed_[spare] || !keys.matches(spare, NoSymbol))) {
              --spare;
            }
            if (spare < keys.first) {
              break;
            }
            code = KeyCode(spare--);
            KeySym row[] {sym, sym};
            XChangeKeyboardMapping(display_, code, 2, row, 1);
            borrowed_[code] = sym;
          }
        }
        if (borrowed_[code]) {
          retire_ = Clock::now() + std::chrono::milliseconds(120);
        }
        XTestFakeKeyEvent(display_, code, True, CurrentTime);
        XTestFakeKeyEvent(display_, code, False, CurrentTime);
      }
      XFlush(display_);
      if (at == pending_.size() || (at == 0 && retire_ == Clock::time_point {})) {
        discard_text();
      } else {
        pending_.erase(pending_.begin(), pending_.begin() + at);
        if (retire_ != Clock::time_point {}) {
          retire_ = Clock::now() + std::chrono::milliseconds(16);
        }
      }
    }
  };
}  // namespace vibe::host_daemon
