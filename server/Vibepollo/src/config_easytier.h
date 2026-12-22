/**
 * @file src/config_easytier.h
 * @brief Vibepollo configuration schema & hot-reload bindings for Route A+ EasyTier raw-frame
 *        capability pipe and VSP/1 v1.2 single-port QUIC (< 85 lines).
 *
 * Single Source of Truth (SSOT):
 *  - Every field initializer in `config::easytier_vsp_t` binds directly to `vibe::policy::*`
 *    (`src/vsp_network_policy.h`) and mirrors `easytierVspDefaults` in
 *    `src_assets/common/assets/web/configs/easytierVspSettings.ts` 1:1.
 *  - `vsp_allow_winlogon_secure_desktop` and `vsp_privacy_curtain_enabled` both default strictly
 *    to `false` (fail-closed), while `vsp_vdd_disconnect_grace_sec` defaults to `300` (`5 min`).
 */
#pragma once

#include <cstdint>
#include <string>
#include <string_view>
#include <unordered_map>
#include <vector>

#include "easytier/peer_pipe_config_ast.h"
#include "vsp_network_policy.h"

namespace config {

  struct easytier_vsp_t {
    // Embedded EasyTier v2.6.4 In-Process Raw-Frame P2P Pipe Settings (Route A+)
    bool easytier_enabled = vibe::policy::kDefaultEasyTierEnabled;
    std::string easytier_instance_name {vibe::policy::kDefaultEasyTierInstanceName};
    std::string easytier_network_name;
    std::string easytier_network_secret;
    std::string easytier_peers {vibe::policy::kDefaultEasyTierBootstrapPeer};
    int easytier_listener_port = static_cast<int>(vibe::policy::kDefaultEasyTierListenerPort);
    bool easytier_need_p2p = vibe::policy::kDefaultEasyTierNeedP2p;
    bool easytier_p2p_only = vibe::policy::kDefaultEasyTierStrictP2pOnly;
    bool easytier_sym_hole_punching = vibe::policy::kDefaultEasyTierSymHolePunching;
    bool easytier_enable_upnp = vibe::policy::kDefaultEasyTierEnableUpnp;
    bool easytier_enable_ipv6 = vibe::policy::kDefaultEasyTierEnableIpv6;
    bool easytier_latency_first = vibe::policy::kDefaultEasyTierLatencyFirst;

    // VSP/1 v1.2 Single-Port QUIC Streaming, Privacy Curtain, SudoVDA & Security Policy Settings
    bool vsp_quic_enabled = vibe::policy::kDefaultVspQuicEnabled;
    int vsp_quic_port = static_cast<int>(vibe::policy::kDefaultVspQuicUdpPort);
    std::string vsp_authorized_keys;
    bool vsp_zero_tax_dynamic_fec = vibe::policy::kDefaultVspZeroTaxDynamicFec;
    bool vsp_ltr_frame_repair = vibe::policy::kDefaultVspLtrFrameRepair;
    bool vsp_dynamic_hdr_sideband = vibe::policy::kDefaultVspDynamicHdrSideband;
    bool vsp_npu_mv_assist = vibe::policy::kDefaultVspNpuMvAssist;
    bool vsp_duplex_mic_aec = vibe::policy::kDefaultVspDuplexMicAec;
    bool vsp_spatial_audio_objects = vibe::policy::kDefaultVspSpatialAudioObjects;
    bool vsp_allow_winlogon_secure_desktop = vibe::policy::kDefaultVspAllowWinlogonSecureDesktop;
    bool vsp_privacy_curtain_enabled = vibe::policy::kDefaultVspPrivacyCurtainEnabled;
    int vsp_vdd_disconnect_grace_sec = vibe::policy::kDefaultVddDisconnectGraceSec;
    bool vsp_wire_e2e_timestamps = vibe::policy::kDefaultVspWireE2eTimestamps;
    int vsp_observability_interval = vibe::policy::kDefaultObservabilityInterval;
  };

  extern easytier_vsp_t easytier_vsp;

  void reset_easytier_vsp_defaults() noexcept;
  void apply_easytier_vsp_vars(
    std::unordered_map<std::string, std::string> &vars,
    std::string_view host_display_name,
    uint16_t base_stream_port
  );
  vibe::easytier::EasyTierHostConfig build_easytier_host_config(
    std::string_view host_display_name,
    uint16_t base_stream_port
  );
  std::vector<std::string> split_config_list(std::string_view raw);

}  // namespace config
