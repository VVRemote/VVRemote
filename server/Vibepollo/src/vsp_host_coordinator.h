/**
 * @file src/vsp_host_coordinator.h
 * @brief Production lifecycle coordinator wiring `VspServerRuntime`, `VspSessionBridge`,
 *        single-implementation Rust `NAT-PMP -> PCP v2 -> UPnP` gateway port-mapper FFI,
 *        `HostUplinkMicSink`, `HostPrivacyCurtainController`, and `VspVirtualDisplayLifecycleManager`
 *        into Vibepollo (`main.cpp`, `config.cpp`, `video.cpp`, `audio.cpp`, `stream.cpp`) (< 275 lines).
 *
 * Security, Concurrency & Media Hot-Path Invariants:
 *  - Authenticated media sessions use the ordinary launch and input permissions
 *    across desktop changes. Both are cleared when the controller disconnects.
 *  - **Single-Implementation Rust Gateway Port-Mapper (`100.64.0.0/10` CGNAT Filter)**:
 *    Delegates `47999/udp` WAN mapping (`3600 s` lease) exclusively to Rust `vibe-quic-core` and exposes
 *    `mapped_wan_endpoint` in `status()` -> `/api/vsp/easytier/status`.
 *  - **Multi-Layer Self-Loopback Anti-Avalanche, 4-Switch Curtain & `300 s` `SudoVDA` Grace Hold**:
 *    Rejects self-loopback sessions (`client_ed25519 == host_ed25519`), auto-releases held inputs and
 *    releases a working virtual desktop on graceful disconnect, or holds it for a bounded
 *    reconnect period. An explicit privacy lock survives both until an authorized release.
 */
#pragma once

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <mutex>
#include <optional>
#include <string>
#include <thread>
#include <utility>

#include "platform/windows/win32_privacy_curtain.h"
#include "vibe_abr/vibe_target_abr.h"
#include "vibe_quic/vsp_uplink_mic_decoder.h"
#include "vibe_quic/vsp_virtual_mic_backend.h"
#include "vsp_host_input_mapping.h"
#include "vsp_network_policy.h"
#include "vsp_session_bridge.h"
#include "vsp_virtual_display_lifecycle.h"

namespace vibe::coordinator {

  struct VspCoordinatorStatusSnapshot {
    bool quic_running = false;
    uint16_t quic_bound_port = 0;
    bool gateway_port_mapper_active = false;
    std::string mapped_wan_endpoint;
    bool client_connected = false;
    uint32_t active_client_permissions = 0;
    bool privacy_curtain_configured = false;
    bool privacy_curtain_active = false;
    bool privacy_screen_locked = false;
    bool privacy_curtain_hotkey_latched_off = false;
    uint32_t vdd_disconnect_grace_sec = static_cast<uint32_t>(policy::kDefaultVddDisconnectGraceSec);
    uint32_t vdd_phase = 0;
    uint64_t uplink_mic_frames_decoded = 0;
    bool uplink_mic_backend_ready = false;
    std::string uplink_mic_backend_name;
    std::string uplink_mic_device_name;
    uint64_t uplink_mic_ring_overflow_samples = 0;
  };

  class VspHostCoordinator {
  public:
    static VspHostCoordinator &instance() noexcept;

    VspHostCoordinator(const VspHostCoordinator &) = delete;
    VspHostCoordinator &operator=(const VspHostCoordinator &) = delete;

    bool start_or_reload(
      bool enabled,
      const vibe::quic::VspServerConfig &cfg,
      vibe::bridge::VspHostInputSinks host_sinks,
      bool spawn_background_pump = true
    );

    bool start_or_reload_from_host_config();

    void stop() noexcept;

    [[nodiscard]] bool is_active() const noexcept {
      return active_.load(std::memory_order_acquire);
    }

    [[nodiscard]] uint16_t bound_port() const noexcept;

    [[nodiscard]] std::string host_ed25519_pubkey_hex() const;

    [[nodiscard]] std::shared_ptr<vibe::quic::VspServerRuntime> current_runtime() const noexcept {
      return runtime_snapshot_.load(std::memory_order_acquire);
    }

    void configure_gateway_port_mapper(
      bool enable_gateway_mapper,
      uint32_t lease_secs = policy::kDefaultGatewayPortMapLeaseSec
    ) noexcept;

    void configure_manual_wan_endpoint(
      std::string host,
      uint16_t external_port = policy::kDefaultVspExternalWanPort
    ) noexcept;

    [[nodiscard]] bool is_gateway_port_mapper_active() const noexcept {
      return gateway_port_mapper_active_.load(std::memory_order_acquire);
    }

    [[nodiscard]] std::string mapped_wan_endpoint() const noexcept;

    [[nodiscard]] VspCoordinatorStatusSnapshot status() const noexcept;

    void set_fec_limit(int limit) noexcept { fec_limit_.store(limit, std::memory_order_relaxed); }
    [[nodiscard]] uint8_t active_fec_pct() const noexcept {
      const auto rt = current_runtime();
      return rt ? fec_target(rt->latest_recommended_fec_pct()) : 0;
    }

    void configure_feature_flags(
      bool zero_tax_dynamic_fec,
      bool duplex_mic_aec,
      bool spatial_audio_objects
    ) noexcept;

    void configure_privacy_and_vdd_policy(
      bool privacy_curtain_enabled,
      uint32_t vdd_disconnect_grace_sec = static_cast<uint32_t>(policy::kDefaultVddDisconnectGraceSec),
      bool auto_mute_host_speakers = policy::kDefaultVspAutoMuteHostSpeakers
    ) noexcept;

    void set_privacy_curtain_from_host_ui(bool enabled) noexcept {
      if (!enabled) {
        unlock_privacy_screen_from_host();
        restore_default_display_from_host();
      }
      privacy_curtain_.apply_host_ui_toggle(enabled);
    }

    void unlock_privacy_screen_from_host() noexcept;
    void restore_default_display_from_host() noexcept;

    [[nodiscard]] bool is_privacy_screen_locked() const noexcept {
      return privacy_curtain_.is_privacy_screen_locked();
    }

    [[nodiscard]] bool should_retain_session_display() const noexcept;

    [[nodiscard]] std::optional<vibe::vdd::SudoVdaGuid> active_or_held_display_guid() const noexcept;

    [[nodiscard]] platf::privacy_curtain::HostPrivacyCurtainController &privacy_curtain() noexcept {
      return privacy_curtain_;
    }

    [[nodiscard]] const platf::privacy_curtain::HostPrivacyCurtainController &privacy_curtain() const noexcept {
      return privacy_curtain_;
    }

    [[nodiscard]] vibe::vdd::VspVirtualDisplayLifecycleManager &vdd_lifecycle() noexcept {
      return vdd_lifecycle_;
    }

    [[nodiscard]] const vibe::vdd::VspVirtualDisplayLifecycleManager &vdd_lifecycle() const noexcept {
      return vdd_lifecycle_;
    }

    [[nodiscard]] bool is_client_connected() const noexcept {
      return client_connected_.load(std::memory_order_acquire);
    }

    [[nodiscard]] uint32_t active_client_permissions() const noexcept {
      return active_client_perms_.load(std::memory_order_acquire);
    }

    [[nodiscard]] bool can_capture_system_desktop() const noexcept {
      return can_view_system_desktop(is_client_connected(), active_client_permissions());
    }

    [[nodiscard]] bool can_inject_winlogon_secure_desktop() const noexcept {
      return can_control_system_desktop(is_client_connected(), active_client_permissions());
    }

    void notify_desktop_idle_state(bool is_sleeping) noexcept;

    [[nodiscard]] bool is_desktop_idle_sleeping() const noexcept {
      return desktop_idle_sleeping_.load(std::memory_order_acquire);
    }

    void update_active_capture_touch_port(
      int offset_x, int offset_y, int monitor_width, int monitor_height,
      int env_width, int env_height, std::string output_name = {}
    ) noexcept;

    void clear_active_capture_touch_port() noexcept;

    [[nodiscard]] ActiveCaptureViewport active_capture_touch_port() const noexcept;

    void step_once(uint64_t now_us);

    std::optional<vibe::abr::EncoderReconfigureDirective> consume_pending_encoder_directive() noexcept;

    std::optional<VibeCReconfigureEvent> consume_pending_session_reconfigure() noexcept;

    void on_session_reconfigure_event(const VibeCReconfigureEvent &ev) noexcept;

    bool on_cursor_shape(
      uint64_t shape_hash, uint32_t standard_kind, bool visible,
      uint32_t width, uint32_t height, int32_t hotspot_x, int32_t hotspot_y,
      const uint8_t *rgba_ptr = nullptr, std::size_t rgba_len = 0
    ) noexcept;

    int on_encoded_video_access_unit(
      uint8_t track_id, uint32_t frame_id, bool is_idr, bool after_ref_frame_invalidation,
      const uint8_t *payload, std::size_t len,
      const vibe::telemetry::HostFrameStageTimings *stage_timings = nullptr
    ) noexcept;

    int64_t on_encoded_audio_packet(
      uint16_t channels_mask, uint16_t rms_energy_q15, uint32_t frame_duration_us,
      const uint8_t *opus_payload, std::size_t opus_len,
      std::optional<std::pair<int16_t, int16_t>> spatial_azimuth_elevation_cdeg = std::nullopt
    ) noexcept;

    bool on_uplink_mic_packet(const vibe::quic::UplinkMicPacket &pkt) noexcept;

    void set_virtual_mic_backend_override(std::shared_ptr<vibe::audio::IVirtualMicBackend> backend) noexcept;
    void configure_virtual_mic_device(std::string preferred_device) noexcept;

    [[nodiscard]] bool is_virtual_mic_ready() const noexcept {
      return virtual_mic_pump_.is_ready();
    }

    [[nodiscard]] vibe::audio::VirtualMicStatus virtual_mic_status() const noexcept {
      return virtual_mic_pump_.status();
    }

    [[nodiscard]] vibe::audio::HostUplinkMicSink &uplink_mic_sink() noexcept {
      return uplink_mic_sink_;
    }

    [[nodiscard]] const vibe::audio::HostUplinkMicSink &uplink_mic_sink() const noexcept {
      return uplink_mic_sink_;
    }

  private:
    VspHostCoordinator();
    ~VspHostCoordinator();

    void stop_under_lifecycle_lock() noexcept;
    void clear_privacy_lock_locked() noexcept;
    void sync_win32_secure_desktop_broker_gate() noexcept;
    void sync_gateway_port_mapper_for_port(uint16_t udp_port) noexcept;
    void sync_virtual_mic_backend_locked(const std::shared_ptr<vibe::quic::VspServerRuntime> &rt) noexcept;
    void sync_manual_wan_endpoint_for_port(uint16_t udp_port) noexcept;
    void reconcile_client_identity_and_curtain_locked(uint32_t &inout_live_perms, uint64_t now_us) noexcept;

    mutable std::mutex lifecycle_mutex_;
    mutable std::mutex step_mutex_;
    mutable std::mutex manual_wan_mutex_;
    std::atomic<bool> active_ {false};
    std::atomic<bool> worker_stop_ {false};
    std::atomic<bool> gateway_port_mapper_enabled_ {false};
    std::atomic<bool> gateway_port_mapper_active_ {false};
    std::atomic<bool> manual_wan_override_configured_ {false};
    std::atomic<uint32_t> gateway_port_map_lease_sec_ {policy::kDefaultGatewayPortMapLeaseSec};
    std::string manual_wan_host_;
    uint16_t manual_wan_port_ = policy::kDefaultVspExternalWanPort;
    std::atomic<bool> dynamic_fec_enabled_ {policy::kDefaultVspZeroTaxDynamicFec};
    std::atomic<int> fec_limit_ {policy::kMaxDynamicFecPct};
    [[nodiscard]] uint8_t fec_target(uint8_t recommendation) const noexcept {
      return policy::target_fec_pct(dynamic_fec_enabled_.load(std::memory_order_relaxed), recommendation,
                                    fec_limit_.load(std::memory_order_relaxed));
    }
    std::atomic<bool> duplex_mic_aec_enabled_ {policy::kDefaultVspDuplexMicAec};
    std::atomic<bool> spatial_audio_enabled_ {policy::kDefaultVspSpatialAudioObjects};
    std::atomic<bool> client_connected_ {false};
    std::atomic<uint32_t> active_client_perms_ {0U};
    std::atomic<bool> desktop_idle_sleeping_ {false};
    std::atomic<bool> pending_idle_wake_flag_ {false};
    std::string active_bind_address_;
    std::string tracked_client_ed25519_hex_;
    bool had_connected_client_ = false;
    std::shared_ptr<vibe::quic::VspServerRuntime> runtime_;
#if defined(__cpp_lib_atomic_shared_ptr)
    std::atomic<std::shared_ptr<vibe::quic::VspServerRuntime>> runtime_snapshot_ {};
#else
    // Xcode 16 libc++ lacks the atomic<shared_ptr<T>> specialization even
    // in C++23 mode. Keep the same lifetime and publication semantics.
    class RuntimeSnapshot {
      using Handle = std::shared_ptr<vibe::quic::VspServerRuntime>;
      Handle value_;
    public:
      Handle load(std::memory_order order) const noexcept {
        return std::atomic_load_explicit(&value_, order);
      }
      void store(Handle next, std::memory_order order) noexcept {
        std::atomic_store_explicit(&value_, std::move(next), order);
      }
    } runtime_snapshot_;
#endif
    std::unique_ptr<vibe::bridge::VspSessionBridge> bridge_;
    std::thread pump_thread_;

    mutable std::mutex viewport_mutex_;
    ActiveCaptureViewport active_capture_viewport_ {};

    std::mutex directive_mutex_;
    std::optional<vibe::abr::EncoderReconfigureDirective> pending_directive_;
    std::optional<VibeCReconfigureEvent> pending_session_reconfigure_;

    vibe::audio::HostUplinkMicSink uplink_mic_sink_ {};
    mutable std::mutex virtual_mic_cfg_mutex_;
    std::shared_ptr<vibe::audio::IVirtualMicBackend> virtual_mic_override_;
    std::string virtual_mic_preferred_device_;
    bool virtual_mic_override_dirty_ = false;
    vibe::audio::VirtualMicPlaybackPump virtual_mic_pump_ {};
    platf::privacy_curtain::HostPrivacyCurtainController privacy_curtain_ {};
    vibe::vdd::VspVirtualDisplayLifecycleManager vdd_lifecycle_ {};
  };

}  // namespace vibe::coordinator
