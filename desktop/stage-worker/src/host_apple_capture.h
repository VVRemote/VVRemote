#pragma once

#include "host_screen_capture.h"

namespace vibe::host_daemon {
  class AppleScreenCapture {
    struct Impl;
    std::unique_ptr<Impl> impl_;

  public:
    AppleScreenCapture();
    ~AppleScreenCapture();
    static bool has_recording_permission() noexcept;
    static std::pair<uint32_t, uint32_t> extent();
    static bool preview(CapturedDesktopFrame &out);
    bool capture(uint32_t display, const StreamViewport &viewport, StreamCaptureOptions options, CapturedDesktopFrame &out);
    void committed() noexcept;
    bool can_publish() const noexcept;
    bool user_stopped() const noexcept;
    void *frame_ready_event() const noexcept;
  };
}  // namespace vibe::host_daemon
