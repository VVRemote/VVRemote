/**
 * @file desktop/stage-worker/src/host_easytier_rpc.h
 * @brief EasyTier mesh status enrichment and warm-tunnel controller RPC helpers for `vv-host-daemon`.
 */
#pragma once

#include "ui_messages.h"
#include <algorithm>
#include <cctype>
#include <cstdint>
#include <optional>
#include <string>
#include <string_view>
#include <utility>

#include <nlohmann/json.hpp>

#include "qt_free_compat.h"
#include "src/easytier/easytier_runtime.h"
#include "src/vibe_quic/vibe_quic_ffi.h"

namespace vibe::host_daemon {

  inline const char *active_transport_name(int cost) noexcept {
    switch (cost) {
      case 0: return ::vv::ui::direct_network();
      case 1: return ::vv::ui::p2p();
      case 2: return ::vv::ui::mesh_relay();
      default: return ::vv::ui::checking_route();
    }
  }

  inline nlohmann::json parse_easytier_pipe_report(const std::string &raw_json) noexcept {
    if (raw_json.empty()) return nlohmann::json::object();
    const auto parsed = nlohmann::json::parse(raw_json, nullptr, false);
    return parsed.is_object() ? parsed : nlohmann::json::object();
  }

  inline bool equals_hex_ci(std::string_view a, std::string_view b) noexcept {
    if (a.size() != b.size()) return false;
    for (std::size_t i = 0; i < a.size(); ++i) {
      if (std::tolower(static_cast<unsigned char>(a[i])) != std::tolower(static_cast<unsigned char>(b[i]))) {
        return false;
      }
    }
    return true;
  }

  inline void append_easytier_diagnostics(
    nlohmann::json &diag,
    const vibe::easytier::EasyTierRuntimeSnapshot &et_snap
  ) {
    const auto report = parse_easytier_pipe_report(et_snap.raw_network_info_json);
    const bool boot_ok = et_snap.running && report.value("bootstrap_connected", false);
    std::string err = et_snap.last_error;
    if (err.empty()) err = report.value("error_msg", std::string {});
    diag["easytier_connected"] = boot_ok;
    diag["easytier_route_sync_pending"] = boot_ok && report.value("route_sync_pending", false);
    diag["easytier_route_sync_stalled"] = boot_ok && report.value("route_sync_stalled", false);
    diag["easytier_server_rtt_us"] = boot_ok ? report.value("server_rtt_us", nlohmann::json::object()) : nlohmann::json::object();
    diag["easytier_bootstrap_rtt_us"] = boot_ok ? report.value("bootstrap_rtt_us", 0ULL) : 0ULL;
    diag["easytier_local_ipv4"] = report.value("local_virtual_ipv4", std::string {});
    diag["easytier_nat_type"] = report.value("stun_nat_type", std::string {});
    diag["easytier_error"] = boot_ok ? std::string {} : err;
    diag["easytier_peers"] = report.contains("reachable_peers") && report["reachable_peers"].is_array()
      ? report["reachable_peers"]
      : nlohmann::json::array();
  }

  inline std::optional<nlohmann::json> handle_easytier_controller_rpc(
    const std::string &method,
    const nlohmann::json &params
  ) {
    if (method == "host.easytier_probe_peers") {
      const auto et_snap = vibe::easytier::EasyTierHostRuntime::instance().snapshot();
      const auto report = parse_easytier_pipe_report(et_snap.raw_network_info_json);
      nlohmann::json out_peers = nlohmann::json::array();
      if (!et_snap.running || !report.contains("reachable_peers") || !report["reachable_peers"].is_array()) {
        return nlohmann::json {{"ok", true}, {"connected", false}, {"peers", std::move(out_peers)}};
      }
      for (const auto &p : report["reachable_peers"]) {
        if (!p.is_object()) continue;
        const std::string vip = p.value("virtual_ipv4", std::string {});
        const std::string hostname = p.value("hostname", std::string {});
        const std::string link_kind = p.value("link_kind", std::string("MeteredRelay"));
        const uint64_t pipe_rtt_us = p.contains("rtt_us") && p["rtt_us"].is_number_unsigned()
          ? p["rtt_us"].get<uint64_t>() : 0ULL;
        if (vip.empty()) continue;
        const std::string vsp_ep = vip + ":47999";
        int stun_rtt_us = -1;
        std::string host_ed25519_hex;
#if defined(VIBE_WITH_VSP_QUIC_FFI)
        char ed_buf[65] = {};
        stun_rtt_us = vibe_probe_stun_endpoint_identity(vsp_ep.c_str(), 0, 900U, ed_buf);
        if (stun_rtt_us > 0 && ed_buf[0] != '\0') {
          host_ed25519_hex.assign(ed_buf);
        }
#endif
        const uint32_t rtt_ms = stun_rtt_us > 0
          ? std::max(1U, static_cast<uint32_t>((stun_rtt_us + 500) / 1000))
          : (pipe_rtt_us > 0 ? std::max(1U, static_cast<uint32_t>((pipe_rtt_us + 500) / 1000)) : 0U);
        out_peers.push_back({
          {"peer_id", p.value("peer_id", 0U)},
          {"hostname", hostname},
          {"virtual_ipv4", vip},
          {"endpoint", vsp_ep},
          {"ed25519_pubkey_hex", host_ed25519_hex},
          {"ula_endpoint", p.value("ula_endpoint", std::string {})},
          {"link_kind", link_kind},
          // A server may relay discovery RPCs only. Until a direct path
          // exists, do not suggest a media relay or select its stream tier.
          {"route_kind", report.value("strict_p2p_only", false) && link_kind == "MeteredRelay"
                            ? std::string("Unknown") : p.value("route_kind", std::string("Unknown"))},
          {"tunnel_proto", p.value("tunnel_proto", std::string {})},
          {"rtt_ms", rtt_ms},
          {"vsp_reachable", stun_rtt_us > 0 && host_ed25519_hex.size() == 64},
        });
      }
      return nlohmann::json {
        {"ok", true},
        {"connected", report.value("bootstrap_connected", false)},
        {"local_virtual_ipv4", report.value("local_virtual_ipv4", std::string {})},
        {"peers", std::move(out_peers)},
      };
    }

    if (method == "host.easytier_pair_remote") {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
      const std::string uri = params.value("uri", std::string {});
      std::string pkcs8_hex = params.value("client_pkcs8_hex", std::string {});
      const std::string dev_uuid = params.value("device_uuid", std::string("vvremote-desktop"));
      if (uri.empty() || pkcs8_hex.empty()) {
        return nlohmann::json {{"ok", false}, {"error", ::vv::ui::missing_pairing()}};
      }
      char *out_pub = nullptr;
      char *out_pk8 = nullptr;
      const uint64_t id_h = vibe_identity_generate_or_load("vv-remote-ctrl", pkcs8_hex.c_str(), &out_pub, &out_pk8);
      vibe::stage::secure_zero_memory(pkcs8_hex.data(), pkcs8_hex.size());
      if (out_pub != nullptr) vibe_free_string(out_pub);
      if (out_pk8 != nullptr) vibe_free_string(out_pk8);
      if (id_h == 0U) {
        return nlohmann::json {{"ok", false}, {"error", ::vv::ui::identity_failed()}};
      }
      char *srv_fp_raw = nullptr;
      const int rc = vibe_client_pair_enrollment_uri(uri.c_str(), id_h, dev_uuid.c_str(), &srv_fp_raw);
      vibe_identity_destroy(id_h);
      std::string srv_fp;
      if (srv_fp_raw != nullptr) {
        srv_fp.assign(srv_fp_raw);
        vibe_free_string(srv_fp_raw);
      }
      if (rc != 0 || srv_fp.size() != 64U) {
        return nlohmann::json {{"ok", false}, {"error", ::vv::ui::pair_mesh_failed()}};
      }
      std::string matched_ep;
      std::string matched_name;
      const auto et_snap = vibe::easytier::EasyTierHostRuntime::instance().snapshot();
      const auto report = parse_easytier_pipe_report(et_snap.raw_network_info_json);
      if (report.contains("reachable_peers") && report["reachable_peers"].is_array() && !report["reachable_peers"].empty()) {
        for (const auto &p : report["reachable_peers"]) {
          const std::string vip = p.value("virtual_ipv4", std::string {});
          if (!vip.empty()) {
            const std::string cand = vip + ":47999";
            char ed_buf[65] = {};
            const bool vsp_ok = vibe_probe_stun_endpoint_identity(cand.c_str(), 0, 900U, ed_buf) > 0;
            const bool exact_fp = vsp_ok && ed_buf[0] != '\0' && equals_hex_ci(ed_buf, srv_fp);
            if (exact_fp) {
              matched_ep = cand;
              matched_name = p.value("hostname", std::string {});
              break;
            }
          }
        }
      }
      return nlohmann::json {
        {"ok", true},
        {"ed25519_pubkey_hex", srv_fp},
        {"endpoint", matched_ep},
        {"host_name", matched_name},
      };
#else
      (void) params;
      return nlohmann::json {{"ok", false}, {"error", ::vv::ui::quic_unavailable()}};
#endif
    }
    return std::nullopt;
  }

}  // namespace vibe::host_daemon
