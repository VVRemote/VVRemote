/**
 * @file src/vibe_quic/vibe_quic_runtime.h
 * @brief Vibepollo VSP/1 v1.2 Single-Port QUIC Server Runtime (`47999/udp`) with `std::shared_mutex`
 *        in-flight FFI drain safety, lock-free external callback ordering, live Ed25519 key
 *        revocation, Quick-Sidebar privacy-curtain toggle drain, active/last client Ed25519 identity
 *        inspection, clean-room Rust `RFC 6887 PCP v2 -> RFC 6886 NAT-PMP -> UPnP-IGD` gateway
 *        port-mapper FFI, and `250 ms` Route A+ EasyTier pipe / relay circuit-breaker sync (< 250 lines).
 *
 * Transport & Concurrency Architecture:
 *  - **Single-Port `47999` ALPN + STUN Demux**: One `quinn` endpoint (`"vibe-pair/1"` / `"vibe-stream/1"`) carries
 *    mTLS Ed25519 control/reconfigure streams, Track-A `VVF1` (`24 B`) anchor uni-streams, low-priority
 *    `vsp.file.v1` streams (`prio = -50`), Track-B `0x01` (`24 B`, `k <= 64`) RS-FEC datagrams,
 *    spatial Opus audio, `"VM"` G.711 mu-law / Opus uplink mic, input/touch/IME, and `0x08` probes.
 *  - **Relay Circuit-Breaker**: `tick()` syncs `EasyTierRuntimeSnapshot::min_peer_route_cost` into
 *    `vibe_server_update_route_cost()`; when `route_cost >= 2` (relay fallback), `vibe-quic-core`
 *    sheds unapproved high-bitrate video shards until the client authorizes a relay bitrate cap.
 *  - **`ffi_rw_mutex_` Ordering**: Every FFI read/send acquires `std::shared_lock<std::shared_mutex>`,
 *    whereas `stop()` acquires `std::unique_lock` to drain 100% of concurrent FFI calls before
 *    `vibe_server_stop()`. `tick()` unlocks `ffi_rw_mutex_` **before** invoking `on_ime_utf8` or
 *    `on_uplink_mic*` so re-entrant runtime calls from user callbacks can never deadlock.
 */
#pragma once

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <functional>
#include <memory>
#include <optional>
#include <shared_mutex>
#include <string>
#include <utility>
#include <vector>

#include "../vibe_abr/vibe_target_abr.h"
#include "../vibe_telemetry/vibe_e2e_observability.h"
#include "../vsp_network_policy.h"
#include "vibe_quic_ffi.h"

namespace vibe::quic {

  inline constexpr uint16_t DEFAULT_VSP_QUIC_UDP_PORT = policy::kDefaultVspQuicUdpPort;

  struct VspServerConfig {
    std::string bind_address {policy::kDefaultVspQuicBindAddress};
    std::string host_name {policy::kDefaultVspHostDisplayName};
    std::string identity_pkcs8_hex;
    std::filesystem::path identity_pkcs8_path;
    std::vector<std::string> authorized_ed25519_keys;
    uint32_t default_target_max_bitrate_kbps = policy::kDefaultTargetMaxBitrateKbps;
    uint32_t default_min_floor_bitrate_kbps = policy::kDefaultRuntimeFloorBitrateKbps;
    uint32_t default_fps_x100 = policy::kDefaultFpsX100;
    bool managed_enrollment = false;
  };

  struct UplinkMicPacket {
    VibeCUplinkMicInfo info {};
    std::vector<uint8_t> opus_payload;
    uint64_t session_id = 0;
  };

  struct ImeEventPacket {
    VibeCImeEvent meta {};
    std::string text_utf8;
  };

  struct KeyStateSyncPacket {
    VibeCKeyStateSync meta {};
    std::vector<uint32_t> pressed_vk_codes;
  };

  struct TouchFramePacket {
    VibeCTouchFrameInfo info {};
    std::vector<VibeCTouchContact> contacts;
  };

  /// 1:1 mirror of `vibe_server_active_client_ed25519_hex`:
  /// - `connected == true` (`rc == 1`): `ed25519_pubkey_hex` holds the active client's 64-hex key;
  /// - `connected == false` (`rc == 0`): `ed25519_pubkey_hex` retains the last disconnected client's
  ///   64-hex key (or empty if no client has connected yet) alongside `last_disconnect_was_graceful`.
  struct ActiveClientEd25519Status {
    bool ffi_supported = false;
    bool connected = false;
    bool last_disconnect_was_graceful = false;
    std::string ed25519_pubkey_hex;
  };

  class VspServerRuntime {
  public:
    using UnicodeInjectCallback = std::function<void(const std::string &)>;
    using UplinkMicCallback = std::function<void(const VibeCUplinkMicInfo &)>;
    using UplinkMicPacketCallback = std::function<void(const UplinkMicPacket &)>;

    [[nodiscard]] static constexpr bool is_ffi_linked() noexcept {
#if defined(VIBE_WITH_VSP_QUIC_FFI) || defined(VIBE_WITH_EASYTIER_FFI)
      return true;
#else
      return false;
#endif
    }

    static bool start_gateway_port_mapper(
      uint16_t udp_port,
      uint32_t lease_secs = policy::kDefaultGatewayPortMapLeaseSec
    ) noexcept;

    static bool stop_gateway_port_mapper() noexcept;

    static bool set_manual_wan_endpoint(
      const std::string &host,
      uint16_t external_port,
      uint16_t fallback_internal_port
    ) noexcept;

    [[nodiscard]] static std::string query_mapped_wan_endpoint() noexcept;

    explicit VspServerRuntime(VspServerConfig cfg);
    ~VspServerRuntime();

    VspServerRuntime(const VspServerRuntime &) = delete;
    VspServerRuntime &operator=(const VspServerRuntime &) = delete;

    bool start(bool encoder_manages_ltr_slots = false);
    void stop() noexcept;

    [[nodiscard]] bool is_running() const noexcept {
      return server_handle_.load(std::memory_order_acquire) != 0;
    }

    [[nodiscard]] uint64_t raw_server_handle() const noexcept {
      return server_handle_.load(std::memory_order_acquire);
    }

    [[nodiscard]] uint16_t bound_port() const noexcept {
      return bound_port_.load(std::memory_order_acquire);
    }

    [[nodiscard]] const std::string &host_ed25519_pubkey_hex() const noexcept {
      return host_ed25519_hex_;
    }

    bool authorize_ed25519_key(const std::string &key_line, uint32_t permissions_mask = VSP_PERM_ALL_DEFAULT) noexcept;
    bool clear_authorized_ed25519_keys() noexcept;
    bool arm_enrollment_token(const std::string &token_or_pin) noexcept;
    std::optional<std::string> arm_one_time_enrollment_uri(const std::string &host_override = {}) noexcept;

    void update_peer_route_cost(uint8_t route_cost) noexcept;
    void set_desktop_idle(bool is_idle) noexcept;
    [[nodiscard]] uint32_t relay_dropped_video_shards() const noexcept;
    [[nodiscard]] uint32_t active_client_permissions() const noexcept;
    [[nodiscard]] ActiveClientEd25519Status query_active_client_ed25519() const noexcept;
    [[nodiscard]] std::pair<int32_t, int32_t> latest_pointer_delta() const noexcept;
    [[nodiscard]] std::pair<int32_t, int32_t> take_pointer_delta_track(uint8_t track_id) const noexcept;

    std::optional<VibeCServerInputEvent> pop_input_event() noexcept;
    std::optional<VibeCServerGamepadEvent> pop_gamepad_event() noexcept;
    std::optional<VibeCReconfigureEvent> pop_reconfigure_event() noexcept;
    std::optional<bool> pop_privacy_curtain_event() noexcept;
    [[nodiscard]] bool is_privacy_screen_locked() const noexcept;
    void clear_privacy_screen_lock() noexcept;
    std::optional<KeyStateSyncPacket> pop_key_sync() noexcept;
    std::optional<TouchFramePacket> pop_touch_frame() noexcept;
    std::optional<ImeEventPacket> pop_ime_event() noexcept;

    bool push_cursor_shape(
      uint64_t shape_hash, uint32_t standard_kind, bool visible,
      uint32_t width, uint32_t height, int32_t hotspot_x, int32_t hotspot_y,
      const uint8_t *rgba_ptr, std::size_t rgba_len
    ) noexcept;

    void publish_presence_change(uint32_t event_kind) noexcept;

    [[nodiscard]] bool is_wire_observability_enabled() const noexcept;
    bool set_observability(bool enable_wire_timestamps, uint32_t sample_interval_frames = 1) noexcept;

    bool set_encoder_ltr_slots(uint8_t max_ltr_slots) noexcept;

    int send_video_frame_packetized(
      uint8_t track_id, uint32_t frame_id, uint8_t frame_flags, uint8_t fec_pct,
      const uint8_t *frame_ptr, std::size_t frame_len
    ) noexcept;

    int send_video_frame_packetized_ex(
      uint8_t track_id, uint32_t frame_id, uint8_t frame_flags,
      std::optional<uint8_t> explicit_ref_slot, uint8_t fec_pct, uint8_t min_parity_shards,
      const uint8_t *frame_ptr, std::size_t frame_len,
      const vibe::telemetry::HostFrameStageTimings *stage_timings = nullptr
    ) noexcept;

    int send_video_frame_packetized_ltr(
      uint8_t track_id, uint32_t frame_id, uint8_t frame_flags,
      std::optional<uint8_t> explicit_mark_slot, std::optional<uint8_t> explicit_ref_slot,
      uint8_t fec_pct, uint8_t min_parity_shards,
      const uint8_t *frame_ptr, std::size_t frame_len,
      const vibe::telemetry::HostFrameStageTimings *stage_timings = nullptr
    ) noexcept;

    int send_video_datagram_shard(
      uint32_t frame_id, uint16_t shard_idx, uint16_t data_shards,
      uint8_t flags, bool mark_as_ltr, const uint8_t *payload, std::size_t len,
      const vibe::telemetry::HostFrameStageTimings *stage_timings = nullptr
    ) noexcept;

    int64_t send_spatial_audio_frame(
      uint16_t channels_mask, uint16_t rms_energy_q15, uint32_t frame_duration_us,
      int16_t azimuth_cdeg, int16_t elevation_cdeg, bool has_spatial_object,
      const uint8_t *opus_payload, std::size_t opus_len
    ) noexcept;

    std::optional<UplinkMicPacket> pop_uplink_mic() noexcept;
    std::optional<VibeCUplinkMicInfo> pop_uplink_mic_info() noexcept;

    [[nodiscard]] uint8_t latest_recommended_fec_pct() const noexcept {
      return latest_fec_pct_.load(std::memory_order_relaxed);
    }

    vibe::abr::EncoderReconfigureDirective tick(
      uint64_t now_us,
      const UnicodeInjectCallback &on_ime_utf8 = nullptr,
      const UplinkMicCallback &on_uplink_mic = nullptr,
      const UplinkMicPacketCallback &on_uplink_mic_packet = nullptr
    );

  private:
    static std::optional<ImeEventPacket> pop_ime_event_unlocked(uint64_t srv) noexcept;
    static std::optional<UplinkMicPacket> pop_uplink_mic_unlocked(uint64_t srv) noexcept;

    mutable std::shared_mutex ffi_rw_mutex_;
    VspServerConfig cfg_;
    uint64_t identity_handle_ = 0;
    std::atomic<uint64_t> server_handle_ {0};
    std::atomic<uint64_t> bound_pipe_handle_ {0};
    std::atomic<uint64_t> last_easytier_sync_us_ {0};
    std::atomic<uint16_t> bound_port_ {0};
    std::atomic<uint8_t> latest_fec_pct_ {policy::kInitialStartupFecPct};
    std::string host_ed25519_hex_;
    vibe::abr::TargetAbrCoordinator abr_coordinator_;
  };

}  // namespace vibe::quic
