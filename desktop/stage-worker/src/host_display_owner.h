#pragma once

#include "src/vibe_quic/vibe_quic_ffi.h"
#include "src/vsp_virtual_display_lifecycle.h"

#include <array>
#include <cstring>
#include <optional>
#include <utility>

namespace vibe::host_daemon {
  class HostCurtainReporter {
    uint64_t server_ = 0, session_ = 0;
    unsigned flags_ = 0;

  public:
    void update(uint64_t server, uint64_t session, const platf::privacy_curtain::HostPrivacyCurtainController &curtain) {
      if (!session) {
        return;
      }
      const bool requested = curtain.is_curtain_requested(), visible = curtain.is_curtain_visible();
      const unsigned flags = unsigned(requested) | (unsigned(visible) << 1) |
                             (unsigned(curtain.is_privacy_screen_locked()) << 2);
      if (server_ == server && session_ == session && flags_ == flags) {
        return;
      }
      if (vibe_server_report_privacy_curtain(server, session, requested, visible) != 0) {
        return;
      }
      server_ = server;
      session_ = session;
      flags_ = flags;
    }
  };

  // The control pump owns identity and expiry. Only the media thread creates,
  // pings and destroys the OS monitor, DPI override and original topology.
  template<class Display>
  class HostDisplayOwner {
    vdd::VspVirtualDisplayLifecycleManager &lifecycle_;
    std::optional<vdd::DisplayLease> lease_;
    std::array<uint8_t, 16> guid_ {};
    bool configured_ = false;
    bool attached_ = false;
    bool started_ = false;

  public:
    Display output;

    explicit HostDisplayOwner(vdd::VspVirtualDisplayLifecycleManager &lifecycle):
        lifecycle_(lifecycle) {}

    ~HostDisplayOwner() {
      release();
    }

    void sync() {
      const auto next = lifecycle_.display_lease();
      if (next == lease_) {
        return;
      }
      release();
      lease_ = next;
      if (lease_) {
        std::memcpy(guid_.data(), &lease_->guid, sizeof(lease_->guid));
      }
    }

    void release() noexcept {
      if (configured_) {
        output.release();
      }
      if (lease_ && attached_) {
        (void) lifecycle_.report_display(*lease_, false, false);
      }
      configured_ = attached_ = started_ = false;
      lease_.reset();
    }

    template<class... Args>
    bool configure(Args &&...args) {
      sync();
      const bool changed = output.configure(std::forward<Args>(args)..., lease_ ? &guid_ : nullptr);
      configured_ = true;
      const bool attached = output.is_virtual();
      if (attached != attached_) {
        attached_ = attached;
        started_ = false;
        if (lease_) {
          (void) lifecycle_.report_display(*lease_, attached, false);
        }
      }
      return changed;
    }

    void submitted() noexcept {
      if (!started_ && attached_ && lease_) {
        started_ = lifecycle_.report_display(*lease_, true, true);
      }
    }
  };
}  // namespace vibe::host_daemon
