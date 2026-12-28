#pragma once

#include "host_screen_capture.h"

namespace vibe::host_daemon {
  // One private XCB connection per capture session. Disconnecting also
  // releases the server-side damage object, region and shared pixmap storage.
  class X11Capture {
  public:
    X11Capture();
    ~X11Capture();
    static bool supports_damage() noexcept;
    void bind(std::string output, StreamViewport expected = {});
    bool capture(uint32_t index, const StreamCaptureOptions &options, CapturedDesktopFrame &out);
    void committed() noexcept;
    bool can_publish() noexcept;
    bool owns_input(const CapturedDesktopFrame &frame) noexcept;
    StreamViewport viewport() const noexcept;
    void *ready_event() noexcept;

  private:
    struct Source;
    std::unique_ptr<Source> source_;
    StreamViewport expected_ {};
    std::string output_;
    uint32_t index_ = 0;
    std::chrono::steady_clock::time_point next_open_ {};
  };
}  // namespace vibe::host_daemon
