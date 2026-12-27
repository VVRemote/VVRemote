#pragma once
#include "src/vibe_quic/vibe_quic_ffi.h"

#include <memory>

namespace vibe::host_daemon {
  // Optional bus access is deferred until a real controller event. The
  // service never creates a gamepad during pairing or a status-only visit.
  class HostGamepad {
  public:
    HostGamepad();
    ~HostGamepad();
    void bind(uint64_t session);
    void submit(const VibeCServerGamepadEvent &event);
    void clear();

  private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
  };
}  // namespace vibe::host_daemon
