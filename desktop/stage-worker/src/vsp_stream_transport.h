/**
 * @file desktop/stage-worker/src/vsp_stream_transport.h
 * @brief Zero-copy VSP/1 (`vibe-quic-core` C-ABI) media & input transport adapter for `vv-stage-worker`
 *        (`unified-desktop-ui-fusion-architecture.md` §3.2, §5.3, §5.4).
 *
 * The live frame arena is reference counted, padded for FFmpeg and reused
 * once the decoder releases it. Rust has already separated the wire TLVs.
 * Test-only borrowed slices are valid only for the synchronous callback.
 */
#pragma once
#include "stage_display_pixels.h"
#include "stage_p2p_diagnostics.h"
#include "stage_preferences.h"

#include <chrono>
#include <cstddef>
#include <cstdint>
#include <functional>
#include <future>
#include <span>
#include <string>
#include <string_view>
#include <vector>

#include "../../../server/Vibepollo/src/vibe_quic/vibe_quic_ffi.h"

struct AVBufferPool;
struct AVBufferRef;

namespace vibe::stage {

  /// Contiguous frame slice with optional FFmpeg-owned padded storage.
  struct VibeCSliceView {
    const uint8_t *data = nullptr;
    std::size_t len = 0;
    uint32_t frame_id = 0;
    uint8_t track_id = 0;
    uint8_t frame_flags = 0;
    int8_t ltr_slot = -1;
    // A borrowed reference; the decoder takes a ref for asynchronous use.
    AVBufferRef *buffer = nullptr;
    uint64_t performance_plan = 0;
    uint64_t client_handle = 0; // Owner of the packet, including delayed decoder output.
  };

  enum class SidebandHdrKind : uint8_t {
    None = 0,
    Hdr10Static = 1,
    Hdr10PlusItuT35 = 2,
    DolbyVisionRpu = 3,
  };

  struct VideoSidebandMetadata {
    SidebandHdrKind kind = SidebandHdrKind::None;
    uint16_t max_content_light_level_nits = 0;
    uint16_t max_frame_average_light_level_nits = 0;
    std::span<const uint8_t> dynamic_payload {};
  };

  struct StageLaunchConfig {
    std::string target_endpoint;
    std::string client_ed25519_pubkey_hex;
    std::string client_pkcs8_hex;
    std::string pinned_server_ed25519_hex;
    uint32_t app_id = 1;
    uint32_t width = 2560;
    uint32_t height = 1440;
    uint32_t fps_x100 = 12000;
    uint32_t target_max_bitrate_kbps = 80000;
    uint32_t display_index = 0;
    DisplayPixels monitor;
    bool enable_hdr10 = false;
    bool enable_duplex_mic = false;
    bool target_supports_vsp1 = true;
    std::string easytier_pipe_json;
    StagePreferences preferences;
    bool session_control = false;  // Local workbench pipe only.

    void set_monitor(DisplayPixels pixels) {
      monitor = pixels.stream_size();
      if (preferences.resolution == "native" && monitor.valid()) {
        width = monitor.width;
        height = monitor.height;
      }
    }
  };

  enum class TransportProtocolMode : uint8_t {
    Disconnected = 0,
    Vsp1QuicNative = 1,
  };

  using ZeroCopyPacketSink = std::function<int(const VibeCSliceView &packet_view)>;
  using HdrMetadataSink = std::function<void(const VideoSidebandMetadata &hdr_meta)>;
  using ConnectProgressCallback = std::function<void(std::string_view phase, uint64_t elapsed_ms)>;

  class VspStreamTransport {
  public:
    VspStreamTransport() = default;
    ~VspStreamTransport() {
      teardown();
    }

    VspStreamTransport(const VspStreamTransport &) = delete;
    VspStreamTransport &operator=(const VspStreamTransport &) = delete;

    void set_video_sinks(ZeroCopyPacketSink packet_sink, HdrMetadataSink hdr_sink) {
      packet_sink_ = std::move(packet_sink);
      hdr_sink_ = std::move(hdr_sink);
    }

    void set_connect_progress_callback(ConnectProgressCallback cb) {
      progress_cb_ = std::move(cb);
    }

    [[nodiscard]] const P2pStartupDiagnostic &last_p2p_diagnostic() const noexcept {
      return last_p2p_diagnostic_;
    }

    void set_last_p2p_diagnostic(const P2pStartupDiagnostic &diag) noexcept {
      last_p2p_diagnostic_ = diag;
    }

    /**
     * @brief Validates launch invariants and establishes a VSP/1 transport.
     * @return `0` on success, `-403` on security pin violation / forbidden downgrade, `-409` on self-loopback,
     *         or `-22` (`VIBE_ERR_EINVAL`) on malformed parameters.
     */
    [[nodiscard]] int connect_preflight_and_start(const StageLaunchConfig &cfg, bool live_network_connect = false);

    /**
     * @brief Zero-copy Annex-B + trailing `VideoSidebandTlv` splitter and decoder submission bridge.
     *        Guaranteed to pass a direct pointer into `raw_wire_frame` with **zero** heap copies of the
     *        video bitstream (`packet_view.data == raw_wire_frame.data()`).
     */
    [[nodiscard]] int ingest_reassembled_frame_zero_copy(
      uint8_t track_id,
      uint32_t frame_id,
      uint8_t frame_flags,
      int8_t ltr_slot,
      std::span<const uint8_t> raw_wire_frame
    );

    static constexpr int VideoRepairNeeded = 2;

    /**
     * @brief Polls one reassembled video access unit from `vibe_client_pop_video_frame` into the reusable
     *        padded buffer. Feedback follows the actual decoder output PTS.
     * @return VideoRepairNeeded on a rejected picture, 1 if ingested, 0 if idle,
     *         negative for transport or terminal local errors.
     */
    [[nodiscard]] int pump_live_video_and_telemetry_once();

    /// Submits relative/absolute pointer, high-resolution 120-unit wheel, and PS/2-clean VK key edges.
    [[nodiscard]] int send_pointer_key_wheel(
      uint8_t track_id,
      uint32_t seq,
      int32_t x_or_dx,
      int32_t y_or_dy,
      uint8_t pointer_mode_flags,
      int16_t wheel_v_120,
      int16_t wheel_h_120,
      uint32_t button_flags,
      bool has_key_edge,
      bool edge_is_down,
      uint8_t edge_gen,
      uint16_t edge_vk_code
    ) noexcept;

    /// Computes zero-reorder low-latency SPS VUI parameters (`num_reorder_frames = 0`).
    [[nodiscard]] static VibeCSpsVuiLowLatencyParams compute_zero_reorder_sps_vui(uint32_t active_ltr_slots) noexcept;

    /// Dynamic in-session video reconfiguration (`Resolution / FPS / Bitrate / HDR10`) from `ImGuiStageHud`.
    [[nodiscard]] int reconfigure_live_video(
      uint32_t width,
      uint32_t height,
      uint32_t fps_x100,
      uint32_t bitrate_kbps,
      bool enable_hdr10
    ) noexcept;

    /// Remote host physical Privacy Curtain toggle (`VSP_NOTICE_SET_PRIVACY_CURTAIN = 7`).
    [[nodiscard]] int set_remote_privacy_curtain(bool enabled) noexcept;

    /// Remote host persistent Privacy Screen toggle (`FRAME_PRIVACY_SCREEN_MODE = 0x23`).
    [[nodiscard]] int set_remote_privacy_screen(bool enabled, bool restore_curtain) noexcept;

    /// Remote host live audio output mode switch (`0` = controller, `1` = host, `2` = both).
    [[nodiscard]] int set_remote_audio_output_mode(uint32_t mode) noexcept;

    struct ReconnectAttemptOutcome {
      uint64_t client_handle = 0;
      uint64_t plan = 0;
      uint32_t target_bitrate_kbps = 0;
      uint32_t width = 0;
      uint32_t height = 0;
      uint32_t fps_x100 = 0;
      int err_code = VIBE_ERR_EINVAL;
      P2pStartupDiagnostic p2p_diagnostic {};
    };

    /// Drops the dead QUIC session handle without sending `NOTICE_CLIENT_TEARDOWN`, preserving identity.
    void drop_client_for_reconnect() noexcept;

    /// Launches a non-blocking reconnect attempt using the retained client Ed25519 identity.
    [[nodiscard]] std::future<ReconnectAttemptOutcome> start_async_reconnect(
      const StageLaunchConfig &base_cfg,
      const StagePreferences &live_prefs,
      DisplayPixels monitor = {}
    ) const;

    /// Adopts a newly connected session handle returned by `start_async_reconnect`.
    void adopt_reconnected_client(const ReconnectAttemptOutcome &outcome) noexcept;

    /// Duplex microphone uplink sender with explicit Opus vs `"VM"` G.711 mu-law flag disambiguation.
    [[nodiscard]] int send_duplex_mic_frame(
      uint16_t mic_seq,
      bool hw_aec_active,
      bool vad_speech,
      bool is_g711_vm_fallback,
      uint32_t render_ref_seq,
      uint32_t echo_delay_us,
      std::span<const uint8_t> encoded_payload
    ) noexcept;

    /// Non-blocking path handover notification (matches Android/Apple VSP/1 migration path).
    [[nodiscard]] int notify_path_handover(
      uint64_t generation,
      uint32_t epoch,
      const char *new_addr = nullptr
    ) noexcept {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
      if (client_handle_ != 0U) {
        return vibe_client_notify_path_handover_ex(client_handle_, generation, epoch, new_addr);
      }
#else
      (void)generation;
      (void)epoch;
      (void)new_addr;
#endif
      return -1;
    }

    /// Rate-limited path handover notification on link stall (2s cooldown).
    [[nodiscard]] int notify_path_handover_if_due() noexcept {
      const auto now = std::chrono::steady_clock::now();
      if (last_handover_at_ != std::chrono::steady_clock::time_point {} &&
          now - last_handover_at_ < std::chrono::seconds(2)) {
        return 0;
      }
      last_handover_at_ = now;
      return notify_path_handover(++handover_generation_, ++handover_epoch_);
    }

    /// Sends graceful `VSP_NOTICE_CLIENT_TEARDOWN (5)` and releases client handles.
    void teardown() noexcept;

    /// Releases client handles without sending `VSP_NOTICE_CLIENT_TEARDOWN` (used on network timeout).
    void teardown_abrupt() noexcept;

    [[nodiscard]] uint64_t performance_plan() const noexcept { return plan_; }
    void set_relay_grant(bool granted) noexcept { relay_granted_ = granted; }
    bool relay_granted() const noexcept { return relay_granted_; }
    [[nodiscard]] uint64_t raw_client_handle() const noexcept {
      return client_handle_;
    }

    [[nodiscard]] int send_ime_utf8_commit(const char *utf8_text) noexcept;
    [[nodiscard]] int send_key_all_up(uint32_t sync_seq) noexcept;
    [[nodiscard]] int send_gamepad_state(
      uint8_t controller_id,
      uint32_t seq,
      uint32_t button_flags,
      uint8_t lt,
      uint8_t rt,
      int16_t lx,
      int16_t ly,
      int16_t rx,
      int16_t ry
    ) noexcept;

    [[nodiscard]] TransportProtocolMode mode() const noexcept {
      return mode_;
    }

    [[nodiscard]] uint64_t zero_copy_frames_submitted() const noexcept {
      return zero_copy_frames_submitted_;
    }

    [[nodiscard]] bool remote_privacy_curtain_enabled() const noexcept {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
      if (client_handle_) {
        const auto status = vibe_client_host_display_mode(client_handle_);
        if (status & VSP_HOST_CURTAIN_REPORTED) return (status & VSP_HOST_CURTAIN_VISIBLE) != 0;
      }
#endif
      return remote_privacy_curtain_enabled_;
    }

    [[nodiscard]] bool remote_privacy_screen_enabled() const noexcept {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
      if (client_handle_) return (vibe_client_host_display_mode(client_handle_) & VSP_HOST_PRIVACY_LOCKED) != 0;
#endif
      return remote_privacy_screen_enabled_;
    }

    void startup_privacy_released() noexcept {
      remote_privacy_screen_enabled_ = remote_privacy_curtain_enabled_ = false;
    }

    [[nodiscard]] uint64_t plan() const noexcept { return plan_; }
    void set_plan(uint64_t plan) noexcept { plan_ = plan; }
    [[nodiscard]] uint32_t active_width() const noexcept { return active_width_; }
    [[nodiscard]] uint32_t active_height() const noexcept { return active_height_; }
    [[nodiscard]] uint32_t active_fps_x100() const noexcept { return active_fps_x100_; }
    [[nodiscard]] uint32_t active_target_bitrate_kbps() const noexcept {
      return active_bitrate_kbps_;
    }

  private:
    TransportProtocolMode mode_ = TransportProtocolMode::Disconnected;
    uint64_t identity_handle_ = 0;
    uint64_t client_handle_ = 0;
    uint64_t stage_easytier_pipe_handle_ = 0;
    uint64_t plan_ = 0;
    uint64_t zero_copy_frames_submitted_ = 0;
    uint32_t active_width_ = 0;
    uint32_t active_height_ = 0;
    uint32_t active_fps_x100_ = 0;
    uint32_t active_bitrate_kbps_ = 0;
    bool active_hdr10_ = false;
    bool relay_granted_ = false;
    bool remote_privacy_curtain_enabled_ = false;
    bool remote_privacy_screen_enabled_ = false;
    AVBufferPool *video_pool_ = nullptr;
    AVBufferRef *receive_buffer_ = nullptr;
    std::vector<uint8_t> rx_frame_arena_;
    ZeroCopyPacketSink packet_sink_;
    HdrMetadataSink hdr_sink_;
    ConnectProgressCallback progress_cb_;
    P2pStartupDiagnostic last_p2p_diagnostic_ {};
    uint64_t handover_generation_ = 0;
    uint32_t handover_epoch_ = 0;
    std::chrono::steady_clock::time_point last_handover_at_ {};

    void teardown_impl(bool abrupt) noexcept;
  };

  /**
   * @brief Appends a canonical trailing `VideoSidebandTlv` (`magic = "VSB1"`) for unit/contract testing
   *        and host-to-stage sideband framing verification.
   */
  std::vector<uint8_t> build_frame_with_hdr_sideband_tlv(
    std::span<const uint8_t> annex_b_bitstream,
    SidebandHdrKind kind,
    uint16_t max_cll_nits,
    uint16_t max_fall_nits,
    std::span<const uint8_t> dynamic_payload
  );

}  // namespace vibe::stage
