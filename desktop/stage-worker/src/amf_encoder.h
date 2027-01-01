#pragma once

#if defined(VIBE_HAS_FFMPEG)
#include "encoder_bitrate.h"
#include "host_encoder_settings.h"
#if defined(_WIN32)
#include "encoder_replacement.h"
#endif

extern "C" {
  #include <libavcodec/avcodec.h>
  #include <libavutil/opt.h>
}

namespace vibe::host_daemon {

#if defined(_WIN32)
  inline bool open_amf(AVCodecContext *ctx) {
    // The FFmpeg AMF wrapper also maintains process-wide encoder state.
    static std::mutex opening;
    std::lock_guard lock(opening);
    return avcodec_open2(ctx, ctx->codec, nullptr) >= 0;
  }
  using AmfReplacement = EncoderReplacement<AVCodecContext, open_amf, avcodec_free_context>;
#endif

  // A replacement must honor the same normalized quality and QP settings
  // as the initial session, even when only the congestion target changes.
  inline void configure_amf(AVCodecContext *ctx, const HostEncoderSettings &options,
                            uint32_t w, uint32_t h, int safe_fps, int64_t bps, bool constrained,
                            bool use_hdr10 = false) {
    const bool av1 = ctx->codec_id == AV_CODEC_ID_AV1;
    const bool detail = amf_desktop_detail(av1, w, h, safe_fps, bps);
    if (!detail || av_opt_set(ctx->priv_data, "usage", "lowlatency", 0) < 0) {
      (void) av_opt_set(ctx->priv_data, "usage", "ultralowlatency", 0);
    }
    (void) av_opt_set(ctx->priv_data, "latency", av1 ? "lowest_latency" : "1", 0);
    (void) av_opt_set(ctx->priv_data, "quality", options.amd_quality.c_str(), 0);
    // AMF maps qmin to the intra/inter minima under vbr_latency.
    if (options.qp) ctx->qmin = *options.qp;
    (void) av_opt_set(ctx->priv_data, "async_depth", "1", 0);
    (void) av_opt_set(ctx->priv_data, "preanalysis", "0", 0);
    (void) av_opt_set(ctx->priv_data, "bf", "0", 0);
    (void) av_opt_set(ctx->priv_data, "rc", "vbr_latency", 0);
    if (!av1) {
      (void) av_opt_set_int(ctx->priv_data, "max_au_size",
        std::min<int64_t>(bps * (constrained ? 8 : 16) / 100, 16'000'000), 0);
    }
    if (av1) {
      (void) av_opt_set(ctx->priv_data, "align", "none", 0);
      (void) av_opt_set(ctx->priv_data, "header_insertion_mode", "gop", 0);
    } else if (ctx->codec_id == AV_CODEC_ID_HEVC) {
      (void) av_opt_set(ctx->priv_data, "header_insertion_mode", "idr", 0);
    }
    if (use_hdr10) (void) av_opt_set(ctx->priv_data, "bitdepth", "10", 0);
  }
}
#endif
