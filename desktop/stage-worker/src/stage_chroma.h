#pragma once

#include <cstdint>

#if defined(VIBE_HAS_FFMPEG) && defined(VIBE_HAS_SDL2)
extern "C" {
  #include <libavcodec/avcodec.h>
  #include <libswscale/swscale.h>
}
#endif

namespace vibe::stage {
  // Bit 57 describes the negotiated stream, independent of the request and
  // the experiment/capability masks. The decoded frame is checked separately.
  constexpr bool plan_uses_yuv444(uint64_t plan) noexcept {
    return (plan & (1ULL << 57)) != 0;
  }

  inline bool desktop_yuv444_supported() noexcept {
#if defined(VIBE_HAS_FFMPEG) && defined(VIBE_HAS_SDL2)
    // Only advertise the native CPU decoder and packed RGB presenter. The
    // usual D3D11 / VideoToolbox paths depend on subsampled video surfaces.
    return avcodec_find_decoder_by_name("h264") && sws_isSupportedInput(AV_PIX_FMT_YUV444P) &&
           sws_isSupportedOutput(AV_PIX_FMT_BGRA);
#else
    return false;
#endif
  }
}
