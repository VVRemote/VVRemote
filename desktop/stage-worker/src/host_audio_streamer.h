/**
 * @file desktop/stage-worker/src/host_audio_streamer.h
 * @brief Low-latency 48 kHz Opus host audio capture, 4-tier Windows virtual sink / zero-soundcard
 *        rescue, upstream Process-Loopback capture (`PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE`),
 *        crash-safe physical speaker mute (`host_audio_recovery.json`), and Privacy Screen interlock.
 */
#pragma once

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <functional>
#include <memory>
#include <string>
#include <vector>

namespace vibe::host_daemon {

  struct HostAudioEnvironmentProbe {
    bool supported_os = false;
    uint32_t physical_render_count = 0U;
    bool virtual_sink_installed = false;
    std::string virtual_sink_name;
  };

  [[nodiscard]] HostAudioEnvironmentProbe probe_host_audio_environment() noexcept;

  enum class HostAudioRoutingTarget : uint8_t {
    /// No active session and no mute hold: restore physical speakers & default roles, stop capture.
    StandbyRestore = 0,
    /// Disconnected while Privacy Screen is locked or during controller-only reconnect grace:
    /// pause Opus capture/TX to save CPU, but keep physical host speakers muted.
    HoldHostMuteOnly = 1,
    /// Active session in "Controller Only" mode (or locked by Privacy Screen):
    /// silence physical speakers (virtual sink + endpoint mute) and stream 48 kHz Opus to controller.
    ActiveControllerOnly = 2,
    /// Active session in "Host Only" mode:
    /// restore physical speakers unmuted and pause downlink Opus streaming.
    ActiveHostOnly = 3,
    /// Active session in "Both" mode:
    /// keep physical speakers unmuted (or activate virtual sink if 0 physical soundcards exist)
    /// and stream 48 kHz Opus to controller simultaneously.
    ActiveBoth = 4,
  };

  /// Pure deterministic policy helper resolving the desired host audio target from live session state.
  [[nodiscard]] inline HostAudioRoutingTarget resolve_host_audio_routing_target(
    bool is_session_owner,
    bool stream_audio_enabled,
    uint64_t active_media_session_id,
    bool privacy_screen_locked,
    bool retain_display_across_disconnect,
    int active_audio_output_mode,
    int retained_audio_output_mode,
    bool host_speakers_muted = true
  ) noexcept {
    if (!is_session_owner) {
      return HostAudioRoutingTarget::StandbyRestore;
    }
    if (active_media_session_id != 0U) {
      if (privacy_screen_locked) {
        return stream_audio_enabled
          ? HostAudioRoutingTarget::ActiveControllerOnly
          : HostAudioRoutingTarget::HoldHostMuteOnly;
      }
      if (active_audio_output_mode < 0 || active_audio_output_mode > 2) {
        return HostAudioRoutingTarget::StandbyRestore;
      }
      if (!stream_audio_enabled || active_audio_output_mode == 1) {
        return HostAudioRoutingTarget::ActiveHostOnly;
      }
      if (active_audio_output_mode == 2 || !host_speakers_muted) {
        return HostAudioRoutingTarget::ActiveBoth;
      }
      return HostAudioRoutingTarget::ActiveControllerOnly;
    }
    if (retain_display_across_disconnect &&
        (privacy_screen_locked ||
         (stream_audio_enabled && host_speakers_muted && retained_audio_output_mode == 0))) {
      return HostAudioRoutingTarget::HoldHostMuteOnly;
    }
    return HostAudioRoutingTarget::StandbyRestore;
  }

  using EncodedAudioPacketCallback = std::function<void(
    uint16_t channels_mask,
    uint16_t rms_energy_q15,
    uint32_t frame_duration_us,
    const uint8_t *opus_data,
    std::size_t opus_len
  )>;

  /// 48 kHz stereo FFmpeg Opus encoder (`libopus` low-delay or native `opus` fallback).
  class HostOpusAudioEncoder {
  public:
    HostOpusAudioEncoder();
    ~HostOpusAudioEncoder();

    HostOpusAudioEncoder(const HostOpusAudioEncoder &) = delete;
    HostOpusAudioEncoder &operator=(const HostOpusAudioEncoder &) = delete;

    bool encode_interleaved_stereo_f32(
      const float *interleaved_stereo,
      std::size_t stereo_frames,
      const EncodedAudioPacketCallback &on_packet
    );

    void reset() noexcept;
    /// Zero when the platform lacks a capture backend or a working stereo Opus encoder.
    [[nodiscard]] static uint32_t probe_frame_duration_us();
    [[nodiscard]] uint32_t frame_samples() const noexcept;

  private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
  };

  /// Dedicated background host audio capture, virtual-sink rescue, and physical mute supervisor.
  class HostAudioStreamer {
  public:
    HostAudioStreamer(
      std::filesystem::path config_dir,
      EncodedAudioPacketCallback send_cb
    );
    ~HostAudioStreamer();

    HostAudioStreamer(const HostAudioStreamer &) = delete;
    HostAudioStreamer &operator=(const HostAudioStreamer &) = delete;

    void set_target(HostAudioRoutingTarget target, uint64_t session = 0, bool owner = true) noexcept;
    void stop_and_restore() noexcept;

  private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
  };

}  // namespace vibe::host_daemon
