#pragma once

#include "host_audio_streamer.h"

#if defined(__OBJC__)
@class SCStream;
@class SCStreamConfiguration;
#endif

namespace vibe::host_daemon::mac_audio {
  // Capture and audio routing have separate owners in the host. The video
  // owner watches enabled() while updating its ScreenCaptureKit configuration.
  [[nodiscard]] bool enabled() noexcept;
  void set_target(HostAudioRoutingTarget mode, uint64_t session) noexcept;
  void run(const std::atomic<bool> &stop, const std::filesystem::path &config_dir, const EncodedAudioPacketCallback &send);
  void stop() noexcept;

#if defined(__OBJC__)
  void configure(SCStreamConfiguration *config) noexcept;
  void attach(SCStream *stream) noexcept;
  void detach(SCStream *stream) noexcept;
#endif
}  // namespace vibe::host_daemon::mac_audio
