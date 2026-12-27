#pragma once

#include "host_video_encoder.h"

namespace vibe::host_daemon {
  class AppleVideoEncoder {
    struct Impl;
    std::unique_ptr<Impl> impl_;

  public:
    AppleVideoEncoder();
    ~AppleVideoEncoder();
    static CapturedDesktopFrame probe_frame();
    bool open(uint32_t w, uint32_t h, uint32_t fps, uint32_t kbps, bool hevc);
    bool set_bitrate(uint32_t kbps) noexcept;
    bool encode(const CapturedDesktopFrame &input, EncodedAccessUnit &output, int64_t pts, bool force_idr);
  };
}  // namespace vibe::host_daemon
