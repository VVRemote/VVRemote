/**
 * @file src/vsp_virtual_display_lifecycle.h
 * @brief Clean-room C++23 Per-Client Deterministic Ed25519 `SudoVDA` Display Identity,
 *        Host Speaker Auto-Mute, and Dual-Disconnect (`0 ms` Graceful vs `300 s` Unexpected-Drop
 *        Grace Hold) State Machine.
 *
 * Architectural Contract:
 *  1. **Deterministic Per-Client `SudoVDA` Identity (`SHA-256("vsp1-sudovda-ed25519-v1:" || pubkey_hex)`)**:
 *     Derives a stable RFC 4122 v5 `SudoVdaGuid` (`16 B`, binary-compatible with Win32 `GUID` and
 *     `VDISPLAY::virtualDisplayUuidFromStableId()`) plus a non-zero 64-bit `client_uid` from the
 *     authenticated VSP/1 client's 32-byte Ed25519 public key. Reconnecting from the same phone/tablet
 *     always restores that device's exact Windows CCD monitor resolution, DPI scale, HDR association,
 *     and desktop icon/window positions.
 *  2. **Host Speaker Auto-Mute**:
 *     Mutes physical host speakers while an active VSP virtual-audio/display session is streaming,
 *     and guarantees speaker unmute on disconnect or daemon shutdown so local PC audio is never stranded.
 *  3. **Dual Disconnect Policy**:
 *     - **Graceful `CLIENT_TEARDOWN`**: `0 ms` immediate virtual-display release + speaker unmute +
 *       privacy curtain dismissal.
 *     - **Unexpected Drop (cellular handoff / NAT tunnel loss)**: a working virtual display and its curtain are held
 *       for `kDefaultVddDisconnectGraceSec = 300` (`5 min`). If the same Ed25519 client
 *       reconnects within the grace window, the session seamlessly rebinds the retained display without
 *       triggering a Windows monitor unplug/replug storm or scattering open desktop windows.
 */
#pragma once

#include <array>
#include <cstdio>
#include <cstdint>
#include <cstring>
#include <functional>
#include <mutex>
#include <optional>
#include <string>
#include <string_view>

#include "platform/windows/win32_privacy_curtain.h"
#include "vsp_crypto_sha256.h"
#include "vsp_network_policy.h"

namespace vibe::vdd {

  /**
   * @brief Portable 16-byte GUID layout matching Win32 `GUID` (`Data1`, `Data2`, `Data3`, `Data4[8]`).
   */
  struct SudoVdaGuid {
    uint32_t data1 = 0U;
    uint16_t data2 = 0U;
    uint16_t data3 = 0U;
    std::array<uint8_t, 8> data4 {};

    [[nodiscard]] constexpr bool operator==(const SudoVdaGuid &) const noexcept = default;
  };
  static_assert(sizeof(SudoVdaGuid) == 16, "SudoVdaGuid must match 16-byte Win32 GUID layout");

  struct SudoVdaClientIdentity {
    std::string ed25519_pubkey_hex_lower;
    SudoVdaGuid client_guid {};
    uint64_t client_uid = 0ULL;
    std::string canonical_uuid_str;

    [[nodiscard]] bool operator==(const SudoVdaClientIdentity &other) const noexcept {
      return ed25519_pubkey_hex_lower == other.ed25519_pubkey_hex_lower &&
             client_guid == other.client_guid &&
             client_uid == other.client_uid;
    }
  };

  /**
   * @brief Derives deterministic `SudoVDA` `client_uid` & `GUID` from a 64-hex-char Ed25519 public key
   *        via `SHA-256("vsp1-sudovda-ed25519-v1:" || lowercase_64hex_pubkey)`.
   */
  [[nodiscard]] inline std::optional<SudoVdaClientIdentity> derive_sudovda_identity_from_ed25519_hex(
    std::string_view client_ed25519_pubkey_hex
  ) {
    std::string lower_hex;
    if (!crypto::normalize_ed25519_hex64_lower(policy::trim_ascii_sv(client_ed25519_pubkey_hex), lower_hex)) {
      return std::nullopt;
    }

    crypto::Sha256Hasher hasher;
    hasher.update_sv(policy::kSudoVdaEd25519DomainPrefix);
    hasher.update_sv(lower_hex);
    auto digest = hasher.finalize();

    // Stamp RFC 4122 Version 5 (SHA-based name UUID) and Variant 1 bits on bytes 0..15:
    digest[6] = static_cast<uint8_t>((digest[6] & 0x0FU) | 0x50U);
    digest[8] = static_cast<uint8_t>((digest[8] & 0x3FU) | 0x80U);

    SudoVdaGuid guid {};
    guid.data1 = (static_cast<uint32_t>(digest[0]) << 24U) |
                 (static_cast<uint32_t>(digest[1]) << 16U) |
                 (static_cast<uint32_t>(digest[2]) << 8U) |
                 static_cast<uint32_t>(digest[3]);
    guid.data2 = static_cast<uint16_t>((static_cast<uint16_t>(digest[4]) << 8U) | digest[5]);
    guid.data3 = static_cast<uint16_t>((static_cast<uint16_t>(digest[6]) << 8U) | digest[7]);
    for (std::size_t i = 0; i < 8U; ++i) {
      guid.data4[i] = digest[8U + i];
    }

    // Derive non-zero 64-bit `client_uid` from bytes 16..23 of the SHA-256 digest:
    uint64_t uid = 0ULL;
    for (std::size_t i = 0; i < 8U; ++i) {
      uid = (uid << 8U) | static_cast<uint64_t>(digest[16U + i]);
    }
    if (uid == 0ULL) {
      uid = 1ULL;
    }

    char uuid_buf[40] {};
    std::snprintf(
      uuid_buf,
      sizeof(uuid_buf),
      "%08x-%04x-%04x-%02x%02x-%02x%02x%02x%02x%02x%02x",
      guid.data1,
      guid.data2,
      guid.data3,
      guid.data4[0], guid.data4[1],
      guid.data4[2], guid.data4[3], guid.data4[4], guid.data4[5], guid.data4[6], guid.data4[7]
    );

    return SudoVdaClientIdentity {
      std::move(lower_hex),
      guid,
      uid,
      std::string(uuid_buf),
    };
  }

  enum class VddSessionPhase : uint8_t {
    Idle = 0,
    ActiveStreaming = 1,
    UnexpectedDisconnectGraceHold = 2,
  };

  // Passed by value between the control pump and the thread that owns CCD.
  // An expired display must be detached even if the same key immediately
  // starts a fresh session before the media thread sees the intermediate Idle.
  struct DisplayLease {
    SudoVdaGuid guid {};
    uint64_t generation = 0;
    bool operator==(const DisplayLease &) const = default;
  };

  enum class VddConnectOutcome : uint8_t {
    InvalidEd25519Key = 0,
    RejectedSelfLoopback = 1,
    AcquiredFreshVirtualDisplay = 2,
    ReboundGraceHeldVirtualDisplay = 3,
  };

  struct VddDriverHooks {
    std::function<void(const SudoVdaClientIdentity &id, bool is_seamless_rebind)> on_acquire_or_rebind;
    std::function<void(const SudoVdaClientIdentity &id, bool was_grace_expiry)> on_release_display;
    std::function<void(bool muted)> on_set_host_speakers_muted;
    std::function<void()> on_force_dismiss_privacy_curtain;
    std::function<void()> on_enter_grace_hold_privacy_curtain;
  };

  struct VddLifecycleSnapshot {
    VddSessionPhase phase = VddSessionPhase::Idle;
    bool virtual_display_allocated = false;
    bool host_speakers_muted = false;
    uint32_t configured_grace_sec = static_cast<uint32_t>(policy::kDefaultVddDisconnectGraceSec);
    uint64_t grace_deadline_us = 0ULL;
    uint32_t seamless_rebind_count = 0U;
    uint32_t graceful_instant_releases = 0U;
    uint32_t grace_hold_entries = 0U;
    uint32_t grace_timeout_releases = 0U;
    uint32_t self_loopback_rejections = 0U;
    std::optional<SudoVdaClientIdentity> active_or_held_identity;
  };

  /**
   * @brief Thread-safe manager governing per-client `SudoVDA` virtual display retention,
   *        seamless reconnect rebinding, speaker auto-mute, and instant curtain dismissal.
   */
  class VspVirtualDisplayLifecycleManager {
  public:
    VspVirtualDisplayLifecycleManager() noexcept = default;
    ~VspVirtualDisplayLifecycleManager() {
      force_teardown_all();
    }

    VspVirtualDisplayLifecycleManager(const VspVirtualDisplayLifecycleManager &) = delete;
    VspVirtualDisplayLifecycleManager &operator=(const VspVirtualDisplayLifecycleManager &) = delete;

    void set_driver_hooks(VddDriverHooks hooks) {
      std::lock_guard<std::mutex> lk(mutex_);
      hooks_ = std::move(hooks);
    }

    void set_privacy_screen_locked(bool locked) noexcept {
      std::lock_guard<std::mutex> lk(mutex_);
      privacy_screen_locked_ = locked;
      if (!locked && phase_ == VddSessionPhase::UnexpectedDisconnectGraceHold && grace_deadline_us_ == UINT64_MAX) {
        if (hooks_.on_force_dismiss_privacy_curtain) {
          hooks_.on_force_dismiss_privacy_curtain();
        }
        release_display_locked(/*was_grace_expiry=*/false);
      }
    }

    [[nodiscard]] bool is_privacy_screen_locked() const noexcept {
      std::lock_guard<std::mutex> lk(mutex_);
      return privacy_screen_locked_;
    }

    void configure_policy(uint32_t disconnect_grace_sec, bool auto_mute_host_speakers) noexcept {
      std::lock_guard<std::mutex> lk(mutex_);
      grace_sec_ = policy::clamp_vdd_disconnect_grace_sec(static_cast<int>(disconnect_grace_sec));
      if (phase_ == VddSessionPhase::UnexpectedDisconnectGraceHold && !privacy_screen_locked_) {
        grace_deadline_us_ = disconnected_at_us_ + static_cast<uint64_t>(grace_sec_) * 1'000'000ULL;
        if (!grace_sec_) (void)expire_grace_if_due_locked(disconnected_at_us_);
      }
      auto_mute_speakers_ = auto_mute_host_speakers;
      if (!auto_mute_speakers_ && speakers_muted_) {
        set_speakers_muted_locked(false);
      }
    }

    [[nodiscard]] std::optional<DisplayLease> display_lease() const noexcept {
      std::lock_guard<std::mutex> lk(mutex_);
      if (!current_id_) return std::nullopt;
      return DisplayLease {current_id_->client_guid, generation_};
    }

    // The media thread reports actual driver attachment. A launch request,
    // physical fallback or abandoned startup is not a reusable virtual desktop.
    bool report_display(DisplayLease lease, bool attached, bool started) noexcept {
      std::lock_guard<std::mutex> lk(mutex_);
      if (!current_id_ || generation_ != lease.generation || current_id_->client_guid != lease.guid ||
          phase_ != VddSessionPhase::ActiveStreaming) return false;
      display_allocated_ = attached;
      if (!attached) display_started_ = false;
      else if (started) display_started_ = true;
      return true;
    }

    /**
     * @brief Transitions a newly authenticated VSP client into `ActiveStreaming`, rejecting
     *        self-loopback keys and seamlessly rebinding if the same Ed25519 identity is in `GraceHold`.
     */
    VddConnectOutcome on_client_connected(
      std::string_view client_ed25519_pubkey_hex,
      std::string_view host_ed25519_pubkey_hex,
      uint64_t now_us
    ) {
      const auto loop_chk = platf::privacy_curtain::evaluate_self_loopback_avalanche_guard(
        host_ed25519_pubkey_hex, client_ed25519_pubkey_hex
      );
      if (loop_chk.is_self_loopback) {
        std::lock_guard<std::mutex> lk(mutex_);
        ++self_loopback_rejections_;
        if (hooks_.on_force_dismiss_privacy_curtain) {
          hooks_.on_force_dismiss_privacy_curtain();
        }
        return VddConnectOutcome::RejectedSelfLoopback;
      }

      auto id_opt = derive_sudovda_identity_from_ed25519_hex(client_ed25519_pubkey_hex);
      if (!id_opt.has_value()) {
        return VddConnectOutcome::InvalidEd25519Key;
      }

      std::lock_guard<std::mutex> lk(mutex_);
      expire_grace_if_due_locked(now_us);

      if (phase_ == VddSessionPhase::ActiveStreaming && current_id_.has_value() && *current_id_ == *id_opt) {
        if (auto_mute_speakers_ && !speakers_muted_) {
          set_speakers_muted_locked(true);
        }
        return VddConnectOutcome::ReboundGraceHeldVirtualDisplay;
      }

      const bool same_held_client =
        (phase_ == VddSessionPhase::UnexpectedDisconnectGraceHold) &&
        display_allocated_ &&
        current_id_.has_value() &&
        (current_id_->ed25519_pubkey_hex_lower == id_opt->ed25519_pubkey_hex_lower);

      if (!same_held_client && current_id_.has_value()) {
        release_display_locked(/*was_grace_expiry=*/false);
      }

      current_id_ = std::move(*id_opt);
      phase_ = VddSessionPhase::ActiveStreaming;
      grace_deadline_us_ = 0ULL;

      if (same_held_client) {
        ++seamless_rebind_count_;
        if (hooks_.on_acquire_or_rebind) {
          hooks_.on_acquire_or_rebind(*current_id_, /*is_seamless_rebind=*/true);
        }
      } else {
        ++generation_;
        // Only synchronous test/embedded drivers own a display at this point.
        // The desktop daemon reports the result of HostSessionDisplay::configure.
        display_started_ = display_allocated_ = bool(hooks_.on_acquire_or_rebind);
        if (hooks_.on_acquire_or_rebind) {
          hooks_.on_acquire_or_rebind(*current_id_, /*is_seamless_rebind=*/false);
        }
      }

      if (auto_mute_speakers_) {
        set_speakers_muted_locked(true);
      }

      return same_held_client ? VddConnectOutcome::ReboundGraceHeldVirtualDisplay
                              : VddConnectOutcome::AcquiredFreshVirtualDisplay;
    }

    /**
     * @brief Applies dual disconnect + persistent Privacy Screen policy:
     *        - `privacy_screen_locked_ == true`: retains BOTH virtual display & privacy curtain indefinitely
     *          until manually unlocked (even across graceful teardown).
     *        - `graceful_teardown == true`: `0 ms` instant virtual-display release & curtain dismissal.
     *        - `graceful_teardown == false`: retains BOTH virtual display & privacy curtain for `grace_sec_`
     *          (`300 s` default) while waiting for reconnect, auto-releasing both on grace expiry.
     */
    void on_client_disconnected(bool graceful_teardown, uint64_t now_us) noexcept {
      std::lock_guard<std::mutex> lk(mutex_);
      set_speakers_muted_locked(false);

      if (privacy_screen_locked_) {
        if (current_id_) {
          phase_ = VddSessionPhase::UnexpectedDisconnectGraceHold;
          grace_deadline_us_ = UINT64_MAX;
        }
        if (hooks_.on_enter_grace_hold_privacy_curtain) {
          hooks_.on_enter_grace_hold_privacy_curtain();
        }
        return;
      }

      if (!display_allocated_ || phase_ == VddSessionPhase::Idle) {
        if (hooks_.on_force_dismiss_privacy_curtain) {
          hooks_.on_force_dismiss_privacy_curtain();
        }
        release_display_locked(false);
        return;
      }

      if (graceful_teardown || grace_sec_ == 0U || !display_started_) {
        if (hooks_.on_force_dismiss_privacy_curtain) {
          hooks_.on_force_dismiss_privacy_curtain();
        }
        if (graceful_teardown) ++graceful_instant_releases_;
        release_display_locked(/*was_grace_expiry=*/false);
        return;
      }

      if (phase_ == VddSessionPhase::ActiveStreaming) {
        phase_ = VddSessionPhase::UnexpectedDisconnectGraceHold;
        disconnected_at_us_ = now_us;
        grace_deadline_us_ = now_us + static_cast<uint64_t>(grace_sec_) * 1'000'000ULL;
        ++grace_hold_entries_;
        if (hooks_.on_enter_grace_hold_privacy_curtain) {
          hooks_.on_enter_grace_hold_privacy_curtain();
        }
      }
    }

    /// Periodic maintenance hook invoked from `VspHostCoordinator::step_once(now_us)`.
    bool tick(uint64_t now_us) noexcept {
      std::lock_guard<std::mutex> lk(mutex_);
      return expire_grace_if_due_locked(now_us);
    }

    /// Unconditionally releases any active or grace-held virtual display, unmutes speakers, and clears curtain.
    void force_teardown_all() noexcept {
      std::lock_guard<std::mutex> lk(mutex_);
      privacy_screen_locked_ = false;
      if (hooks_.on_force_dismiss_privacy_curtain) {
        hooks_.on_force_dismiss_privacy_curtain();
      }
      set_speakers_muted_locked(false);
      if (display_allocated_ && current_id_.has_value()) {
        release_display_locked(/*was_grace_expiry=*/false);
      } else {
        phase_ = VddSessionPhase::Idle;
        grace_deadline_us_ = 0ULL;
        current_id_.reset();
      }
    }

    [[nodiscard]] VddLifecycleSnapshot snapshot() const {
      std::lock_guard<std::mutex> lk(mutex_);
      return VddLifecycleSnapshot {
        phase_,
        display_allocated_,
        speakers_muted_,
        grace_sec_,
        grace_deadline_us_,
        seamless_rebind_count_,
        graceful_instant_releases_,
        grace_hold_entries_,
        grace_timeout_releases_,
        self_loopback_rejections_,
        current_id_,
      };
    }

  private:
    bool expire_grace_if_due_locked(uint64_t now_us) noexcept {
      if (!privacy_screen_locked_ &&
          phase_ == VddSessionPhase::UnexpectedDisconnectGraceHold &&
          now_us >= grace_deadline_us_) {
        if (hooks_.on_force_dismiss_privacy_curtain) {
          hooks_.on_force_dismiss_privacy_curtain();
        }
        ++grace_timeout_releases_;
        release_display_locked(/*was_grace_expiry=*/true);
        return true;
      }
      return false;
    }

    void release_display_locked(bool was_grace_expiry) noexcept {
      const auto released_id = display_allocated_ ? current_id_ : std::nullopt;
      display_started_ = display_allocated_ = false;
      phase_ = VddSessionPhase::Idle;
      grace_deadline_us_ = 0ULL;
      current_id_.reset();
      if (released_id.has_value() && hooks_.on_release_display) {
        hooks_.on_release_display(*released_id, was_grace_expiry);
      }
    }

    void set_speakers_muted_locked(bool muted) noexcept {
      // Desktop audio is owned by HostAudioStreamer, with its own negotiated
      // controller/host/both policy. Do not invent an endpoint mute here.
      if (speakers_muted_ == muted || !hooks_.on_set_host_speakers_muted) {
        return;
      }
      speakers_muted_ = muted;
      if (hooks_.on_set_host_speakers_muted) {
        hooks_.on_set_host_speakers_muted(muted);
      }
    }

    mutable std::mutex mutex_;
    VddDriverHooks hooks_ {};
    VddSessionPhase phase_ = VddSessionPhase::Idle;
    bool display_allocated_ = false;
    bool display_started_ = false;
    uint64_t generation_ = 0;
    uint64_t disconnected_at_us_ = 0;
    bool privacy_screen_locked_ = false;
    bool speakers_muted_ = false;
    bool auto_mute_speakers_ = policy::kDefaultVspAutoMuteHostSpeakers;
    uint32_t grace_sec_ = static_cast<uint32_t>(policy::kDefaultVddDisconnectGraceSec);
    uint64_t grace_deadline_us_ = 0ULL;
    uint32_t seamless_rebind_count_ = 0U;
    uint32_t graceful_instant_releases_ = 0U;
    uint32_t grace_hold_entries_ = 0U;
    uint32_t grace_timeout_releases_ = 0U;
    uint32_t self_loopback_rejections_ = 0U;
    std::optional<SudoVdaClientIdentity> current_id_;
  };

}  // namespace vibe::vdd
