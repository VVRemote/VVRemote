#pragma once

#if defined(VIBE_HAS_FFMPEG)
#include "host_encoder_catalog.h"
#include "host_video_encoder.h"
#include <cstring>

extern "C" {
  #include <libavcodec/avcodec.h>
}

namespace vibe::host_daemon::chroma {
  // A monochrome probe cannot distinguish a true 444 path from one that
  // downsamples to NV12 and then reconstructs three full-sized planes.
  inline CapturedDesktopFrame test_pattern() {
    CapturedDesktopFrame frame {};
    frame.width = 320;
    frame.height = 240;
    frame.stride_bytes = frame.width * 4 + 32;
    frame.bgra_pixels.resize(frame.stride_bytes * frame.height, 127);
    for (unsigned y = 104; y < 136; ++y) {
      for (unsigned x = 144; x < 176; ++x) {
        auto *pixel = frame.bgra_pixels.data() + frame.stride_bytes * y + 4 * x;
        const bool blue = (x + y) % 2 != 0;
        pixel[0] = blue ? 255 : 0;
        pixel[1] = 0;
        pixel[2] = blue ? 0 : 255;
        pixel[3] = 255;
      }
    }
    return frame;
  }

  template<class Check>
  bool decode_idr(const EncodedAccessUnit &au, Check check) {
    if (!au.is_keyframe || !independent_refresh(au.annex_b_bytes, 1)) return false;
    const auto *decoder = avcodec_find_decoder_by_name("h264");
    if (!decoder) return false;
    auto *ctx = avcodec_alloc_context3(decoder);
    auto *frame = av_frame_alloc();
    auto *pkt = av_packet_alloc();
    bool ok = false;
    if (ctx && frame && pkt && av_new_packet(pkt, static_cast<int>(au.annex_b_bytes.size())) >= 0) {
      std::memcpy(pkt->data, au.annex_b_bytes.data(), au.annex_b_bytes.size());
      ctx->thread_count = 1;
      ctx->flags |= AV_CODEC_FLAG_LOW_DELAY;
      ok = avcodec_open2(ctx, decoder, nullptr) == 0 && avcodec_send_packet(ctx, pkt) == 0 &&
           avcodec_receive_frame(ctx, frame) == 0 && check(*frame);
    }
    av_packet_free(&pkt);
    av_frame_free(&frame);
    avcodec_free_context(&ctx);
    return ok;
  }

  inline bool has_full_chroma(const AVFrame &frame) {
    if (frame.width != 320 || frame.height != 240 || frame.format != AV_PIX_FMT_YUV444P ||
        frame.color_range != AVCOL_RANGE_MPEG || frame.colorspace != AVCOL_SPC_BT709 ||
        frame.color_primaries != AVCOL_PRI_BT709 || frame.color_trc != AVCOL_TRC_BT709) return false;
    // Blue minus red in Cb, red minus blue in Cr. The 16x16 interior has
    // 128 pairs and no boundary samples. Both axes alternate every pixel.
    int cb = 0, cr = 0;
    for (int y = 112; y < 128; ++y) {
      for (int x = 152; x < 168; ++x) {
        const int sign = (x + y) % 2 ? 1 : -1;
        cb += sign * frame.data[1][y * frame.linesize[1] + x];
        cr -= sign * frame.data[2][y * frame.linesize[2] + x];
      }
    }
    return cb > 60 * 128 && cr > 60 * 128;
  }

  inline bool probe(HostEncoderSettings settings, bool hardware) {
    settings.avc444 = Avc444Support {!hardware, hardware};
    auto frame = test_pattern();
    HostVideoEncoder encoder;
    if (!encoder.configure(frame.width, frame.height, 60, 20000, false, &frame, 1, settings) ||
        encoder.uses_gpu_input() || encoder.is_hardware_encoder() != hardware) return false;
    EncodedAccessUnit au;
    if (!encoder.encode_bgra_frame(frame, au) || !decode_idr(au, has_full_chroma) ||
        !encoder.encode_bgra_frame(frame, au)) return false;
    encoder.request_idr();
    return encoder.encode_bgra_frame(frame, au) && decode_idr(au, has_full_chroma);
  }
}
#endif
