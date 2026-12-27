#pragma once
#include "src/vibe_quic/vibe_quic_ffi.h"
#include "src/vsp_host_coordinator.h"

#include <charconv>
#include <memory>
#include <nlohmann/json.hpp>

namespace vibe::host_daemon {
  // Called only over the trusted local desktop IPC channel. A stale
  // workbench window cannot enable collection for a different stream.
  inline nlohmann::json network_debug_rpc(const nlohmann::json &args) {
    const auto runtime = vibe::coordinator::VspHostCoordinator::instance().current_runtime();
    const auto handle = runtime ? runtime->raw_server_handle() : 0;
    if (!handle) {
      return {{"available", false}};
    }
    if (args.contains("enabled")) {
      if (!args["enabled"].is_boolean()) {
        return {{"changed", false}};
      }
      const auto token = args.value("session", std::string {});
      uint64_t id = 0;
      const auto end = token.data() + token.size();
      const auto parsed = std::from_chars(token.data(), end, id, 16);
      if (token.size() != 16 || parsed.ec != std::errc {} || parsed.ptr != end ||
          vibe_server_control_network_debug(handle, id, args["enabled"].get<bool>() ? 1 : 0) != 0) {
        return {{"changed", false}};
      }
    }
    std::unique_ptr<char, decltype(&vibe_free_string)> raw(
      vibe_server_network_debug_json(handle, args.value("full", false) ? 1 : 0),
      &vibe_free_string
    );
    if (!raw) {
      return {{"available", false}};
    }
    auto value = nlohmann::json::parse(raw.get(), nullptr, false);
    if (!value.is_object()) {
      return {{"available", false}};
    }
    if (args.contains("enabled")) {
      value["changed"] = true;
    }
    return value;
  }
}  // namespace vibe::host_daemon
