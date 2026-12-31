#pragma once
#include <atomic>
#include <cstdint>
#include <utility>

#if defined(_WIN32)
#include <chrono>
#include "host_session_display.h"
#include "host_win_session.h"
#include "src/platform/windows/winlogon_broker_client.h"
#include "src/vibe_quic/vibe_quic_ffi.h"

namespace vibe::host_daemon {
  using platf::winlogon_broker::PromptIdentity;
  using platf::winlogon_broker::RecoveryScope;
  using platf::winlogon_broker::WinlogonBrokerClient;

  // Unattended availability fail-safe: when a legitimate launched stream cannot interact with
  // UAC (system capture disabled, Winlogon input not granted, host input paused, or secondary
  // `Extend` virtual display where UAC only renders on the physical primary display), exit UAC
  // after 2s rather than stranding the remote session.
  constexpr bool is_uac_prompt_unreachable_on_stream(bool allow_system_capture,
      bool input_authorized, bool input_paused, bool is_virtual_display,
      bool is_exclusive_display) noexcept {
    if (!allow_system_capture || !input_authorized || input_paused) return true;
    return is_virtual_display && !is_exclusive_display;
  }

  // Check both the media owner and the transport. Any connected session authorized to launch a
  // stream (`VSP_PERM_LAUNCH`), including view-only or temporarily input-paused sessions, may
  // trigger fail-safe UAC exit so unattended hosts never deadlock on display/capture startup.
  inline constexpr bool recovery_allowed(uint64_t expected, uint64_t current, bool connected,
      int peer_status, uint32_t permissions, bool locked, bool exclusive) noexcept {
    if (current != expected) return false;
    if (!expected) return !connected && peer_status == 0 && locked && !exclusive;
    return connected && peer_status == 1 && (permissions & VSP_PERM_LAUNCH) != 0;
  }

  // The privacy lock alone is never a failed display. First attempt to
  // restore the exclusive layout and inspect the actual postcondition.
  template<class Exclusive, class Active, class Restore>
  bool privacy_restore_blocked(bool locked, Exclusive exclusive, Active active, Restore restore) {
    if (!locked || exclusive() || !active()) return false;
    restore();
    return !exclusive();
  }

  class UacStreamFailSafe {
  public:
    using Clock = std::chrono::steady_clock;
    using TimePoint = Clock::time_point;
    static constexpr auto kTriggerGrace = std::chrono::milliseconds(2000);
    static constexpr auto kRetryCooldown = std::chrono::milliseconds(1500);
    static constexpr auto kObservationGap = std::chrono::milliseconds(650);
    static constexpr uint32_t kMaxAttemptsPerEpisode = 3U;

    void reset() noexcept { *this = {}; }

    // Losing sight of a prompt only breaks the continuous wait. Its identity
    // and retry count survive until a replacement or a confirmed end.
    void interrupt() noexcept { observing_ = false; }
    [[nodiscard]] bool observe(PromptIdentity prompt, TimePoint now) noexcept {
      if (!prompt) {
        interrupt();
        return false;
      }
      if (prompt != prompt_) {
        reset();
        prompt_ = prompt;
      }
      if (!observing_ || now < last_seen_ || now - last_seen_ > kObservationGap) {
        observing_ = true;
        blocked_since_ = last_seen_ = now;
        return false;
      }
      last_seen_ = now;
      if (now - blocked_since_ < kTriggerGrace || attempts_ >= kMaxAttemptsPerEpisode ||
          (attempts_ && now - last_attempt_ < kRetryCooldown)) return false;
      last_attempt_ = now;
      ++attempts_;
      return true;
    }

    [[nodiscard]] uint32_t attempts() const noexcept { return attempts_; }
    [[nodiscard]] bool armed() const noexcept { return observing_; }

  private:
    PromptIdentity prompt_ {};
    TimePoint blocked_since_ {}, last_seen_ {}, last_attempt_ {};
    uint32_t attempts_ = 0;
    bool observing_ = false;
  };

  class UacAutoExitCoordinator {
    using Clock = UacStreamFailSafe::Clock;
    using Time = Clock::time_point;
    static constexpr auto kProbeInterval = std::chrono::milliseconds(200);
    WinlogonBrokerClient::RecoveryGuard guard_ {};
    UacStreamFailSafe failsafe_;
    uint64_t server_ = 0, session_ = 0;
    Time next_query_ {};

    void finish_episode() noexcept {
      next_query_ = {};
      failsafe_.reset();
    }

  public:
    // One guard per media session. Idle display retention has its own
    // coordinator, so it can never inherit a live controller's timer.
    template<class Backend, class Coordinator>
    void bind(uint64_t server, uint64_t session, Backend &backend, Coordinator &coord,
              HostSessionDisplay &display, const std::atomic<bool> &stopping) {
      if (server == server_ && session == session_ && guard_.still_valid) return;
      finish_episode();
      server_ = server;
      session_ = session;
      guard_.scope = session ? RecoveryScope::Controller : RecoveryScope::PrivacyHold;
      guard_.still_valid = [server, session, &backend, &coord, &display, &stopping] {
        if (!server || stopping.load(std::memory_order_acquire) || backend.is_self_test() ||
            !backend.is_session_network_owner() || !win_session::is_current_session_wts_active()) return false;
        if (session && vibe_server_waiting_for_relay_consent(server) != 0) return false;
        const bool locked = !session && coord.is_privacy_screen_locked() &&
                            vibe_server_is_privacy_screen_locked(server) == 1;
        uint32_t permissions = 0;
        const int peer = vibe_server_active_client_permissions(server, &permissions);
        return recovery_allowed(session, vibe_server_active_media_session_id(server),
          coord.is_client_connected(), peer, permissions, locked, display.is_exclusive());
      };
    }

    bool checking() const noexcept { return next_query_ != Time{}; }
    // A healthy frame or display rebind does not prove that the prompt closed.
    void reset() noexcept {
      if (checking()) {
        next_query_ = {};
        failsafe_.interrupt();
      }
    }

    // No RPC or Windows calls on the healthy path. Only the read-only
    // observation runs while waiting. Each action rechecks the live guard.
    template<class Query, class Recover>
    bool sample(Time now, Query query, Recover recover) {
      if (now < next_query_) return false;
      const auto [prompt, observed] = query();
      next_query_ = observed + kProbeInterval;
      if (observed < now || observed - now > UacStreamFailSafe::kObservationGap) {
        failsafe_.interrupt();
        return false;
      }
      if (!failsafe_.observe(prompt, observed) || !recover(prompt)) return false;
      finish_episode();
      return true;
    }

    [[nodiscard]] bool try_recover(HostSessionDisplay &display) {
      const auto now = Clock::now();
      if (now < next_query_) return false;
      auto &broker = WinlogonBrokerClient::instance();
      const bool recovered = sample(now, [&] {
        const auto prompt = broker.inspect_uac_prompt(guard_);
        // Count from the observation, never from before a blocking IPC call.
        return std::pair {prompt, Clock::now()};
      }, [&](PromptIdentity prompt) {
        return broker.cancel_uac_prompt_fail_safe(guard_, prompt);
      });
      if (recovered) display.revalidate_after_resume();
      return recovered;
    }
  };
#else
namespace vibe::host_daemon {
  struct UacAutoExitCoordinator {
    void reset() noexcept {}
  };
#endif

  template<class DisplayOwner, class Backend, class Coordinator>
  void maintain_privacy_display(DisplayOwner &displays, Backend &backend, Coordinator &coord,
      uint64_t server, const std::atomic<bool> &stopping, UacAutoExitCoordinator &recovery) {
#if defined(_WIN32)
    auto &display = displays.output;
    const bool blocked = privacy_restore_blocked(coord.is_privacy_screen_locked(),
      [&] { return display.is_exclusive(); }, win_session::is_current_session_wts_active, [&] {
        (void) displays.configure(DisplayMode::Exclusive, backend.target_width(), backend.target_height(),
          backend.target_fps(), false, [&] {
            return !stopping.load(std::memory_order_acquire) && coord.is_privacy_screen_locked();
          }, true);
      });
    if (blocked) {
      recovery.bind(server, 0, backend, coord, display, stopping);
      (void) recovery.try_recover(display);
      return;
    }
    recovery.reset();
#else
    (void)displays; (void)backend; (void)coord; (void)server; (void)stopping; (void)recovery;
#endif
  }
}  // namespace vibe::host_daemon
