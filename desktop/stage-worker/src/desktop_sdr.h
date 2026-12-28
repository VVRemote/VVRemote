#pragma once
#if defined(VIBE_HAS_FFMPEG)
extern "C" {
  #include <libavcodec/avcodec.h>
  #include <libavutil/mastering_display_metadata.h>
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

  inline void attach_hdr10_static_metadata(AVFrame &frame) noexcept {
    if (!av_frame_get_side_data(&frame, AV_FRAME_DATA_MASTERING_DISPLAY_METADATA)) {
      if (auto *mdm = av_mastering_display_metadata_create_side_data(&frame)) {
        mdm->display_primaries[0][0] = AVRational {35400, 50000};
        mdm->display_primaries[0][1] = AVRational {14600, 50000};
        mdm->display_primaries[1][0] = AVRational {8500, 50000};
        mdm->display_primaries[1][1] = AVRational {39850, 50000};
        mdm->display_primaries[2][0] = AVRational {6550, 50000};
        mdm->display_primaries[2][1] = AVRational {2300, 50000};
        mdm->white_point[0] = AVRational {15635, 50000};
        mdm->white_point[1] = AVRational {16450, 50000};
        mdm->has_primaries = 1;
        mdm->max_luminance = AVRational {1000, 1};
        mdm->min_luminance = AVRational {50, 10000};
        mdm->has_luminance = 1;
      }
    }
    if (!av_frame_get_side_data(&frame, AV_FRAME_DATA_CONTENT_LIGHT_LEVEL)) {
      if (auto *cll = av_content_light_metadata_create_side_data(&frame)) {
        cll->MaxCLL = 1000;
        cll->MaxFALL = 400;
      }
    }
  }

  inline bool set_desktop_matrix(SwsContext *ctx) noexcept {
    const int *matrix = sws_getCoefficients(SWS_CS_ITU709);
    // BGRA input uses all 256 levels. YUV uses the video range.
    return ctx && sws_setColorspaceDetails(ctx, matrix, 1, matrix, 0, 0, 1 << 16, 1 << 16) >= 0;
  }
}
#endif
