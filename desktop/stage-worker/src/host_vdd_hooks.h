#pragma once

#include <array>
#include <atomic>
#include <cstdint>
#include <cstring>
#include <mutex>
#include <optional>
#include <utility>

#include "src/vsp_host_coordinator.h"

namespace vibe::host_daemon {

  /// Non-blocking thread-safe bridge between `VspVirtualDisplayLifecycleManager` hooks
  /// (invoked under `vdd_lifecycle_.mutex_` / `step_mutex_`) and daemon worker threads.
  struct VddPlatformHookState {
    mutable std::mutex guid_mutex;
    std::optional<std::array<uint8_t, 16>> active_guid;
    std::atomic<uint64_t> pending_release_epoch {0};
    std::atomic<bool> host_speakers_muted {false};

    void record_acquire(const vibe::vdd::SudoVdaClientIdentity &id) noexcept {
      std::array<uint8_t, 16> bytes {};
      std::memcpy(bytes.data(), &id.client_guid, sizeof(bytes));
      std::lock_guard<std::mutex> lk(guid_mutex);
      active_guid = bytes;
    }

    void record_release() noexcept {
      {
        std::lock_guard<std::mutex> lk(guid_mutex);
        active_guid.reset();
      }
      pending_release_epoch.fetch_add(1U, std::memory_order_acq_rel);
    }

    [[nodiscard]] bool consume_release(uint64_t &observed) const noexcept {
      const uint64_t epoch = pending_release_epoch.load(std::memory_order_acquire);
      if (epoch == observed) return false;
      observed = epoch;
      return true;
    }

    [[nodiscard]] std::optional<std::array<uint8_t, 16>> current_guid() const noexcept {
      std::lock_guard<std::mutex> lk(guid_mutex);
      return active_guid;
    }
  };

  class ScopedVddPlatformHooks {
  public:
    ScopedVddPlatformHooks(vibe::coordinator::VspHostCoordinator &coord, VddPlatformHookState &state)
        : coord_(coord) {
      vibe::vdd::VddDriverHooks hooks {};
      hooks.on_acquire_or_rebind = [&state](const vibe::vdd::SudoVdaClientIdentity &id, bool) noexcept {
        state.record_acquire(id);
      };
      hooks.on_release_display = [&state](const vibe::vdd::SudoVdaClientIdentity &, bool) noexcept {
        state.record_release();
      };
      hooks.on_set_host_speakers_muted = [&state](bool muted) noexcept {
        state.host_speakers_muted.store(muted, std::memory_order_release);
      };
      coord_.set_vdd_platform_hooks(std::move(hooks));
      const auto snap = coord_.vdd_lifecycle().snapshot();
      if (snap.active_or_held_identity.has_value()) {
        state.record_acquire(*snap.active_or_held_identity);
      }
      state.host_speakers_muted.store(snap.host_speakers_muted, std::memory_order_release);
    }

    ScopedVddPlatformHooks(const ScopedVddPlatformHooks &) = delete;
    ScopedVddPlatformHooks &operator=(const ScopedVddPlatformHooks &) = delete;

    void reset() noexcept {
      if (registered_) {
        registered_ = false;
        coord_.set_vdd_platform_hooks({});
      }
    }

    ~ScopedVddPlatformHooks() {
      reset();
    }

  private:
    vibe::coordinator::VspHostCoordinator &coord_;
    bool registered_ = true;
  };

}  // namespace vibe::host_daemon
