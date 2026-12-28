#pragma once
#if defined(_WIN32)

#include "host_vigem_output.h"

namespace vibe::host_daemon::pad {
  // One connection per slot. The gamepad worker alone owns every handle.
  class VigemGamepad {
    PVIGEM_CLIENT client_ = nullptr;
    PVIGEM_TARGET target_ = nullptr;
    Event state_ {};
    Ds4State motion_ {};
    Clock::time_point next_report_ {};
    bool ds4_ = false, ds4_failed_ = false, unavailable_ = false;
    VigemOutput<> output_;

    void release_bus() {
#if defined(VV_VIGEM_PINNED)
      release_client(client_, vigem_disconnect, vigem_free);
#else
      vigem_disconnect(client_);
      vigem_free(client_);
#endif
      client_ = nullptr;
    }

    void listen() {
      if (state_.reserved & VSP_GAMEPAD_RUMBLE)
        output_.start(client_, vigem_target_get_index(target_), ds4_);
      else output_.stop();
    }

    bool open(bool ds4) {
      client_ = vigem_alloc();
      if (!client_ || !VIGEM_SUCCESS(vigem_connect(client_))) {
        if (client_) release_bus();
        unavailable_ = true;
        return false;
      }
      target_ = ds4 ? vigem_target_ds4_alloc() : vigem_target_x360_alloc();
      if (!target_ || !VIGEM_SUCCESS(vigem_target_add(client_, target_))) {
        if (target_) vigem_target_free(target_);
        target_ = nullptr;
        release_bus();
        return false;
      }
      ds4_ = ds4;
      return true;
    }

    bool send(const Event &e, Clock::time_point now) {
      if (ds4_) {
        DS4_REPORT_EX report {};
        motion_.write(report.Report, e, now);
        next_report_ = motion_.expiry(now);
        return VIGEM_SUCCESS(vigem_target_ds4_update_ex(client_, target_, report));
      }
      XUSB_REPORT r {};
      r.wButtons = static_cast<USHORT>(e.button_flags & 0xf7ffu);
      r.bLeftTrigger = e.lt;
      r.bRightTrigger = e.rt;
      r.sThumbLX = e.lx;
      r.sThumbLY = e.ly;
      r.sThumbRX = e.rx;
      r.sThumbRY = e.ry;
      return VIGEM_SUCCESS(vigem_target_x360_update(client_, target_, r));
    }

    void unplug() {
      if (!target_) return;
      output_.stop();
      (void)send({}, Clock::now());
      (void)vigem_target_remove(client_, target_);
      release_bus();
      vigem_target_free(target_);
      target_ = nullptr;
      motion_ = {};
      ds4_ = false;
    }

    template<class Active>
    void submit_state(const Active &authorized) {
      // Re-check after blocking bus enumeration, including the fallback
      // device. A pause during target_add must not inject a delayed key-down.
      if (!authorized()) return;
      if (send(state_, Clock::now())) {
        listen();
        return;
      }
      const bool fallback = ds4_;
      unplug();
      if (fallback) {
        ds4_failed_ = true;
        if (authorized() && open(false) && authorized() && send(state_, Clock::now())) {
          listen();
          return;
        }
        unplug();
      }
      unavailable_ = true;
    }

  public:
    ~VigemGamepad() { close(); }
    HANDLE notification() const { return output_.event(); }
    Clock::time_point deadline() const {
      return ds4_ ? next_report_ : Clock::time_point::max();
    }
    void close() {
      unplug();
      state_ = {};
      unavailable_ = ds4_failed_ = false;
    }

    template<class Active>
    void update(const Event &e, const Active &authorized) {
      state_ = e;
      if (unavailable_) return;
      const bool motion_requested = (e.reserved & sensors) != 0;
      if (!motion_requested) ds4_failed_ = false;
      const bool use_ds4 = motion_requested && !ds4_failed_;
      if (target_ && use_ds4 != ds4_) unplug();
      if (!target_) {
        if (!e.reserved && neutral(e)) return;
        if (use_ds4 && !open(true)) ds4_failed_ = true;
        if (unavailable_ || (!target_ && !open(false))) {
          unavailable_ = true;
          return;
        }
      }
      submit_state(authorized);
    }

    template<class Active>
    Output poll(const std::array<PendingMotion, 2> &samples, const Active &authorized) {
      if (ds4_) {
        const auto now = Clock::now();
        bool changed = false;
        for (auto &m : samples) {
          if (m.fresh(now))
            changed |= motion_.accept(m.motion, static_cast<uint8_t>(state_.reserved), m.received);
        }
        if (changed || now >= next_report_) submit_state(authorized);
      }
      Output out {};
      out.requested = static_cast<uint8_t>(state_.reserved);
      if (ds4_) out.supported = sensors & out.requested;
      output_.poll();
      if (notification() && (out.requested & VSP_GAMEPAD_RUMBLE)) {
        out.supported |= VSP_GAMEPAD_RUMBLE;
        out.motors = output_.motors();
      }
      return out;
    }
  };
}
#endif
