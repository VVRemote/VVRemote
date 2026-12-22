/**
 * @file src/platform/windows/winlogon_client_input_tracker.h
 * @brief Client-side cross-desktop held-input tracker, wire-record packers & 64-bit pointer slot tracker (< 520 lines):
 *        - Dual 1024-bit `local_held_keys_` + `broker_held_keys_` and 5-button mouse masks!
 *        - Two-phase `try_local_or_peek_pending_releases` + `commit_broker_flushed_pending_releases` commit
 *          so `pending_local_release_*` is cleared ONLY after local `SendInput == 1` OR confirmed Broker
 *          injection on `winsta0\Default` (`resp.on_winlogon_desktop == 0`), never lost in portable mode!
 *        - Surrogate-pair-preserving `pack_wire_input_slice` & `pack_wire_pointer_chunk` wire encoders!
 */
#pragma once

#ifdef _WIN32

  #ifndef WIN32_LEAN_AND_MEAN
    #define WIN32_LEAN_AND_MEAN
  #endif
  #include <windows.h>

  #include <algorithm>
  #include <array>
  #include <atomic>
  #include <bitset>
  #include <cstdint>
  #include <mutex>

  #include "win32_input_builder.h"
  #include "winlogon_broker_protocol.h"

namespace platf::winlogon_broker {

  [[nodiscard]] constexpr bool is_pure_mouse_move_event(const INPUT *in) noexcept {
    constexpr DWORD kButtonsAndWheels =
      MOUSEEVENTF_LEFTDOWN | MOUSEEVENTF_LEFTUP | MOUSEEVENTF_RIGHTDOWN | MOUSEEVENTF_RIGHTUP |
      MOUSEEVENTF_MIDDLEDOWN | MOUSEEVENTF_MIDDLEUP | MOUSEEVENTF_XDOWN | MOUSEEVENTF_XUP |
      MOUSEEVENTF_WHEEL | MOUSEEVENTF_HWHEEL;
    return in != nullptr && in->type == INPUT_MOUSE &&
           (in->mi.dwFlags & MOUSEEVENTF_MOVE) != 0 &&
           (in->mi.dwFlags & kButtonsAndWheels) == 0;
  }

  [[nodiscard]] constexpr bool is_release_input_record(const INPUT &in) noexcept {
    if (in.type == INPUT_KEYBOARD) {
      return (in.ki.dwFlags & KEYEVENTF_KEYUP) != 0 && (in.ki.dwFlags & KEYEVENTF_UNICODE) == 0;
    }
    if (in.type == INPUT_MOUSE) {
      constexpr DWORD kDownOrWheel =
        MOUSEEVENTF_LEFTDOWN | MOUSEEVENTF_RIGHTDOWN | MOUSEEVENTF_MIDDLEDOWN |
        MOUSEEVENTF_XDOWN | MOUSEEVENTF_WHEEL | MOUSEEVENTF_HWHEEL;
      constexpr DWORD kAnyUp =
        MOUSEEVENTF_LEFTUP | MOUSEEVENTF_RIGHTUP | MOUSEEVENTF_MIDDLEUP | MOUSEEVENTF_XUP;
      return (in.mi.dwFlags & kAnyUp) != 0 && (in.mi.dwFlags & kDownOrWheel) == 0;
    }
    return false;
  }

  [[nodiscard]] constexpr bool is_surrogate_pair_start(
    const INPUT *inputs,
    uint32_t idx,
    uint32_t total
  ) noexcept {
    if (idx + 3 >= total) return false;
    const auto &a = inputs[idx];
    const auto &b = inputs[idx + 1];
    const auto &c = inputs[idx + 2];
    const auto &d = inputs[idx + 3];
    return a.type == INPUT_KEYBOARD && b.type == INPUT_KEYBOARD &&
           c.type == INPUT_KEYBOARD && d.type == INPUT_KEYBOARD &&
           (a.ki.dwFlags & KEYEVENTF_UNICODE) != 0 && (b.ki.dwFlags & KEYEVENTF_UNICODE) != 0 &&
           (c.ki.dwFlags & KEYEVENTF_UNICODE) != 0 && (d.ki.dwFlags & KEYEVENTF_UNICODE) != 0 &&
           win32_input::is_high_surrogate(a.ki.wScan) && win32_input::is_low_surrogate(c.ki.wScan);
  }

  [[nodiscard]] constexpr bool is_bmp_unicode_pair_start(
    const INPUT *inputs,
    uint32_t idx,
    uint32_t total
  ) noexcept {
    if (idx + 1 >= total) return false;
    const auto &a = inputs[idx];
    const auto &b = inputs[idx + 1];
    return a.type == INPUT_KEYBOARD && b.type == INPUT_KEYBOARD &&
           (a.ki.dwFlags & KEYEVENTF_UNICODE) != 0 && (a.ki.dwFlags & KEYEVENTF_KEYUP) == 0 &&
           (b.ki.dwFlags & KEYEVENTF_UNICODE) != 0 && (b.ki.dwFlags & KEYEVENTF_KEYUP) != 0 &&
           a.ki.wScan == b.ki.wScan &&
           !win32_input::is_high_surrogate(a.ki.wScan) && !win32_input::is_low_surrogate(a.ki.wScan);
  }

  /// Rewinds a partial local `SendInput` fallback index (`0 < sent < count`) to the enclosing
  /// 4-record UTF-16 surrogate pair or 2-record BMP `[Down, Up]` boundary so the UIPI broker
  /// never injects an orphaned `KEYEVENTF_UNICODE | KEYEVENTF_KEYUP` or lone low surrogate (`0xDC00..0xDFFF`).
  [[nodiscard]] constexpr uint32_t align_unicode_fallback_offset(
    const INPUT *inputs,
    uint32_t count,
    uint32_t sent
  ) noexcept {
    if (!inputs || sent == 0 || sent >= count) return sent;
    if (sent >= 3 && is_surrogate_pair_start(inputs, sent - 3, count)) return sent - 3;
    if (sent >= 2 && is_surrogate_pair_start(inputs, sent - 2, count)) return sent - 2;
    if (sent >= 1 && is_surrogate_pair_start(inputs, sent - 1, count)) return sent - 1;
    if (sent >= 1 && is_bmp_unicode_pair_start(inputs, sent - 1, count)) return sent - 1;
    return sent;
  }

  inline uint32_t pack_wire_input_slice(
    const INPUT *inputs,
    uint32_t count,
    uint32_t &inout_offset,
    std::array<WireInputRecord, kMaxInputBatchRecords> &dst_arr
  ) noexcept {
    uint32_t valid = 0;
    while (inout_offset < count && valid < kMaxInputBatchRecords) {
      if (is_surrogate_pair_start(inputs, inout_offset, count) && (valid + 4 > kMaxInputBatchRecords)) {
        break;
      }
      if (is_bmp_unicode_pair_start(inputs, inout_offset, count) && (valid + 2 > kMaxInputBatchRecords)) {
        break;
      }
      const INPUT &src = inputs[inout_offset];
      WireInputRecord &dst = dst_arr[valid];
      if (src.type == INPUT_MOUSE) {
        dst.kind = static_cast<uint8_t>(BrokerInputKind::Mouse);
        dst.dx = src.mi.dx;
        dst.dy = src.mi.dy;
        dst.mouseData = src.mi.mouseData;
        dst.dwFlags = src.mi.dwFlags;
        ++valid;
      } else if (src.type == INPUT_KEYBOARD) {
        dst.kind = static_cast<uint8_t>(BrokerInputKind::Keyboard);
        dst.wVk = src.ki.wVk;
        dst.wScan = src.ki.wScan;
        dst.dwFlags = src.ki.dwFlags;
        ++valid;
      }
      ++inout_offset;
    }
    return valid;
  }

  inline void pack_wire_pointer_chunk(
    const POINTER_TYPE_INFO *pointers,
    uint32_t offset,
    uint32_t chunk,
    std::array<WirePointerRecord, kMaxPointerBatchRecords> &dst_arr
  ) noexcept {
    for (uint32_t i = 0; i < chunk; ++i) {
      const POINTER_TYPE_INFO &src = pointers[offset + i];
      WirePointerRecord &dst = dst_arr[i];
      if (src.type == PT_PEN) {
        dst.pointer_kind = static_cast<uint8_t>(BrokerInputKind::PenPointer);
        dst.pointer_id = src.penInfo.pointerInfo.pointerId;
        dst.pointer_flags = src.penInfo.pointerInfo.pointerFlags;
        dst.pt_pixel_x = src.penInfo.pointerInfo.ptPixelLocation.x;
        dst.pt_pixel_y = src.penInfo.pointerInfo.ptPixelLocation.y;
        dst.pen_or_touch_flags = src.penInfo.penFlags;
        dst.pen_or_touch_mask = src.penInfo.penMask;
        dst.pressure = src.penInfo.pressure;
        dst.tilt_x = static_cast<int16_t>(src.penInfo.tiltX);
        dst.tilt_y = static_cast<int16_t>(src.penInfo.tiltY);
        dst.orientation = static_cast<uint16_t>(src.penInfo.rotation);
      } else {
        dst.pointer_kind = static_cast<uint8_t>(BrokerInputKind::TouchPointer);
        dst.pointer_id = src.touchInfo.pointerInfo.pointerId;
        dst.pointer_flags = src.touchInfo.pointerInfo.pointerFlags;
        dst.pt_pixel_x = src.touchInfo.pointerInfo.ptPixelLocation.x;
        dst.pt_pixel_y = src.touchInfo.pointerInfo.ptPixelLocation.y;
        dst.pen_or_touch_flags = src.touchInfo.touchFlags;
        dst.pen_or_touch_mask = src.touchInfo.touchMask;
        dst.pressure = src.touchInfo.pressure;
        dst.orientation = static_cast<uint16_t>(src.touchInfo.orientation);
        dst.rc_left = src.touchInfo.rcContact.left;
        dst.rc_top = src.touchInfo.rcContact.top;
        dst.rc_right = src.touchInfo.rcContact.right;
        dst.rc_bottom = src.touchInfo.rcContact.bottom;
        const int32_t rx = (src.touchInfo.rcContact.right - src.touchInfo.rcContact.left) / 2;
        dst.contact_radius_px = static_cast<uint16_t>((std::clamp)(rx, 1, 512));
      }
    }
  }

  [[nodiscard]] constexpr uint16_t km_key_slot_10bit(const KEYBDINPUT &ki) noexcept {
    const bool use_scan = ((ki.dwFlags & KEYEVENTF_SCANCODE) != 0 && ki.wScan != 0);
    const uint16_t code = use_scan ? static_cast<uint16_t>(ki.wScan & 0xFFU)
                                   : static_cast<uint16_t>(ki.wVk & 0xFFU);
    const uint16_t ext = ((ki.dwFlags & KEYEVENTF_EXTENDEDKEY) != 0) ? 0x0100U : 0U;
    const uint16_t sc_bit = use_scan ? 0x0200U : 0U;
    return static_cast<uint16_t>(sc_bit | ext | code);
  }

  [[nodiscard]] constexpr uint32_t mouse_down_bits(DWORD f, DWORD data) noexcept {
    uint32_t m = 0;
    if (f & MOUSEEVENTF_LEFTDOWN) m |= 0x01U;
    if (f & MOUSEEVENTF_RIGHTDOWN) m |= 0x02U;
    if (f & MOUSEEVENTF_MIDDLEDOWN) m |= 0x04U;
    if (f & MOUSEEVENTF_XDOWN) m |= ((data == XBUTTON2) ? 0x10U : 0x08U);
    return m;
  }

  [[nodiscard]] constexpr uint32_t mouse_up_bits(DWORD f, DWORD data) noexcept {
    uint32_t m = 0;
    if (f & MOUSEEVENTF_LEFTUP) m |= 0x01U;
    if (f & MOUSEEVENTF_RIGHTUP) m |= 0x02U;
    if (f & MOUSEEVENTF_MIDDLEUP) m |= 0x04U;
    if (f & MOUSEEVENTF_XUP) m |= ((data == XBUTTON2) ? 0x10U : 0x08U);
    return m;
  }

  [[nodiscard]] inline INPUT build_mouse_up_from_bit(uint32_t single_bit) noexcept {
    INPUT m {};
    m.type = INPUT_MOUSE;
    if (single_bit == 0x01U) m.mi.dwFlags = MOUSEEVENTF_LEFTUP;
    else if (single_bit == 0x02U) m.mi.dwFlags = MOUSEEVENTF_RIGHTUP;
    else if (single_bit == 0x04U) m.mi.dwFlags = MOUSEEVENTF_MIDDLEUP;
    else if (single_bit == 0x08U) { m.mi.dwFlags = MOUSEEVENTF_XUP; m.mi.mouseData = XBUTTON1; }
    else if (single_bit == 0x10U) { m.mi.dwFlags = MOUSEEVENTF_XUP; m.mi.mouseData = XBUTTON2; }
    return m;
  }

  [[nodiscard]] constexpr uint64_t make_pointer_type_id_key(DWORD pt_type, uint32_t pointer_id) noexcept {
    return (static_cast<uint64_t>(pt_type) << 32) | static_cast<uint64_t>(pointer_id);
  }

  /// Two-phase commit token tracking pending local releases exported for Broker injection on `winsta0\Default`.
  struct PendingLocalReleaseTxn {
    uint32_t exported_mouse_mask = 0;
    std::array<uint16_t, 64> exported_key_slots {};
    uint32_t exported_key_count = 0;

    [[nodiscard]] constexpr bool empty() const noexcept {
      return exported_mouse_mask == 0 && exported_key_count == 0;
    }
  };

  class ClientCrossDesktopInputTracker {
  public:
    [[nodiscard]] bool has_broker_held_km() const noexcept {
      return any_broker_held_km_.load(std::memory_order_acquire);
    }

    [[nodiscard]] bool has_broker_held_ptr() const noexcept {
      return any_broker_held_ptr_.load(std::memory_order_acquire);
    }

    [[nodiscard]] bool has_pending_local_releases() const noexcept {
      return any_pending_local_releases_.load(std::memory_order_acquire);
    }

    void clear_broker_held_locked() noexcept {
      broker_held_keys_.reset();
      broker_held_mouse_mask_ = 0;
      active_broker_pointer_count_ = 0;
      any_broker_held_km_.store(false, std::memory_order_release);
      any_broker_held_ptr_.store(false, std::memory_order_release);
    }

    void clear_local_state() noexcept {
      std::lock_guard<std::mutex> lk(local_mutex_);
      local_held_keys_.reset();
      pending_local_release_keys_.reset();
      local_held_mouse_mask_ = 0;
      pending_local_release_mouse_mask_ = 0;
      any_local_held_km_.store(false, std::memory_order_release);
      any_pending_local_releases_.store(false, std::memory_order_release);
    }

    void record_broker_injected_km_locked(const INPUT *inputs, uint32_t actual_count) noexcept {
      for (uint32_t i = 0; i < actual_count; ++i) {
        const INPUT &in = inputs[i];
        if (in.type == INPUT_KEYBOARD) {
          if ((in.ki.dwFlags & KEYEVENTF_UNICODE) != 0) continue;
          broker_held_keys_.set(km_key_slot_10bit(in.ki), (in.ki.dwFlags & KEYEVENTF_KEYUP) == 0);
        } else if (in.type == INPUT_MOUSE) {
          broker_held_mouse_mask_ |= mouse_down_bits(in.mi.dwFlags, in.mi.mouseData);
          broker_held_mouse_mask_ &= ~mouse_up_bits(in.mi.dwFlags, in.mi.mouseData);
        }
      }
      any_broker_held_km_.store(
        broker_held_mouse_mask_ != 0 || broker_held_keys_.any(),
        std::memory_order_release
      );
    }

    void clear_broker_held_for_release_inputs_locked(const INPUT *inputs, uint32_t count) noexcept {
      for (uint32_t i = 0; i < count; ++i) {
        const INPUT &in = inputs[i];
        if (in.type == INPUT_KEYBOARD) {
          if ((in.ki.dwFlags & KEYEVENTF_UNICODE) == 0 && (in.ki.dwFlags & KEYEVENTF_KEYUP) != 0) {
            broker_held_keys_.reset(km_key_slot_10bit(in.ki));
          }
        } else if (in.type == INPUT_MOUSE) {
          broker_held_mouse_mask_ &= ~mouse_up_bits(in.mi.dwFlags, in.mi.mouseData);
        }
      }
      any_broker_held_km_.store(
        broker_held_mouse_mask_ != 0 || broker_held_keys_.any(),
        std::memory_order_release
      );
    }

    void record_broker_injected_ptr_locked(
      const POINTER_TYPE_INFO *pointers,
      uint32_t actual_count
    ) noexcept {
      for (uint32_t i = 0; i < actual_count; ++i) {
        const auto &pi = (pointers[i].type == PT_PEN) ? pointers[i].penInfo.pointerInfo
                                                      : pointers[i].touchInfo.pointerInfo;
        const uint64_t key = make_pointer_type_id_key(pointers[i].type, pi.pointerId);
        const bool active = (pi.pointerFlags & (0x0002U | 0x0004U | 0x00010000U)) != 0 &&
                            (pi.pointerFlags & (0x00040000U | 0x00008000U)) == 0;
        uint32_t existing = active_broker_pointer_count_;
        for (uint32_t s = 0; s < active_broker_pointer_count_; ++s) {
          if (active_broker_pointer_keys_[s] == key) {
            existing = s;
            break;
          }
        }
        if (active) {
          if (existing == active_broker_pointer_count_ &&
              active_broker_pointer_count_ < active_broker_pointer_keys_.size()) {
            active_broker_pointer_keys_[active_broker_pointer_count_++] = key;
          }
        } else if (existing < active_broker_pointer_count_) {
          active_broker_pointer_keys_[existing] =
            active_broker_pointer_keys_[--active_broker_pointer_count_];
        }
      }
      any_broker_held_ptr_.store(active_broker_pointer_count_ > 0, std::memory_order_release);
    }

    void clear_broker_held_for_release_pointers_locked(
      const POINTER_TYPE_INFO *pointers,
      uint32_t count
    ) noexcept {
      for (uint32_t i = 0; i < count; ++i) {
        const auto &pi = (pointers[i].type == PT_PEN) ? pointers[i].penInfo.pointerInfo
                                                      : pointers[i].touchInfo.pointerInfo;
        const bool is_release =
          (pi.pointerFlags & (0x00040000U | 0x00008000U)) != 0 ||
          (pi.pointerFlags & (0x0002U | 0x0004U | 0x00010000U)) == 0;
        if (!is_release) continue;
        const uint64_t key = make_pointer_type_id_key(pointers[i].type, pi.pointerId);
        for (uint32_t s = 0; s < active_broker_pointer_count_; ++s) {
          if (active_broker_pointer_keys_[s] == key) {
            active_broker_pointer_keys_[s] =
              active_broker_pointer_keys_[--active_broker_pointer_count_];
            break;
          }
        }
      }
      any_broker_held_ptr_.store(active_broker_pointer_count_ > 0, std::memory_order_release);
    }

    void record_local_injected(const INPUT *inputs, uint32_t sent_count) noexcept {
      if (sent_count == 0) return;
      if (sent_count == 1 && is_pure_mouse_move_event(&inputs[0])) return;
      std::lock_guard<std::mutex> lk(local_mutex_);
      for (uint32_t i = 0; i < sent_count; ++i) {
        const INPUT &in = inputs[i];
        if (in.type == INPUT_KEYBOARD) {
          if ((in.ki.dwFlags & KEYEVENTF_UNICODE) != 0) continue;
          const uint16_t slot = km_key_slot_10bit(in.ki);
          if ((in.ki.dwFlags & KEYEVENTF_KEYUP) != 0) {
            local_held_keys_.reset(slot);
            pending_local_release_keys_.reset(slot);
          } else {
            local_held_keys_.set(slot);
            local_key_templates_[slot] = in.ki;
          }
        } else if (in.type == INPUT_MOUSE) {
          const uint32_t dn = mouse_down_bits(in.mi.dwFlags, in.mi.mouseData);
          const uint32_t up = mouse_up_bits(in.mi.dwFlags, in.mi.mouseData);
          local_held_mouse_mask_ |= dn;
          local_held_mouse_mask_ &= ~up;
          pending_local_release_mouse_mask_ &= ~up;
        }
      }
      sync_local_atomics_locked();
    }

    void reconcile_local_on_broker_dispatch(const INPUT *inputs, uint32_t count) noexcept {
      if (!any_local_held_km_.load(std::memory_order_acquire)) return;
      std::lock_guard<std::mutex> lk(local_mutex_);
      for (uint32_t i = 0; i < count; ++i) {
        const INPUT &in = inputs[i];
        if (in.type == INPUT_KEYBOARD && (in.ki.dwFlags & KEYEVENTF_UNICODE) == 0 &&
            (in.ki.dwFlags & KEYEVENTF_KEYUP) != 0) {
          const uint16_t slot = km_key_slot_10bit(in.ki);
          if (local_held_keys_.test(slot)) {
            local_held_keys_.reset(slot);
            INPUT rel = in;
            if (SendInput(1, &rel, sizeof(INPUT)) == 0) {
              pending_local_release_keys_.set(slot);
            }
          }
        } else if (in.type == INPUT_MOUSE) {
          const uint32_t matched = local_held_mouse_mask_ & mouse_up_bits(in.mi.dwFlags, in.mi.mouseData);
          if (matched != 0) {
            local_held_mouse_mask_ &= ~matched;
            for (uint32_t bit = 0; bit < 5; ++bit) {
              const uint32_t mask = 1U << bit;
              if ((matched & mask) != 0) {
                INPUT m = build_mouse_up_from_bit(mask);
                if (SendInput(1, &m, sizeof(INPUT)) == 0) {
                  pending_local_release_mouse_mask_ |= mask;
                }
              }
            }
          }
        }
      }
      sync_local_atomics_locked();
    }

    uint32_t try_local_or_peek_pending_releases(
      INPUT *out_broker_batch,
      uint32_t cap,
      PendingLocalReleaseTxn *out_txn
    ) noexcept {
      if (out_txn) *out_txn = {};
      if (!any_pending_local_releases_.load(std::memory_order_acquire)) return 0;
      std::lock_guard<std::mutex> lk(local_mutex_);
      uint32_t n = 0;
      for (uint32_t bit = 0; bit < 5; ++bit) {
        const uint32_t mask = 1U << bit;
        if ((pending_local_release_mouse_mask_ & mask) != 0) {
          INPUT m = build_mouse_up_from_bit(mask);
          if (SendInput(1, &m, sizeof(INPUT)) == 1) {
            pending_local_release_mouse_mask_ &= ~mask;
          } else if (out_broker_batch && out_txn && n < cap) {
            out_broker_batch[n++] = m;
            out_txn->exported_mouse_mask |= mask;
          }
        }
      }
      for (std::size_t slot = 0; slot < local_key_templates_.size(); ++slot) {
        if (pending_local_release_keys_.test(slot)) {
          INPUT rel {};
          rel.type = INPUT_KEYBOARD;
          rel.ki = local_key_templates_[slot];
          rel.ki.dwFlags |= KEYEVENTF_KEYUP;
          if (SendInput(1, &rel, sizeof(INPUT)) == 1) {
            pending_local_release_keys_.reset(slot);
          } else if (out_broker_batch && out_txn && n < cap &&
                     out_txn->exported_key_count < out_txn->exported_key_slots.size()) {
            out_broker_batch[n++] = rel;
            out_txn->exported_key_slots[out_txn->exported_key_count++] = static_cast<uint16_t>(slot);
          }
        }
      }
      sync_local_atomics_locked();
      return n;
    }

    void commit_broker_flushed_pending_releases(const PendingLocalReleaseTxn &txn) noexcept {
      if (txn.empty()) return;
      std::lock_guard<std::mutex> lk(local_mutex_);
      pending_local_release_mouse_mask_ &= ~txn.exported_mouse_mask;
      for (uint32_t i = 0; i < txn.exported_key_count; ++i) {
        pending_local_release_keys_.reset(txn.exported_key_slots[i]);
      }
      sync_local_atomics_locked();
    }

    void clear_pending_local_releases_matching(const INPUT *inputs, uint32_t count) noexcept {
      if (!any_pending_local_releases_.load(std::memory_order_acquire) || !inputs || count == 0) return;
      std::lock_guard<std::mutex> lk(local_mutex_);
      for (uint32_t i = 0; i < count; ++i) {
        const INPUT &in = inputs[i];
        if (in.type == INPUT_KEYBOARD && (in.ki.dwFlags & KEYEVENTF_UNICODE) == 0 &&
            (in.ki.dwFlags & KEYEVENTF_KEYUP) != 0) {
          pending_local_release_keys_.reset(km_key_slot_10bit(in.ki));
        } else if (in.type == INPUT_MOUSE) {
          pending_local_release_mouse_mask_ &= ~mouse_up_bits(in.mi.dwFlags, in.mi.mouseData);
        }
      }
      sync_local_atomics_locked();
    }

  private:
    void sync_local_atomics_locked() noexcept {
      any_local_held_km_.store(
        local_held_mouse_mask_ != 0 || local_held_keys_.any(),
        std::memory_order_release
      );
      any_pending_local_releases_.store(
        pending_local_release_mouse_mask_ != 0 || pending_local_release_keys_.any(),
        std::memory_order_release
      );
    }

    std::atomic<bool> any_broker_held_km_ {false};
    std::atomic<bool> any_broker_held_ptr_ {false};
    std::atomic<bool> any_local_held_km_ {false};
    std::atomic<bool> any_pending_local_releases_ {false};

    std::bitset<1024> broker_held_keys_ {};
    uint32_t broker_held_mouse_mask_ = 0;
    std::array<uint64_t, 16> active_broker_pointer_keys_ {};
    uint32_t active_broker_pointer_count_ = 0;

    std::mutex local_mutex_;
    std::bitset<1024> local_held_keys_ {};
    std::bitset<1024> pending_local_release_keys_ {};
    std::array<KEYBDINPUT, 1024> local_key_templates_ {};
    uint32_t local_held_mouse_mask_ = 0;
    uint32_t pending_local_release_mouse_mask_ = 0;
  };

}  // namespace platf::winlogon_broker

#endif  // _WIN32
