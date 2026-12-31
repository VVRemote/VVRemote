#pragma once

#include "host_video_encoder.h"
#include "host_gpu_upload.h"
#include <memory>

namespace vibe::host_daemon {
  // Prepare a replacement while the working encoder still owns its reference
  // chain. The caller commits only if Rust confirms the same live session.
  struct VideoSwitch {
    const CapturedDesktopFrame &source;
    uint32_t features, codec, width, height, fps, kbps;
    bool prefer_hevc, valid_input;
    bool refresh = false;
    std::unique_ptr<HostVideoEncoder> candidate;
    uint32_t recommendation = 0;
    HostEncoderSettings settings {};
#if defined(_WIN32)
    HostGpuUpload *upload = nullptr;
#endif

    static int32_t prepare(void *context, uint64_t plan) noexcept {
      if (!context) return 0;
      auto &request = *static_cast<VideoSwitch *>(context);
      try {
        request.refresh = request.stage(plan);
        return request.refresh ? 1 : 0;
      } catch (...) {
        return 0;
      }
    }

  private:
    bool stage(uint64_t plan) {
      namespace xp = video::experiment;
      const auto target = uint32_t(plan & 255);
      const auto next_codec = uint32_t(plan >> 8) & 255;
      if (next_codec < 1 || next_codec > 3 || (uint32_t(plan >> 16) & 65535) != width ||
          (uint32_t(plan >> 32) & 65535) != height ||
          ((target & xp::fixed_center) && (target & (xp::multi_rect | xp::move_rect | xp::detail_refine))))
        return false;
      if (codec == next_codec && !((features ^ target) & (xp::fused_color | xp::fixed_center))) return true;
      if (!valid_input || source.system_desktop) return false;
      CapturedDesktopFrame input {};
      input.width = source.width;
      input.height = source.height;
      input.experiments = target;
#if defined(_WIN32)
      const auto *prepared = upload ? upload->input(source, settings.adapter_luid) : &source;
      if (!prepared) return false;
      input.gpu_bgra = prepared->gpu_bgra;
      if (!input.gpu_bgra) return false;
#elif defined(__APPLE__)
      input.apple_pixel = source.apple_pixel;
      if (!input.apple_pixel) return false;
#endif
      candidate = std::make_unique<HostVideoEncoder>();
      if (recommendation) candidate->update_bitrate_kbps(recommendation);
      if (!candidate->configure(width, height, fps, kbps, prefer_hevc, &input, next_codec, settings)) return false;
#if defined(__linux__)
      // X11 capture supplies BGRA for both hardware upload and software encoding.
      return candidate->is_open();
#else
      return candidate->uses_gpu_input();
#endif
    }
  };
}
