#pragma once

#include "src/vibe_quic/vibe_quic_ffi.h"

#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <vector>

namespace vibe::host_daemon {
  // Android sends deltas on POINTER_DOWN/UP. Windows needs all fingers in
  // every call with stable local IDs, including Android's pointer zero.
  class HostTouchInput {
  public:
    struct Slot {
      uint32_t remote_id = 0, phase = 0;
      float x = 0, y = 0, pressure = 0;
    };

    using Contacts = std::array<Slot, VSP_MAX_TOUCH_CONTACTS_PER_FRAME>;

    template<class Emit>
    void update(const std::vector<VibeCTouchContact> &contacts, Emit emit) {
      bool changed = false;
      for (const auto &c : contacts) {
        if (c.phase == VSP_TOUCH_PHASE_CANCEL_ALL) {
          cancel_all(emit);
          return;
        }
        if (c.tool_type != VSP_TOUCH_TOOL_FINGER) {
          continue;
        }
        auto it = std::find_if(slots_.begin(), slots_.end(), [&](const Slot &s) {
          return s.phase && s.remote_id == c.pointer_id;
        });
        if (c.phase == VSP_TOUCH_PHASE_UP || c.phase == VSP_TOUCH_PHASE_CANCEL) {
          if (it == slots_.end()) {
            continue;
          }
          // Windows requires an UP at the last successfully injected position.
          it->phase = c.phase;
          changed = true;
          continue;
        }
        if (c.phase != VSP_TOUCH_PHASE_DOWN && c.phase != VSP_TOUCH_PHASE_MOVE) {
          continue;
        }
        if (!std::isfinite(c.norm_x) || !std::isfinite(c.norm_y)) {
          continue;
        }
        if (it == slots_.end()) {
          if (c.phase != VSP_TOUCH_PHASE_DOWN) {
            continue;
          }
          it = std::find_if(slots_.begin(), slots_.end(), [](const Slot &s) {
            return !s.phase;
          });
          if (it == slots_.end()) {
            continue;
          }
          it->remote_id = c.pointer_id;
          it->phase = VSP_TOUCH_PHASE_DOWN;
        }
        it->x = std::clamp(c.norm_x, 0.f, 1.f);
        it->y = std::clamp(c.norm_y, 0.f, 1.f);
        it->pressure = std::isfinite(c.pressure) ? std::clamp(c.pressure, 0.f, 1.f) : 0.f;
        changed = true;
      }
      if (!changed) {
        return;
      }
      if (!emit(slots_)) {
        cancel_all(emit);
        return;
      }
      last_emit_tp_ = std::chrono::steady_clock::now();
      for (auto &s : slots_) {
        if (s.phase == VSP_TOUCH_PHASE_UP || s.phase == VSP_TOUCH_PHASE_CANCEL) {
          s = {};
        } else if (s.phase) {
          s.phase = VSP_TOUCH_PHASE_MOVE;
        }
      }
    }

    // Windows InjectTouchInput cancels stationary contacts unless refreshed periodically
    // with POINTER_FLAG_UPDATE | POINTER_FLAG_INCONTACT while held down.
    template<class Emit>
    void keep_alive(std::chrono::steady_clock::time_point now, Emit emit) {
      const bool any_held = std::any_of(slots_.begin(), slots_.end(), [](const Slot &s) {
        return s.phase == VSP_TOUCH_PHASE_MOVE;
      });
      if (!any_held || (now - last_emit_tp_) < std::chrono::milliseconds(40)) {
        return;
      }
      if (!emit(slots_)) {
        cancel_all(emit);
        return;
      }
      last_emit_tp_ = now;
    }

    template<class Emit>
    void cancel_all(Emit emit) {
      bool any = false;
      for (auto &s : slots_) {
        if (s.phase) {
          s.phase = VSP_TOUCH_PHASE_CANCEL;
          any = true;
        }
      }
      if (any) {
        emit(slots_);
      }
      slots_ = {};
      last_emit_tp_ = {};
    }

  private:
    Contacts slots_ {};
    std::chrono::steady_clock::time_point last_emit_tp_ {};
  };
}  // namespace vibe::host_daemon
