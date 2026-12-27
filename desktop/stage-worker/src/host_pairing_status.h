#pragma once
#include "src/vibe_quic/vibe_quic_ffi.h"

#include <nlohmann/json.hpp>
#include <string>

namespace vibe::host_daemon {
  inline nlohmann::json controller_pin_status(uint64_t packed) {
    static constexpr const char *phases[] = {
      "idle",
      "waiting",
      "verifying",
      "paired",
      "failed",
      "cancelled",
      "expired"
    };
    const auto phase = packed & 255U;
    const auto id = packed >> 8;
    if (!id || !phase || phase >= std::size(phases)) {
      return {{"attempt_id", ""}, {"state", "idle"}};
    }
    return {{"attempt_id", std::to_string(id)}, {"state", phases[phase]}};
  }

  inline nlohmann::json controller_pin_result(int64_t result) {
    if (result > 0) {
      return {{"ok", true}, {"attempt_id", std::to_string(result)}};
    }
    return {{"ok", false}, {"reason", result == 0 ? "not_waiting" : result == -2 ? "busy" :
                                                                                   "unavailable"}};
  }

  inline std::string pairing_host(const std::string &lan, uint16_t port, const std::string &hint) {
#if defined(_WIN32)
    // The diagnostic snapshot and any external mapping may predate a network
    // change. Prefer the active interface at the instant we create the QR.
    if (!lan.empty() && lan != "127.0.0.1") {
      return lan + ":" + std::to_string(port);
    }
#endif
    return hint.empty() ? lan + ":" + std::to_string(port) : hint;
  }
}  // namespace vibe::host_daemon
