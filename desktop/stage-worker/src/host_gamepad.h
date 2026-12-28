#pragma once
#include <memory>
#include "src/vibe_quic/vibe_quic_ffi.h"

namespace vibe::host_daemon {
  struct GamepadChannel {
    uint64_t server, session;
    decltype(&vibe_server_set_gamepad_capabilities) capabilities = vibe_server_set_gamepad_capabilities;
    decltype(&vibe_server_send_gamepad_rumble) rumble = vibe_server_send_gamepad_rumble;
    decltype(&vibe_server_pop_gamepad_motion) motion = vibe_server_pop_gamepad_motion;
  };

  // Optional bus access is deferred until a real controller event. The
  // service never creates a gamepad during pairing or a status-only visit.
  class HostGamepad {
  public:
    HostGamepad();
    ~HostGamepad();
    void pump(const GamepadChannel &channel, bool enabled);
    void submit(const VibeCServerGamepadEvent &event);
    void clear();
  private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
  };
}
