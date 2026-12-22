#pragma once
#include "d3d11_spatial.h"
#include "host_screen_capture.h"

namespace vibe::host_daemon {
  class SpatialInput {
    CapturedDesktopFrame coded_;
#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
    video::SpatialTexture output_;
    video::SpatialFilter filter_;
#endif
    struct Axis {
      struct Point {
        unsigned a, b, t;
      };
      struct Tap {
        Point first, second;
        unsigned mix, weight;
      };
      video::SpatialAxis spec {};
      std::vector<Tap> table;
      void set(video::SpatialAxis next);
    } x_, y_;
    bool cpu(const CapturedDesktopFrame &frame, video::SpatialAxis x, video::SpatialAxis y);

  public:
    // Output storage lives until the next call. No whole-frame readback
    // when the source is already on the capture adapter.
    const CapturedDesktopFrame *map(const CapturedDesktopFrame &frame, unsigned width, unsigned height);
  };
} // namespace vibe::host_daemon
