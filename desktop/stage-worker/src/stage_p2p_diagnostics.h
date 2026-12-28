/**
 * @file desktop/stage-worker/src/stage_p2p_diagnostics.h
 * @brief Pure parsing, classification, and JSON serialization helpers for P2P startup telemetry.
 */
#pragma once

#include <cstdint>
#include <optional>
#include <string_view>

#include <nlohmann/json.hpp>

#include "../../../server/Vibepollo/src/vibe_quic/vibe_quic_ffi.h"

namespace vibe::stage {

  inline constexpr uint32_t kP2pStartupOutcomeFailed = 5U;

  struct P2pStartupDiagnostic {
    bool has_rendezvous = false;
    uint32_t outcome = 0U;
    uint32_t race_us = 0U;
    std::optional<uint32_t> stun_us;
    std::optional<uint32_t> mapped_rpc_us;
    std::optional<uint32_t> mapping_source;
    std::optional<uint32_t> remote_candidates;
    std::optional<uint32_t> handshake_us;
    bool strict_p2p_only = false;
    int connect_error_kind = VIBE_CONNECT_ERR_KIND_NONE;

    [[nodiscard]] bool has_diagnostic() const noexcept {
      return has_rendezvous || connect_error_kind != VIBE_CONNECT_ERR_KIND_NONE;
    }
  };

  inline std::optional<uint32_t> read_optional_u32(const nlohmann::json &obj, const char *key) {
    const auto it = obj.find(key);
    if (it == obj.end() || it->is_null() || !it->is_number_unsigned()) {
      return std::nullopt;
    }
    return it->get<uint32_t>();
  }

  inline bool pipe_option(std::string_view json, const char *key, bool fallback) {
    if (json.empty()) {
      return fallback;
    }
    const auto parsed = nlohmann::json::parse(json, nullptr, false);
    if (!parsed.is_object()) {
      return fallback;
    }
    const auto it = parsed.find(key);
    return it != parsed.end() && it->is_boolean() ? it->get<bool>() : fallback;
  }

  inline bool pipe_json_is_strict_p2p_only(std::string_view json) {
    return pipe_option(json, "strict_p2p_only", true);
  }

  inline P2pStartupDiagnostic parse_p2p_startup_diagnostic_from_pipe_status(
    std::string_view status_json,
    bool fallback_strict_p2p_only,
    int connect_error_kind = VIBE_CONNECT_ERR_KIND_NONE
  ) {
    P2pStartupDiagnostic diag {};
    diag.strict_p2p_only = fallback_strict_p2p_only;
    diag.connect_error_kind = connect_error_kind;
    if (status_json.empty()) {
      return diag;
    }
    const auto parsed = nlohmann::json::parse(status_json, nullptr, false);
    if (parsed.is_discarded() || !parsed.is_object()) {
      return diag;
    }
    if (const auto flag = parsed.find("strict_p2p_only"); flag != parsed.end() && flag->is_boolean()) {
      diag.strict_p2p_only = flag->get<bool>();
    }
    const auto it = parsed.find("last_rendezvous");
    if (it != parsed.end() && it->is_object()) {
      diag.has_rendezvous = true;
      diag.outcome = read_optional_u32(*it, "outcome").value_or(0U);
      diag.race_us = read_optional_u32(*it, "race_us").value_or(0U);
      diag.stun_us = read_optional_u32(*it, "stun_us");
      diag.mapped_rpc_us = read_optional_u32(*it, "mapped_rpc_us");
      diag.mapping_source = read_optional_u32(*it, "mapping_source");
      diag.remote_candidates = read_optional_u32(*it, "remote_candidates");
      diag.handshake_us = read_optional_u32(*it, "handshake_us");
    }
    return diag;
  }

  inline const char *classify_p2p_abort_reason(
    int exit_code,
    const P2pStartupDiagnostic &diag,
    const char *default_reason
  ) noexcept {
    if (exit_code == VSP_CONNECT_ERR_SECURITY_PIN_REJECTED) {
      return "security_pin_rejected";
    }
    if (exit_code == VSP_CONNECT_ERR_SELF_LOOPBACK) {
      return "self_loopback_blocked";
    }
    if (exit_code == VSP_ERR_PRIVACY_UNAVAILABLE) {
      return "privacy_unavailable";
    }
    if (exit_code == VSP_ERR_APP_UNAVAILABLE) {
      return "app_unavailable";
    }
    if (exit_code == VSP_ERR_DISPLAY_UNAVAILABLE) {
      return "display_unavailable";
    }
    if (exit_code == VSP_ERR_HOST_UPDATING) {
      return "host_updating";
    }
    if (exit_code == VSP_ERR_HOST_DISCONNECTED) {
      return "host_disconnected";
    }

    const bool stun_failed = diag.has_rendezvous && diag.mapping_source.has_value() && *diag.mapping_source == 0U;
    if (diag.has_rendezvous && diag.outcome == kP2pStartupOutcomeFailed) {
      if (stun_failed && diag.stun_us.has_value()) {
        return "p2p_udp_blocked";
      }
      return diag.strict_p2p_only ? "p2p_direct_only_failed" : "p2p_nat_traversal_failed";
    }
    if (diag.connect_error_kind == VIBE_CONNECT_ERR_KIND_DIRECT_ONLY_FAILED) {
      return diag.strict_p2p_only ? "p2p_direct_only_failed" : "p2p_nat_traversal_failed";
    }
    return default_reason;
  }

  inline nlohmann::json serialize_p2p_startup_json(const P2pStartupDiagnostic &diag) {
    nlohmann::json out = {
      {"outcome", diag.outcome},
      {"race_us", diag.race_us},
      {"strict_p2p_only", diag.strict_p2p_only},
    };
    if (diag.stun_us.has_value()) {
      out["stun_us"] = *diag.stun_us;
    }
    if (diag.mapped_rpc_us.has_value()) {
      out["mapped_rpc_us"] = *diag.mapped_rpc_us;
    }
    if (diag.mapping_source.has_value()) {
      out["mapping_source"] = *diag.mapping_source;
    }
    if (diag.remote_candidates.has_value()) {
      out["remote_candidates"] = *diag.remote_candidates;
    }
    if (diag.handshake_us.has_value()) {
      out["handshake_us"] = *diag.handshake_us;
    }
    if (diag.connect_error_kind != VIBE_CONNECT_ERR_KIND_NONE) {
      out["connect_error_kind"] = diag.connect_error_kind;
    }
    return out;
  }

  inline nlohmann::json build_stage_abort_json(
    int exit_code,
    const P2pStartupDiagnostic &diag,
    const char *default_reason
  ) {
    nlohmann::json msg = {
      {"event", "STAGE_ABORT"},
      {"code", exit_code},
      {"reason", classify_p2p_abort_reason(exit_code, diag, default_reason)},
    };
    if (diag.has_diagnostic()) {
      msg["p2p_startup"] = serialize_p2p_startup_json(diag);
    }
    return msg;
  }

  template<typename StatusFn, typename FreeFn>
  inline P2pStartupDiagnostic snapshot_pipe_p2p_diagnostic_with(
    uint64_t pipe_handle,
    bool fallback_strict_p2p,
    int err_kind,
    StatusFn &&status_fn,
    FreeFn &&free_fn
  ) {
    if (pipe_handle != 0U) {
      const char *st_json = nullptr;
      if (status_fn(pipe_handle, &st_json) == 0 && st_json != nullptr) {
        const auto diag = parse_p2p_startup_diagnostic_from_pipe_status(
          st_json,
          fallback_strict_p2p,
          err_kind
        );
        free_fn(st_json);
        return diag;
      }
      if (st_json != nullptr) {
        free_fn(st_json);
      }
    }
    return parse_p2p_startup_diagnostic_from_pipe_status({}, fallback_strict_p2p, err_kind);
  }

}  // namespace vibe::stage
