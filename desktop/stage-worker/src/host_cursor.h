#pragma once

#include "host_session_display.h"

namespace vibe::host_daemon {
  // Inverse of StreamViewport::pixel_x/y. The pointer belongs to the encoded
  // content rectangle, never the letterbox or a neighbouring desktop.
  inline bool project_cursor(const StreamViewport &v, int x, int y, int32_t &u, int32_t &t) {
    if (v.width < 2 || v.height < 2 || v.content_w <= 0 || v.content_h <= 0 ||
        v.out_w <= 0 || v.out_h <= 0 || x < v.x || y < v.y || x >= v.x + v.width || y >= v.y + v.height) {
      return false;
    }
    auto axis = [](int p, int pixels, int start, int content, int output) {
      return static_cast<int32_t>(std::lround(65535.0 * (start + p * double(content) / (pixels - 1)) / output));
    };
    u = axis(x - v.x, v.width, v.left, v.content_w, v.out_w);
    t = axis(y - v.y, v.height, v.top, v.content_h, v.out_h);
    return true;
  }

  class HostCursor {
  public:
    HostCursor();
    ~HostCursor();
    void attach(uint64_t handle, uint64_t session, const StreamViewport &v, bool input_changed);

  private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
  };
}  // namespace vibe::host_daemon
