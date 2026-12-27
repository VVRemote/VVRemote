#pragma once
#if defined(__APPLE__) && defined(VIBE_HAS_FFMPEG)
  #include <VideoToolbox/VTDecompressionSession.h>
extern "C" {
  #include <libavcodec/avcodec.h>
}

namespace vibe::stage {
  // Check the exact FFmpeg decoder as well as the hardware. In particular,
  // libdav1d being present does not imply hardware AV1 decode on this Mac.
  inline bool videotoolbox_supported(const AVCodec *codec) {
    if (!codec) {
      return false;
    }
    CMVideoCodecType type;
    switch (codec->id) {
      case AV_CODEC_ID_H264:
        type = kCMVideoCodecType_H264;
        break;
      case AV_CODEC_ID_HEVC:
        type = kCMVideoCodecType_HEVC;
        break;
      case AV_CODEC_ID_AV1:
        type = kCMVideoCodecType_AV1;
        break;
      default:
        return false;
    }
    for (int i = 0; const auto *config = avcodec_get_hw_config(codec, i); ++i) {
      if (config->device_type == AV_HWDEVICE_TYPE_VIDEOTOOLBOX &&
          config->pix_fmt == AV_PIX_FMT_VIDEOTOOLBOX &&
          (config->methods & AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX)) {
        return VTIsHardwareDecodeSupported(type);
      }
    }
    return false;
  }
}  // namespace vibe::stage
#endif
