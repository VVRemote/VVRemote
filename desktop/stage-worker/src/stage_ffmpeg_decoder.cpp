/**
 * @file desktop/stage-worker/src/stage_ffmpeg_decoder.cpp
 * @brief Implementation of `StageFfmpegVideoDecoder` and `StageFfmpegAudioDecoder`.
 */
#include "stage_ffmpeg_decoder.h"
#include "stage_chroma.h"
#include "stage_decode_recovery.h"
#include "stage_videotoolbox.h"
#include "d3d11_video.h"
#include "fixed_center.h"
#include "performance_features.h"

#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <cstring>

#if defined(VIBE_HAS_FFMPEG)
extern "C" {
  #include <libavcodec/avcodec.h>
  #include <libavutil/channel_layout.h>
  #include <libavutil/hwcontext.h>
  #include <libavutil/imgutils.h>
  #include <libswscale/swscale.h>
}
#endif

namespace vibe::stage {

  namespace {

    uint64_t now_steady_us() noexcept {
      using namespace std::chrono;
      return static_cast<uint64_t>(
        duration_cast<microseconds>(steady_clock::now().time_since_epoch()).count()
      );
    }

#if defined(VIBE_HAS_FFMPEG)
    AVCodecID sniff_annex_b_codec(const uint8_t *data, std::size_t len, AVCodecID current_id) noexcept {
      if (data == nullptr || len < 5U) {
        return current_id != AV_CODEC_ID_NONE ? current_id : AV_CODEC_ID_H264;
      }
      for (std::size_t i = 0; i + 4U < std::min<std::size_t>(len, 256U); ++i) {
        std::size_t nal_off = 0;
        if (data[i] == 0x00 && data[i + 1U] == 0x00 && data[i + 2U] == 0x01) {
          nal_off = i + 3U;
        } else if (i + 5U < len && data[i] == 0x00 && data[i + 1U] == 0x00 &&
                   data[i + 2U] == 0x00 && data[i + 3U] == 0x01) {
          nal_off = i + 4U;
        }
        if (nal_off > 0U && nal_off < len) {
          const uint8_t hdr = data[nal_off];
          const uint8_t h264_type = hdr & 0x1FU;
          const uint8_t hevc_type = (hdr >> 1U) & 0x3FU;
          if ((hdr & 0x80U) == 0U && (hevc_type == 32U || hevc_type == 33U || hevc_type == 34U) &&
              h264_type != 7U && h264_type != 8U && h264_type != 5U && h264_type != 1U) {
            return AV_CODEC_ID_HEVC;
          }
          if (h264_type == 7U || h264_type == 8U || h264_type == 5U || h264_type == 1U || h264_type == 9U) {
            return current_id == AV_CODEC_ID_HEVC ? AV_CODEC_ID_HEVC : AV_CODEC_ID_H264;
          }
        }
      }
      return current_id != AV_CODEC_ID_NONE ? current_id : AV_CODEC_ID_H264;
    }
#endif

  }  // namespace

  struct StageFfmpegVideoDecoder::Impl {
    DecodedVideoSurface surface {};
    bool fresh_frame = false;
    uint32_t last_dur_us = 0;
    struct InputTime { uint64_t start_us = 0, client = 0; uint32_t id = 0; uint8_t track = 0; };
    std::array<InputTime, 64> inputs {};
    uint64_t decoded_count = 0;
    std::string label = "standby";

#if defined(VIBE_HAS_FFMPEG)
    AVCodecID active_codec_id = AV_CODEC_ID_NONE;
    AVCodecContext *codec_ctx = nullptr;
    AVBufferRef *hw_device_ctx = nullptr;
    AVFrame *dec_frame = nullptr;
    AVFrame *sw_frame = nullptr;
    AVPacket *pkt = nullptr;
    SwsContext *sws_ctx = nullptr;
    bool using_hw = false;
    bool yuv444 = false;
    DecoderReferences references;
#if defined(_WIN32)
    Microsoft::WRL::ComPtr<ID3D11Device> render_device;
#elif defined(__APPLE__)
    bool metal_output = false;
#endif
#if defined(_WIN32) || defined(__APPLE__)
    AVFrame *retained = nullptr;
#endif

    void invalidate_surface() noexcept {
      fresh_frame = false;
      surface.format = DecodedSurfaceFormat::None;
#if defined(_WIN32)
      surface.texture = nullptr;
#elif defined(__APPLE__)
      surface.pixel_buffer = nullptr;
#endif
#if defined(_WIN32) || defined(__APPLE__)
      av_frame_free(&retained);
#endif
    }

    void close() noexcept {
      inputs = {};
      if (sws_ctx != nullptr) {
        sws_freeContext(sws_ctx);
        sws_ctx = nullptr;
      }
      invalidate_surface();
      if (pkt != nullptr) av_packet_free(&pkt);
      if (sw_frame != nullptr) av_frame_free(&sw_frame);
      if (dec_frame != nullptr) av_frame_free(&dec_frame);
      if (codec_ctx != nullptr) avcodec_free_context(&codec_ctx);
      if (hw_device_ctx != nullptr) av_buffer_unref(&hw_device_ctx);
      active_codec_id = AV_CODEC_ID_NONE;
      using_hw = false;
    }

    ~Impl() {
      close();
    }

    bool open_decoder(AVCodecID codec_id, bool allow_hw, bool use_yuv444 = false) {
      close();
      yuv444 = use_yuv444;
      const AVCodec *codec = yuv444 ? avcodec_find_decoder_by_name("h264") : codec_id == AV_CODEC_ID_AV1
        ? avcodec_find_decoder_by_name(allow_hw ? "av1" : "libdav1d")
        : avcodec_find_decoder(codec_id);
      if (!codec && !yuv444) codec = avcodec_find_decoder(codec_id);
#if defined(__APPLE__)
      if (allow_hw && !videotoolbox_supported(codec)) return open_decoder(codec_id, false);
#endif
      if (codec == nullptr) {
        return false;
      }
      AVCodecContext *ctx = avcodec_alloc_context3(codec);
      if (ctx == nullptr) {
        return false;
      }
      ctx->flags |= AV_CODEC_FLAG_LOW_DELAY;
      ctx->flags2 |= AV_CODEC_FLAG2_FAST;

      std::string hw_tag = "sw";
      if (allow_hw) {
#if defined(_WIN32)
        static constexpr std::array<AVHWDeviceType, 2> kHwTypes {
          AV_HWDEVICE_TYPE_D3D11VA, AV_HWDEVICE_TYPE_DXVA2
        };
#elif defined(__APPLE__)
        static constexpr std::array<AVHWDeviceType, 1> kHwTypes {AV_HWDEVICE_TYPE_VIDEOTOOLBOX};
#else
        static constexpr std::array<AVHWDeviceType, 2> kHwTypes {
          AV_HWDEVICE_TYPE_VAAPI, AV_HWDEVICE_TYPE_DRM
        };
#endif
        for (AVHWDeviceType hwt : kHwTypes) {
          AVBufferRef *hw_ref = nullptr;
#if defined(_WIN32)
          if (hwt == AV_HWDEVICE_TYPE_D3D11VA && render_device) {
            hw_ref = video::share_device(render_device.Get());
          }
#endif
          if (!hw_ref && av_hwdevice_ctx_create(&hw_ref, hwt, nullptr, nullptr, 0) < 0) continue;
          if (hw_ref) {
            ctx->hw_device_ctx = av_buffer_ref(hw_ref);
            hw_device_ctx = hw_ref;
            using_hw = true;
            if (const char *tname = av_hwdevice_get_type_name(hwt); tname != nullptr) {
              hw_tag = tname;
            }
            break;
          }
        }
      }
      if (!using_hw) {
        ctx->thread_count = 4;
        ctx->thread_type = FF_THREAD_SLICE;
      }
#if defined(__APPLE__)
      else {
        // No frame-thread queue in front of VideoToolbox. FFmpeg's default
        // format selector uses the hw_device_ctx and retries in software.
        ctx->thread_count = 1;
      }
#endif

      if (avcodec_open2(ctx, codec, nullptr) < 0) {
        avcodec_free_context(&ctx);
        if (hw_device_ctx != nullptr) {
          av_buffer_unref(&hw_device_ctx);
        }
        using_hw = false;
        if (allow_hw) {
          return open_decoder(codec_id, false);
        }
        return false;
      }

      codec_ctx = ctx;
      dec_frame = av_frame_alloc();
      sw_frame = av_frame_alloc();
      pkt = av_packet_alloc();
      active_codec_id = codec_id;
      label = std::string(codec->name) + " (" + hw_tag + ")";
      if (!dec_frame || !sw_frame || !pkt) {
        close();
        return false;
      }
      return true;
    }

    bool output_yuv444() {
      const auto &f = *dec_frame;
      if ((f.format != AV_PIX_FMT_YUV444P && f.format != AV_PIX_FMT_YUVJ444P) ||
          f.width <= 0 || f.height <= 0 || f.width > 16384 || f.height > 16384 ||
          f.width * f.height > 8192 * 8192 || !f.data[0] || !f.data[1] || !f.data[2] ||
          surface.hdr_pq || surface.bt2020 || f.color_trc == AVCOL_TRC_ARIB_STD_B67) return false;

      // RGB output must sample both chroma planes at every pixel. Without
      // FULL_CHR_H_INT some scaler paths share chroma between neighbors.
      sws_ctx = sws_getCachedContext(sws_ctx, f.width, f.height, AV_PIX_FMT_YUV444P,
        f.width, f.height, AV_PIX_FMT_BGRA, SWS_BILINEAR | SWS_FULL_CHR_H_INT | SWS_ACCURATE_RND,
        nullptr, nullptr, nullptr);
      const auto *matrix = sws_getCoefficients(surface.bt709 ? SWS_CS_ITU709 : SWS_CS_ITU601);
      if (!sws_ctx || sws_setColorspaceDetails(sws_ctx, matrix, surface.full_range, matrix, 1,
                                              0, 1 << 16, 1 << 16) < 0) return false;
      const int stride = (f.width * 4 + 31) & ~31;
      surface.y_plane.resize(size_t(stride) * f.height + AV_INPUT_BUFFER_PADDING_SIZE);
      uint8_t *planes[4] = {surface.y_plane.data()};
      const int strides[4] = {stride};
      if (sws_scale(sws_ctx, f.data, f.linesize, 0, f.height, planes, strides) != f.height) return false;
      surface.format = DecodedSurfaceFormat::Bgra444;
      surface.width = f.width;
      surface.height = f.height;
      surface.y_stride = stride;
      surface.u_stride = surface.v_stride = 0;
      surface.u_plane.clear();
      surface.v_plane.clear();
      return true;
    }

    bool output_frame() {
      // Save the color description before a hardware transfer can discard it.
      surface.bt709 = dec_frame->colorspace == AVCOL_SPC_BT709 ||
                      (dec_frame->colorspace == AVCOL_SPC_UNSPECIFIED && dec_frame->height >= 720);
      surface.full_range = dec_frame->color_range == AVCOL_RANGE_JPEG ||
                           dec_frame->format == AV_PIX_FMT_YUVJ420P || dec_frame->format == AV_PIX_FMT_YUVJ444P;
      surface.hdr_pq = dec_frame->color_trc == AVCOL_TRC_SMPTE2084;
      surface.bt2020 = dec_frame->colorspace == AVCOL_SPC_BT2020_NCL ||
        (dec_frame->colorspace == AVCOL_SPC_UNSPECIFIED &&
          (dec_frame->color_primaries == AVCOL_PRI_BT2020 || surface.hdr_pq));
      if (yuv444) return output_yuv444();
#if defined(_WIN32)
      if (render_device && dec_frame->format == AV_PIX_FMT_D3D11 && dec_frame->data[0]) {
        auto *texture = reinterpret_cast<ID3D11Texture2D *>(dec_frame->data[0]);
        Microsoft::WRL::ComPtr<ID3D11Device> device;
        texture->GetDevice(&device);
        if (device.Get() == render_device.Get()) {
          if (!retained) retained = av_frame_alloc();
          if (!retained) return false;
          av_frame_unref(retained);
          av_frame_move_ref(retained, dec_frame);
          surface.format = DecodedSurfaceFormat::D3d11;
          surface.texture = texture;
          surface.slice_index = static_cast<uint32_t>(reinterpret_cast<uintptr_t>(retained->data[1]));
          surface.width = static_cast<uint32_t>(retained->width);
          surface.height = static_cast<uint32_t>(retained->height);
          return true;
        }
      }
#elif defined(__APPLE__)
      if (metal_output && dec_frame->format == AV_PIX_FMT_VIDEOTOOLBOX && dec_frame->data[3]) {
        if (!retained) retained = av_frame_alloc();
        if (!retained) return false;
        av_frame_unref(retained);
        av_frame_move_ref(retained, dec_frame);
        surface.format = DecodedSurfaceFormat::VideoToolbox;
        surface.pixel_buffer = retained->data[3];
        surface.width = static_cast<uint32_t>(retained->width);
        surface.height = static_cast<uint32_t>(retained->height);
        return true;
      }
      if (using_hw && dec_frame->format != AV_PIX_FMT_VIDEOTOOLBOX) {
        using_hw = false;
        label = std::string(codec_ctx->codec->name) + " (sw)";
      }
#endif
      if (dec_frame->hw_frames_ctx) {
        av_frame_unref(sw_frame);
        if (av_hwframe_transfer_data(sw_frame, dec_frame, 0) < 0) return false;
        return copy_avframe_to_surface(sw_frame, surface);
      }
      return copy_avframe_to_surface(dec_frame, surface);
    }

    bool copy_avframe_to_surface(const AVFrame *frm, DecodedVideoSurface &out) {
      if (frm == nullptr || frm->width <= 0 || frm->height <= 0) {
        return false;
      }
      const uint32_t w = static_cast<uint32_t>(frm->width);
      const uint32_t h = static_cast<uint32_t>(frm->height);
      const uint32_t chroma_h = (h + 1U) / 2U;
      const uint32_t chroma_w = (w + 1U) / 2U;

      if (frm->format == AV_PIX_FMT_NV12 && frm->data[0] != nullptr && frm->data[1] != nullptr) {
        out.format = DecodedSurfaceFormat::Nv12;
        out.width = w;
        out.height = h;
        out.y_stride = w;
        out.u_stride = chroma_w * 2U;
        out.v_stride = 0U;
        out.y_plane.resize(static_cast<std::size_t>(w) * h);
        out.u_plane.resize(static_cast<std::size_t>(out.u_stride) * chroma_h);
        for (uint32_t y = 0; y < h; ++y) {
          std::memcpy(
            out.y_plane.data() + static_cast<std::size_t>(y) * w,
            frm->data[0] + static_cast<std::size_t>(y) * static_cast<std::size_t>(frm->linesize[0]),
            w
          );
        }
        for (uint32_t y = 0; y < chroma_h; ++y) {
          std::memcpy(
            out.u_plane.data() + static_cast<std::size_t>(y) * out.u_stride,
            frm->data[1] + static_cast<std::size_t>(y) * static_cast<std::size_t>(frm->linesize[1]),
            out.u_stride
          );
        }
        return true;
      }

      if ((frm->format == AV_PIX_FMT_YUV420P || frm->format == AV_PIX_FMT_YUVJ420P) &&
          frm->data[0] != nullptr && frm->data[1] != nullptr && frm->data[2] != nullptr) {
        out.format = DecodedSurfaceFormat::Yuv420p;
        out.width = w;
        out.height = h;
        out.y_stride = w;
        out.u_stride = chroma_w;
        out.v_stride = chroma_w;
        out.y_plane.resize(static_cast<std::size_t>(w) * h);
        out.u_plane.resize(static_cast<std::size_t>(chroma_w) * chroma_h);
        out.v_plane.resize(static_cast<std::size_t>(chroma_w) * chroma_h);
        for (uint32_t y = 0; y < h; ++y) {
          std::memcpy(
            out.y_plane.data() + static_cast<std::size_t>(y) * w,
            frm->data[0] + static_cast<std::size_t>(y) * static_cast<std::size_t>(frm->linesize[0]),
            w
          );
        }
        for (uint32_t y = 0; y < chroma_h; ++y) {
          std::memcpy(
            out.u_plane.data() + static_cast<std::size_t>(y) * chroma_w,
            frm->data[1] + static_cast<std::size_t>(y) * static_cast<std::size_t>(frm->linesize[1]),
            chroma_w
          );
          std::memcpy(
            out.v_plane.data() + static_cast<std::size_t>(y) * chroma_w,
            frm->data[2] + static_cast<std::size_t>(y) * static_cast<std::size_t>(frm->linesize[2]),
            chroma_w
          );
        }
        return true;
      }

      // A 4:4:4 stream requires a matching negotiated plan.
      if (frm->format == AV_PIX_FMT_YUV444P || frm->format == AV_PIX_FMT_YUVJ444P) return false;
      // Convert P010 and other 4:2:0 pixel formats for the SDL fallback.
      sws_ctx = sws_getCachedContext(
        sws_ctx,
        frm->width,
        frm->height,
        static_cast<AVPixelFormat>(frm->format),
        frm->width,
        frm->height,
        AV_PIX_FMT_YUV420P,
        SWS_FAST_BILINEAR,
        nullptr,
        nullptr,
        nullptr
      );
      if (sws_ctx == nullptr) {
        return false;
      }
      out.format = DecodedSurfaceFormat::Yuv420p;
      out.width = w;
      out.height = h;
      out.y_stride = w;
      out.u_stride = chroma_w;
      out.v_stride = chroma_w;
      out.y_plane.resize(static_cast<std::size_t>(w) * h);
      out.u_plane.resize(static_cast<std::size_t>(chroma_w) * chroma_h);
      out.v_plane.resize(static_cast<std::size_t>(chroma_w) * chroma_h);

      uint8_t *dst_planes[4] = {
        out.y_plane.data(), out.u_plane.data(), out.v_plane.data(), nullptr
      };
      int dst_strides[4] = {
        static_cast<int>(out.y_stride),
        static_cast<int>(out.u_stride),
        static_cast<int>(out.v_stride),
        0
      };
      return sws_scale(sws_ctx, frm->data, frm->linesize, 0, frm->height, dst_planes, dst_strides) == frm->height;
    }
#endif
  };

  StageFfmpegVideoDecoder::StageFfmpegVideoDecoder() : impl_(std::make_unique<Impl>()) {}
  StageFfmpegVideoDecoder::~StageFfmpegVideoDecoder() = default;

  void StageFfmpegVideoDecoder::restart_stream() {
    impl_->inputs = {};
    auto replacement = std::make_unique<Impl>();
#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
    replacement->render_device = impl_->render_device;
#elif defined(__APPLE__) && defined(VIBE_HAS_FFMPEG)
    replacement->metal_output = impl_->metal_output;
#endif
    impl_.swap(replacement);
  }

#if defined(_WIN32)
  void StageFfmpegVideoDecoder::set_render_device(ID3D11Device *device) {
#if defined(VIBE_HAS_FFMPEG)
    impl_->render_device = device;
#else
    (void)device;
#endif
  }
#elif defined(__APPLE__)
  void StageFfmpegVideoDecoder::set_metal_output(bool enabled) noexcept {
#if defined(VIBE_HAS_FFMPEG)
    impl_->metal_output = enabled;
#else
    (void)enabled;
#endif
  }
#endif

#if defined(_WIN32) || defined(__APPLE__)
  bool StageFfmpegVideoDecoder::fallback_to_cpu_surfaces() {
#if defined(VIBE_HAS_FFMPEG)
#if defined(_WIN32)
    impl_->render_device.Reset();
    if (impl_->surface.format != DecodedSurfaceFormat::D3d11) return true;
#else
    impl_->metal_output = false;
    if (impl_->surface.format != DecodedSurfaceFormat::VideoToolbox) return true;
#endif
    av_frame_unref(impl_->sw_frame);
    const auto w=impl_->surface.width, h=impl_->surface.height;
    const bool copied = impl_->retained &&
      av_hwframe_transfer_data(impl_->sw_frame, impl_->retained, 0) >= 0 &&
      impl_->copy_avframe_to_surface(impl_->sw_frame, impl_->surface);
    av_frame_free(&impl_->retained);
#if defined(_WIN32)
    impl_->surface.texture = nullptr;
#else
    impl_->surface.pixel_buffer = nullptr;
#endif
    if (copied && w<=impl_->surface.width && h<=impl_->surface.height) {
      impl_->surface.width=w;
      impl_->surface.height=h;
    }
    return copied;
#else
    return false;
#endif
  }
#endif

  bool StageFfmpegVideoDecoder::has_new_frame() const noexcept {
    return impl_->fresh_frame;
  }

  const DecodedVideoSurface &StageFfmpegVideoDecoder::consume_latest_surface() noexcept {
    impl_->fresh_frame = false;
    return impl_->surface;
  }

  uint32_t StageFfmpegVideoDecoder::last_decode_dur_us() const noexcept {
    return impl_->last_dur_us;
  }

  uint64_t StageFfmpegVideoDecoder::frames_decoded() const noexcept {
    return impl_->decoded_count;
  }

  std::string StageFfmpegVideoDecoder::active_decoder_label() const {
    return impl_->label;
  }

  bool StageFfmpegVideoDecoder::active_yuv444() const noexcept {
    return impl_->surface.format == DecodedSurfaceFormat::Bgra444;
  }

  const DecodedVideoSurface *StageFfmpegVideoDecoder::screenshot_surface(DecodedVideoSurface &scratch) {
    const auto &frame = impl_->surface;
    if (!frame.width || !frame.height || frame.hdr_pq || frame.bt2020) return nullptr;
    if (frame.format == DecodedSurfaceFormat::Nv12 || frame.format == DecodedSurfaceFormat::Yuv420p ||
        frame.format == DecodedSurfaceFormat::Bgra444)
      return &frame;
#if defined(VIBE_HAS_FFMPEG) && (defined(_WIN32) || defined(__APPLE__))
    if ((frame.format != DecodedSurfaceFormat::D3d11 && frame.format != DecodedSurfaceFormat::VideoToolbox) ||
        !impl_->retained || !impl_->sw_frame) return nullptr;
    av_frame_unref(impl_->sw_frame);
    const bool copied = av_hwframe_transfer_data(impl_->sw_frame, impl_->retained, 0) >= 0 &&
                        impl_->copy_avframe_to_surface(impl_->sw_frame, scratch);
    av_frame_unref(impl_->sw_frame);
    if (!copied || scratch.width < frame.width || scratch.height < frame.height) return nullptr;
    // The transfer may include codec padding. Keep the actual strides but
    // export only the visible dimensions selected in decode_annex_b_slice.
    scratch.width = frame.width;
    scratch.height = frame.height;
    scratch.logical_width = frame.logical_width;
    scratch.logical_height = frame.logical_height;
    scratch.bt709 = frame.bt709;
    scratch.full_range = frame.full_range;
    scratch.frame_id = frame.frame_id;
    return &scratch;
#else
    (void)scratch;
    return nullptr;
#endif
  }

  uint8_t StageFfmpegVideoDecoder::active_codec_code() const noexcept {
#if defined(VIBE_HAS_FFMPEG)
    if (impl_->active_codec_id == AV_CODEC_ID_AV1) return 3U;
    if (impl_->active_codec_id == AV_CODEC_ID_HEVC) return 2U;
#endif
    return 1U;
  }

  int StageFfmpegVideoDecoder::decode_annex_b_slice(const VibeCSliceView &slice) {
    if (slice.data == nullptr || slice.len == 0U || slice.len > 4U * 1024U * 1024U) {
      return VIBE_ERR_EINVAL;
    }
#if defined(VIBE_HAS_FFMPEG)
    const uint64_t t0 = now_steady_us();
    const auto agreed = (slice.performance_plan >> 8) & 255U;
    const bool yuv444 = plan_uses_yuv444(slice.performance_plan);
    if (yuv444 && agreed != 1) return VIBE_ERR_EINVAL;
    const AVCodecID target_codec = agreed == 3 ? AV_CODEC_ID_AV1 : agreed == 2 ? AV_CODEC_ID_HEVC :
      agreed == 1 ? AV_CODEC_ID_H264 : sniff_annex_b_codec(slice.data, slice.len, impl_->active_codec_id);
    const bool key = (slice.frame_flags & VSP_VIDEO_FLAG_KEYFRAME) != 0U;
    auto &refs = impl_->references;
    if (!refs.accepts(key)) return -1;
    if (impl_->codec_ctx == nullptr || impl_->active_codec_id != target_codec ||
        impl_->yuv444 != yuv444 || refs.use_software()) {
      const bool fallback = impl_->active_codec_id == target_codec && refs.use_software();
      if (!impl_->open_decoder(target_codec, !fallback && !yuv444, yuv444)) {
        return VIBE_ERR_EINVAL;
      }
      refs = {};
    }

    auto submit = [&]() {
      av_packet_unref(impl_->pkt);
      if (slice.buffer) {
        impl_->pkt->buf = av_buffer_ref(slice.buffer);
        if (!impl_->pkt->buf) return AVERROR(ENOMEM);
      }
      impl_->pkt->data = const_cast<uint8_t *>(slice.data);
      impl_->pkt->size = static_cast<int>(slice.len);
      impl_->pkt->pts = slice.frame_id;
      if (key) impl_->pkt->flags |= AV_PKT_FLAG_KEY;
      const int rc = avcodec_send_packet(impl_->codec_ctx, impl_->pkt);
      av_packet_unref(impl_->pkt);
      return rc;
    };

    bool matching_output = false;
    auto receive = [&]() -> int {
      const int rc = avcodec_receive_frame(impl_->codec_ctx, impl_->dec_frame);
      if (rc < 0) return rc;
      const auto pts = impl_->dec_frame->pts;
      // output_frame() can move the entire AVFrame into a retained GPU surface.
      if ((impl_->dec_frame->flags & AV_FRAME_FLAG_CORRUPT) || impl_->dec_frame->decode_error_flags)
        return AVERROR_INVALIDDATA;
      if (!impl_->output_frame()) return AVERROR_EXTERNAL;
      auto &surface = impl_->surface;
      surface.logical_width = surface.logical_height = 0;
      const bool center = (slice.performance_plan & video::experiment::fixed_center) != 0;
      if (target_codec == AV_CODEC_ID_AV1 || center) {
        // Keep hardware alignment separate from the logical input plane.
        const auto logical_w = uint32_t(slice.performance_plan >> 16) & 65535U;
        const auto logical_h = uint32_t(slice.performance_plan >> 32) & 65535U;
        const auto w = center ? video::FixedAxis{logical_w}.coded() : logical_w;
        const auto h = center ? video::FixedAxis{logical_h}.coded() : logical_h;
        if (w && h && w <= surface.width && h <= surface.height &&
            surface.width-w < 64 && surface.height-h < 16) {
          surface.width = w;
          surface.height = h;
          if (center) {
            surface.logical_width = logical_w;
            surface.logical_height = logical_h;
          }
        } else if (center) {
          // A delayed frame from before a resize has a different mapping.
          av_frame_unref(impl_->dec_frame);
          return 0;
        }
      }
      impl_->surface.frame_id = pts >= 0 ? static_cast<uint32_t>(pts) : slice.frame_id;
      auto &stamp = impl_->inputs[impl_->surface.frame_id % impl_->inputs.size()];
      impl_->surface.decode_us = 0;
      impl_->surface.queue_us = -1;
      if (pts >= 0 && stamp.start_us && stamp.id == pts && stamp.client == slice.client_handle) {
        impl_->surface.track_id = stamp.track;
        impl_->surface.decode_us = static_cast<uint32_t>(std::clamp<uint64_t>(
            now_steady_us() - stamp.start_us, 1, UINT32_MAX));
#if defined(VIBE_WITH_VSP_QUIC_FFI)
        // Report every decoded reference, even if a newer output from
        // this receive loop replaces it before the next presentation.
        if (stamp.client) impl_->surface.queue_us = vibe_client_video_stage(
            stamp.client, stamp.track, stamp.id, 1, impl_->surface.decode_us);
#endif
        stamp = {};
      }
      refs.decoded();
      impl_->last_dur_us = impl_->surface.decode_us;
      matching_output |= pts == slice.frame_id;
      impl_->fresh_frame = true;
      ++impl_->decoded_count;
      av_frame_unref(impl_->dec_frame);
      return 0;
    };
    const int rc = submit_video_packet(submit, receive, [&] {
      refs.accepted();
      impl_->inputs[slice.frame_id % impl_->inputs.size()] = {t0, slice.client_handle, slice.frame_id, slice.track_id};
    });
    if (rc < 0) {
      refs.reject(impl_->using_hw, rc);
      impl_->inputs = {};
      impl_->invalidate_surface();
      av_frame_unref(impl_->dec_frame);
      av_frame_unref(impl_->sw_frame);
      avcodec_flush_buffers(impl_->codec_ctx);
      return -1;
    }
    if (packet_tap_) packet_tap_(slice.data, slice.len, t0, key);
    return matching_output ? 0 : 1;
#else
    return VIBE_ERR_EINVAL;
#endif
  }

  struct StageFfmpegAudioDecoder::Impl {
#if defined(VIBE_HAS_FFMPEG)
    AVCodecContext *ctx = nullptr;
    AVFrame *frm = nullptr;
    AVPacket *pkt = nullptr;
    uint16_t open_mask = 0x0003U;
    uint32_t open_channels = 2U;

    static uint16_t normalize_mask(uint16_t mask) noexcept {
      if (mask == 0x063FU) return 0x063FU;
      if (mask == 0x003FU) return 0x003FU;
      return 0x0003U;
    }

    static uint32_t channels_for_mask(uint16_t mask) noexcept {
      if (mask == 0x063FU) return 8U;
      if (mask == 0x003FU) return 6U;
      return 2U;
    }

    static bool populate_opus_extradata(AVCodecContext *c, uint16_t mask) noexcept {
      if (mask == 0x0003U) return true;
      // RFC 7845 OpusHead for mapping_family = 1 (Vorbis channel order):
      //  - 5.1 (6 ch): streams = 4, coupled = 2, mapping = {0, 4, 1, 2, 3, 5}
      //  - 7.1 (8 ch): streams = 5, coupled = 3, mapping = {0, 6, 1, 2, 3, 4, 5, 7}
      const uint8_t ch = static_cast<uint8_t>(channels_for_mask(mask));
      const int extra_len = 21 + ch;
      auto *extra = static_cast<uint8_t *>(av_mallocz(static_cast<std::size_t>(extra_len) + AV_INPUT_BUFFER_PADDING_SIZE));
      if (extra == nullptr) return false;
      std::memcpy(extra, "OpusHead", 8);
      extra[8] = 1;       // version
      extra[9] = ch;      // output channel count
      extra[10] = 0;      // pre-skip LSB
      extra[11] = 0;      // pre-skip MSB
      extra[12] = 0x80U;  // 48000 Hz LE (0x0000BB80)
      extra[13] = 0xBBU;
      extra[14] = 0x00U;
      extra[15] = 0x00U;
      extra[16] = 0;      // output gain LSB
      extra[17] = 0;      // output gain MSB
      extra[18] = 1;      // mapping_family = 1 (Vorbis)
      if (ch == 6U) {
        extra[19] = 4;    // stream count
        extra[20] = 2;    // coupled count
        static constexpr uint8_t kMap51[6] = {0, 4, 1, 2, 3, 5};
        std::memcpy(extra + 21, kMap51, sizeof(kMap51));
      } else {
        extra[19] = 5;    // stream count
        extra[20] = 3;    // coupled count
        static constexpr uint8_t kMap71[8] = {0, 6, 1, 2, 3, 4, 5, 7};
        std::memcpy(extra + 21, kMap71, sizeof(kMap71));
      }
      c->extradata = extra;
      c->extradata_size = extra_len;
      return true;
    }

    void close() noexcept {
      if (pkt != nullptr) av_packet_free(&pkt);
      if (frm != nullptr) av_frame_free(&frm);
      if (ctx != nullptr) avcodec_free_context(&ctx);
    }

    ~Impl() { close(); }

    bool ensure_open(uint16_t requested_mask) {
      const uint16_t norm = normalize_mask(requested_mask);
      if (ctx != nullptr && open_mask == norm) return true;
      close();
      const AVCodec *codec = avcodec_find_decoder(AV_CODEC_ID_OPUS);
      if (codec == nullptr) return false;
      ctx = avcodec_alloc_context3(codec);
      if (ctx == nullptr) return false;
      ctx->sample_rate = 48000;
      if (norm == 0x063FU) {
        (void) av_channel_layout_from_mask(&ctx->ch_layout, AV_CH_LAYOUT_7POINT1);
      } else if (norm == 0x003FU) {
        (void) av_channel_layout_from_mask(&ctx->ch_layout, AV_CH_LAYOUT_5POINT1_BACK);
      } else {
        (void) av_channel_layout_from_mask(&ctx->ch_layout, AV_CH_LAYOUT_STEREO);
      }
      if (!populate_opus_extradata(ctx, norm)) {
        avcodec_free_context(&ctx);
        return false;
      }
      if (avcodec_open2(ctx, codec, nullptr) < 0) {
        avcodec_free_context(&ctx);
        return false;
      }
      frm = av_frame_alloc();
      pkt = av_packet_alloc();
      if (frm == nullptr || pkt == nullptr) {
        close();
        return false;
      }
      open_mask = norm;
      open_channels = channels_for_mask(norm);
      return true;
    }
#else
    uint16_t open_mask = 0x0003U;
    uint32_t open_channels = 2U;
#endif
  };

  StageFfmpegAudioDecoder::StageFfmpegAudioDecoder() : impl_(std::make_unique<Impl>()) {}
  StageFfmpegAudioDecoder::~StageFfmpegAudioDecoder() = default;

  uint32_t StageFfmpegAudioDecoder::active_channels() const noexcept {
    return impl_->open_channels;
  }

  uint16_t StageFfmpegAudioDecoder::active_channels_mask() const noexcept {
    return impl_->open_mask;
  }

  void StageFfmpegAudioDecoder::reset() noexcept {
#if defined(VIBE_HAS_FFMPEG)
    if (impl_->ctx != nullptr) {
      avcodec_flush_buffers(impl_->ctx);
    }
#endif
  }

  bool StageFfmpegAudioDecoder::decode_opus_packet(
    const uint8_t *opus_data,
    std::size_t opus_len,
    std::vector<float> &out_interleaved_f32,
    uint16_t channels_mask
  ) {
    out_interleaved_f32.clear();
    if (opus_data == nullptr || opus_len == 0U) return false;
#if defined(VIBE_HAS_FFMPEG)
    if (!impl_->ensure_open(channels_mask)) return false;
    av_packet_unref(impl_->pkt);
    impl_->pkt->data = const_cast<uint8_t *>(opus_data);
    impl_->pkt->size = static_cast<int>(opus_len);
    if (avcodec_send_packet(impl_->ctx, impl_->pkt) < 0) {
      return false;
    }
    while (avcodec_receive_frame(impl_->ctx, impl_->frm) == 0) {
      const int samples = impl_->frm->nb_samples;
      const int ch = std::max(1, impl_->frm->ch_layout.nb_channels);
      const std::size_t uch = static_cast<std::size_t>(ch);
      const std::size_t base = out_interleaved_f32.size();
      out_interleaved_f32.resize(base + static_cast<std::size_t>(samples) * uch);

      if (impl_->frm->format == AV_SAMPLE_FMT_FLTP) {
        for (int c = 0; c < ch; ++c) {
          const auto *plane = reinterpret_cast<const float *>(impl_->frm->extended_data[c]);
          for (int i = 0; i < samples; ++i) {
            const float v = (plane != nullptr) ? plane[i] : 0.0f;
            out_interleaved_f32[base + static_cast<std::size_t>(i) * uch + static_cast<std::size_t>(c)] =
              std::isfinite(v) ? v : 0.0f;
          }
        }
      } else if (impl_->frm->format == AV_SAMPLE_FMT_FLT) {
        const auto *interleaved = reinterpret_cast<const float *>(impl_->frm->data[0]);
        const std::size_t total = static_cast<std::size_t>(samples) * uch;
        for (std::size_t i = 0; i < total; ++i) {
          const float v = interleaved[i];
          out_interleaved_f32[base + i] = std::isfinite(v) ? v : 0.0f;
        }
      } else if (impl_->frm->format == AV_SAMPLE_FMT_S16) {
        const auto *interleaved = reinterpret_cast<const int16_t *>(impl_->frm->data[0]);
        const std::size_t total = static_cast<std::size_t>(samples) * uch;
        for (std::size_t i = 0; i < total; ++i) {
          out_interleaved_f32[base + i] = static_cast<float>(interleaved[i]) / 32768.0f;
        }
      } else if (impl_->frm->format == AV_SAMPLE_FMT_S16P) {
        for (int c = 0; c < ch; ++c) {
          const auto *plane = reinterpret_cast<const int16_t *>(impl_->frm->extended_data[c]);
          for (int i = 0; i < samples; ++i) {
            out_interleaved_f32[base + static_cast<std::size_t>(i) * uch + static_cast<std::size_t>(c)] =
              (plane != nullptr) ? (static_cast<float>(plane[i]) / 32768.0f) : 0.0f;
          }
        }
      }
      av_frame_unref(impl_->frm);
    }
    return !out_interleaved_f32.empty();
#else
    (void) channels_mask;
    return false;
#endif
  }

}  // namespace vibe::stage
