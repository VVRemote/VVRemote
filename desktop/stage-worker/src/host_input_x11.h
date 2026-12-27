#pragma once

#include <array>
#include <cstdint>
#include <string_view>
#include <vector>

namespace vibe::host_daemon::x11_input {

  /// Strictly decodes UTF-8 bytes into Unicode scalar values.
  /// Normalizes CRLF (`\r\n`) into a single `\n`, ignores NUL bytes, and skips invalid/overlong/surrogate sequences.
  [[nodiscard]] inline std::vector<uint32_t> decode_utf8_codepoints(std::string_view utf8) {
    std::vector<uint32_t> out;
    out.reserve(utf8.size());
    const std::size_t n = utf8.size();
    for (std::size_t i = 0; i < n;) {
      const auto b0 = static_cast<uint8_t>(utf8[i]);
      if (b0 < 0x80U) {
        if (b0 == '\r' && i + 1U < n && utf8[i + 1U] == '\n') {
          ++i;
          continue;
        }
        if (b0 != 0U) {
          out.push_back(b0);
        }
        ++i;
      } else if ((b0 & 0xE0U) == 0xC0U) {
        if (i + 1U < n) {
          const auto b1 = static_cast<uint8_t>(utf8[i + 1U]);
          if ((b1 & 0xC0U) == 0x80U) {
            const uint32_t cp = ((uint32_t(b0 & 0x1FU) << 6U) | uint32_t(b1 & 0x3FU));
            if (cp >= 0x80U) {
              out.push_back(cp);
              i += 2U;
              continue;
            }
          }
        }
        ++i;
      } else if ((b0 & 0xF0U) == 0xE0U) {
        if (i + 2U < n) {
          const auto b1 = static_cast<uint8_t>(utf8[i + 1U]);
          const auto b2 = static_cast<uint8_t>(utf8[i + 2U]);
          if ((b1 & 0xC0U) == 0x80U && (b2 & 0xC0U) == 0x80U) {
            const uint32_t cp = (uint32_t(b0 & 0x0FU) << 12U) |
                                (uint32_t(b1 & 0x3FU) << 6U) |
                                uint32_t(b2 & 0x3FU);
            if (cp >= 0x800U && (cp < 0xD800U || cp > 0xDFFFU)) {
              out.push_back(cp);
              i += 3U;
              continue;
            }
          }
        }
        ++i;
      } else if ((b0 & 0xF8U) == 0xF0U) {
        if (i + 3U < n) {
          const auto b1 = static_cast<uint8_t>(utf8[i + 1U]);
          const auto b2 = static_cast<uint8_t>(utf8[i + 2U]);
          const auto b3 = static_cast<uint8_t>(utf8[i + 3U]);
          if ((b1 & 0xC0U) == 0x80U && (b2 & 0xC0U) == 0x80U && (b3 & 0xC0U) == 0x80U) {
            const uint32_t cp = (uint32_t(b0 & 0x07U) << 18U) |
                                (uint32_t(b1 & 0x3FU) << 12U) |
                                (uint32_t(b2 & 0x3FU) << 6U) |
                                uint32_t(b3 & 0x3FU);
            if (cp >= 0x10000U && cp <= 0x10FFFFU) {
              out.push_back(cp);
              i += 4U;
              continue;
            }
          }
        }
        ++i;
      } else {
        ++i;
      }
    }
    return out;
  }

  /// Maps a Unicode scalar value to its X11 KeySym value (`0` = `NoSymbol` for unsupported control chars).
  [[nodiscard]] constexpr uint32_t unicode_to_x11_keysym(uint32_t cp) noexcept {
    if (cp == 0x0AU || cp == 0x0DU) return 0xFF0DU;  // XK_Return
    if (cp == 0x09U) return 0xFF09U;                 // XK_Tab
    if (cp >= 0x20U && cp <= 0x7EU) return cp;       // Standard ASCII
    if (cp >= 0xA0U && cp <= 0xFFU) return cp;       // Standard Latin-1
    if (cp >= 0x100U && cp <= 0x10FFFFU && (cp < 0xD800U || cp > 0xDFFFU)) {
      return 0x01000000U | cp;                       // X11 Unicode KeySym
    }
    return 0U;                                       // NoSymbol
  }

  /// Maps VSP mouse button index (1..5) to X11 button number, or 0 if out of range.
  [[nodiscard]] constexpr unsigned int map_mouse_button(int button_number) noexcept {
    switch (button_number) {
      case 1: return 1U;
      case 2: return 2U;
      case 3: return 3U;
      case 4: return 8U;
      case 5: return 9U;
      default: return 0U;
    }
  }

#if !defined(_WIN32) && defined(VIBE_HAS_X11)
  inline void inject_unicode_utf8_x11(
      Display *dpy,
      std::string_view utf8_text,
      const std::array<bool, 256> &held_x11_keys) noexcept {
    const auto codepoints = decode_utf8_codepoints(utf8_text);
    if (!dpy || codepoints.empty()) return;
    int min_kc = 0, max_kc = 0;
    XDisplayKeycodes(dpy, &min_kc, &max_kc);
    if (min_kc <= 0 || max_kc < min_kc) return;
    const int kc_count = max_kc - min_kc + 1;
    int syms_per_kc = 0;
    KeySym *keymap = XGetKeyboardMapping(dpy, static_cast<KeyCode>(min_kc), kc_count, &syms_per_kc);
    if (!keymap || syms_per_kc <= 0) {
      if (keymap) XFree(keymap);
      return;
    }

    const auto find_mapped = [&](KeySym ks, KeyCode &out_kc, bool &need_shift) -> bool {
      for (int i = 0; i < kc_count; ++i) {
        if (keymap[i * syms_per_kc] == ks) {
          out_kc = static_cast<KeyCode>(min_kc + i);
          need_shift = false;
          return true;
        }
      }
      for (int i = 0; i < kc_count; ++i) {
        const KeySym col0 = keymap[i * syms_per_kc];
        const KeySym col1 = (syms_per_kc > 1) ? keymap[i * syms_per_kc + 1] : NoSymbol;
        if (col1 == ks) {
          out_kc = static_cast<KeyCode>(min_kc + i);
          need_shift = true;
          return true;
        }
        if (col0 != NoSymbol && col1 == NoSymbol) {
          KeySym lower = NoSymbol, upper = NoSymbol;
          XConvertCase(col0, &lower, &upper);
          if (upper == ks && upper != lower) {
            out_kc = static_cast<KeyCode>(min_kc + i);
            need_shift = true;
            return true;
          }
        }
      }
      return false;
    };

    KeyCode shift_kc = XKeysymToKeycode(dpy, XK_Shift_L);
    if (shift_kc == 0) shift_kc = XKeysymToKeycode(dpy, XK_Shift_R);

    std::vector<KeyCode> scratch_pool;
    for (int i = kc_count - 1; i >= 0; --i) {
      const auto candidate = static_cast<KeyCode>(min_kc + i);
      if (held_x11_keys[candidate]) continue;
      bool unused = true;
      for (int col = 0; col < syms_per_kc; ++col) {
        if (keymap[i * syms_per_kc + col] != NoSymbol) {
          unused = false;
          break;
        }
      }
      if (unused) {
        scratch_pool.push_back(candidate);
      }
    }
    if (scratch_pool.empty()) {
      scratch_pool.push_back(static_cast<KeyCode>(max_kc));
    }

    struct ScratchSlot {
      KeyCode kc = 0;
      KeySym ks = NoSymbol;
      std::vector<KeySym> saved;
    };
    std::vector<ScratchSlot> active_slots;
    std::vector<KeySym> temp_syms(static_cast<std::size_t>(syms_per_kc), NoSymbol);

    const auto restore_scratch_slots = [&]() {
      if (active_slots.empty()) return;
      XSync(dpy, False);
      // Allow the focused X11 client time to process MappingNotify + KeyPress before restoring.
      usleep(20000);
      for (const auto &slot : active_slots) {
        XChangeKeyboardMapping(
            dpy, slot.kc, syms_per_kc, const_cast<KeySym *>(slot.saved.data()), 1);
      }
      XSync(dpy, False);
      active_slots.clear();
    };

    for (const uint32_t cp : codepoints) {
      const KeySym ks = static_cast<KeySym>(unicode_to_x11_keysym(cp));
      if (ks == NoSymbol) continue;
      KeyCode kc = 0;
      bool need_shift = false;
      if (find_mapped(ks, kc, need_shift) && (!need_shift || shift_kc != 0)) {
        if (need_shift) {
          XTestFakeKeyEvent(dpy, shift_kc, True, CurrentTime);
        }
        XTestFakeKeyEvent(dpy, kc, True, CurrentTime);
        XTestFakeKeyEvent(dpy, kc, False, CurrentTime);
        if (need_shift) {
          XTestFakeKeyEvent(dpy, shift_kc, False, CurrentTime);
        }
        continue;
      }

      KeyCode bound_kc = 0;
      for (const auto &slot : active_slots) {
        if (slot.ks == ks) {
          bound_kc = slot.kc;
          break;
        }
      }
      if (bound_kc == 0) {
        if (active_slots.size() >= scratch_pool.size()) {
          restore_scratch_slots();
        }
        bound_kc = scratch_pool[active_slots.size()];
        ScratchSlot slot {};
        slot.kc = bound_kc;
        slot.ks = ks;
        slot.saved.resize(static_cast<std::size_t>(syms_per_kc), NoSymbol);
        const int off = (static_cast<int>(bound_kc) - min_kc) * syms_per_kc;
        for (int col = 0; col < syms_per_kc; ++col) {
          slot.saved[static_cast<std::size_t>(col)] = keymap[off + col];
        }
        temp_syms[0] = ks;
        XChangeKeyboardMapping(dpy, bound_kc, syms_per_kc, temp_syms.data(), 1);
        XSync(dpy, False);
        active_slots.push_back(std::move(slot));
      }
      XTestFakeKeyEvent(dpy, bound_kc, True, CurrentTime);
      XTestFakeKeyEvent(dpy, bound_kc, False, CurrentTime);
    }

    restore_scratch_slots();
    XFlush(dpy);
    XFree(keymap);
  }
#endif

}  // namespace vibe::host_daemon::x11_input
