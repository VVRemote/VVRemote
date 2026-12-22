/**
 * @file src/confighttp_easytier.cpp
 * @brief Authenticated Web UI REST endpoints for Route A+ EasyTier raw-frame pipe status,
 *        VSP/1 v1.2 single-port QUIC + clean-room Rust `NAT-PMP/PCPv2/UPnP` mapped WAN telemetry,
 *        live P2P route re-probing, and 1-click Host Physical Privacy Curtain quick-off (< 145 lines).
 */
#include "confighttp.h"

#include <nlohmann/json.hpp>

#include "config_easytier.h"
#include "easytier/easytier_runtime.h"
#include "vibe_telemetry/vibe_e2e_observability.h"
#include "vsp_host_coordinator.h"

namespace confighttp {

  void print_req(const req_https_t &request);
  void send_response(resp_https_t response, const nlohmann::json &output_tree);

  void getEasyTierVspStatus(resp_https_t response, req_https_t request) {
    print_req(request);
    if (!authenticate(response, request)) {
      return;
    }

    const auto snap = vibe::easytier::EasyTierHostRuntime::instance().snapshot();
    const auto coord_status = vibe::coordinator::VspHostCoordinator::instance().status();
    nlohmann::json out;
    out["status"] = true;
    out["easytier"] = {
      {"ffi_compiled_in", snap.ffi_compiled_in},
      {"enabled", snap.enabled},
      {"running", snap.running},
      {"instance_name", snap.instance_name},
      {"data_plane", "inproc_raw_frame_pipe"},
      {"virtual_nic", false},
      {"double_encryption", false},
      {"mtu_strategy", "rfc8899_dplpmtud"},
      {"need_p2p", snap.need_p2p},
      {"strict_p2p_only", config::easytier_vsp.easytier_p2p_only},
      {"enable_upnp", snap.enable_upnp},
      {"sym_hole_punching", snap.sym_hole_punching},
      {"listener_port", snap.listener_port},
      {"min_peer_route_cost", snap.min_peer_route_cost},
      {"active_config_digest", snap.active_pipe_digest},
      {"last_error", snap.last_error},
    };
    if (!snap.raw_network_info_json.empty()) {
      auto parsed = nlohmann::json::parse(snap.raw_network_info_json, nullptr, false);
      if (!parsed.is_discarded()) {
        out["easytier"]["network_info"] = std::move(parsed);
      }
    }
    out["vsp"] = {
      {"quic_enabled", config::easytier_vsp.vsp_quic_enabled},
      {"quic_running", coord_status.quic_running},
      {"quic_bound_port", coord_status.quic_bound_port},
      {"quic_udp_port", vibe::policy::clamp_vsp_quic_port(config::easytier_vsp.vsp_quic_port)},
      {"gateway_port_mapper_active", coord_status.gateway_port_mapper_active},
      {"mapped_wan_endpoint", coord_status.mapped_wan_endpoint},
      {"client_connected", coord_status.client_connected},
      {"zero_tax_dynamic_fec", config::easytier_vsp.vsp_zero_tax_dynamic_fec},
      {"ltr_frame_repair", config::easytier_vsp.vsp_ltr_frame_repair},
      {"dynamic_hdr_sideband", config::easytier_vsp.vsp_dynamic_hdr_sideband},
      {"npu_mv_assist", config::easytier_vsp.vsp_npu_mv_assist},
      {"duplex_mic_aec", config::easytier_vsp.vsp_duplex_mic_aec},
      {"spatial_audio_objects", config::easytier_vsp.vsp_spatial_audio_objects},
      {"allow_winlogon_secure_desktop", config::easytier_vsp.vsp_allow_winlogon_secure_desktop},
      {"winlogon_secure_desktop_authorized", coord_status.winlogon_secure_desktop_authorized},
      {"privacy_curtain_enabled", coord_status.privacy_curtain_configured},
      {"privacy_curtain_active", coord_status.privacy_curtain_active},
      {"privacy_curtain_hotkey_latched_off", coord_status.privacy_curtain_hotkey_latched_off},
      {"vdd_disconnect_grace_sec", coord_status.vdd_disconnect_grace_sec},
      {"vdd_phase", coord_status.vdd_phase},
      {"uplink_mic_frames_decoded", coord_status.uplink_mic_frames_decoded},
      {"wire_e2e_timestamps_active", vibe::telemetry::HostObservabilityGate::instance().is_enabled()},
    };
    send_response(response, out);
  }

  void postEasyTierRefreshRoutes(resp_https_t response, req_https_t request) {
    print_req(request);
    if (!authenticate(response, request)) {
      return;
    }
    const std::string cid = get_client_id(request);
    if (!validate_csrf_token(response, request, cid)) {
      return;
    }
    const bool refreshed = vibe::easytier::EasyTierHostRuntime::instance().refresh_routes();
    nlohmann::json out;
    out["status"] = refreshed;
    send_response(response, out);
  }

  void postVspPrivacyCurtain(resp_https_t response, req_https_t request) {
    print_req(request);
    if (!authenticate(response, request)) {
      return;
    }
    const std::string cid = get_client_id(request);
    if (!validate_csrf_token(response, request, cid)) {
      return;
    }
    bool desired = false;
    auto body = nlohmann::json::parse(request->content.string(), nullptr, false);
    if (!body.is_discarded() && body.is_object() && body.contains("enabled") && body["enabled"].is_boolean()) {
      desired = body["enabled"].get<bool>();
    }
    config::easytier_vsp.vsp_privacy_curtain_enabled = desired;
    auto &coord = vibe::coordinator::VspHostCoordinator::instance();
    coord.set_privacy_curtain_from_host_ui(desired);

    nlohmann::json out = {
      {"status", true},
      {"privacy_curtain_enabled", coord.privacy_curtain().is_configured_enabled()},
      {"privacy_curtain_active", coord.privacy_curtain().is_curtain_visible()},
    };
    send_response(response, out);
  }

}  // namespace confighttp
