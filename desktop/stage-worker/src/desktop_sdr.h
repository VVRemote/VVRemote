#pragma once
#if defined(VIBE_HAS_FFMPEG)
extern "C" {
  #include <libavcodec/avcodec.h>
  #include <libswscale/swscale.h>
}

namespace vibe::host_daemon {
  // D3D11, the compute path and the software fallback all send the same
  // SDR desktop. Keep the actual RGB conversion and codec metadata together.
  template<typename FrameOrContext>
  inline void set_desktop_sdr(FrameOrContext &target) noexcept {
    target.colorspace = AVCOL_SPC_BT709;
    target.color_range = AVCOL_RANGE_MPEG;
    target.color_primaries = AVCOL_PRI_BT709;
    target.color_trc = AVCOL_TRC_BT709;
  }

  template<typename FrameOrContext>
  inline void set_desktop_hdr10(FrameOrContext &target) noexcept {
    target.colorspace = AVCOL_SPC_BT2020_NCL;
    target.color_range = AVCOL_RANGE_MPEG;
    target.color_primaries = AVCOL_PRI_BT2020;
    target.color_trc = AVCOL_TRC_SMPTE2084;
  }

  inline bool set_desktop_matrix(SwsContext *ctx) noexcept {
    const int *matrix = sws_getCoefficients(SWS_CS_ITU709);
    // BGRA input uses all 256 levels. YUV uses the video range.
    return ctx && sws_setColorspaceDetails(ctx, matrix, 1, matrix, 0, 0, 1 << 16, 1 << 16) >= 0;
  }
}
#endif
