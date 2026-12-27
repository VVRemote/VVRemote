/**
 * @file desktop/stage-worker/src/host_video_encoder.cpp
 * @brief Implementation of `HostVideoEncoder` using `libavcodec` + `libswscale`.
 */
#include "host_video_encoder.h"
#include "desktop_sdr.h"
#include "encoder_bitrate.h"
#include "performance_features.h"
#include "d3d11_encoder_input.h"
#include "d3d11_fused_color.h"
#include "frame_reuse.h"
#include "host_spatial_input.h"
#if defined(__APPLE__)
#include "host_apple_encoder.h"
#endif

#include <algorithm>
#include <array>
#include <chrono>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <string_view>

#if defined(VIBE_HAS_FFMPEG)
extern "C" {
  #include <libavcodec/avcodec.h>
  #include <libavutil/hwcontext.h>
#if defined(__linux__)
  #include <libavutil/hwcontext_vaapi.h>
  #include <va/va.h>
  #include <va/va_drm.h>
#endif
  #include <libavutil/imgutils.h>
  #include <libavutil/opt.h>
  #include <libswscale/swscale.h>
}
#if defined(__linux__)
  #include <fcntl.h>
  #include <unistd.h>
#endif
#endif

namespace vibe::host_daemon {

  namespace {

    uint64_t now_steady_us() noexcept {
      using namespace std::chrono;
      return static_cast<uint64_t>(
        duration_cast<microseconds>(steady_clock::now().time_since_epoch()).count()
      );
    }

#if defined(VIBE_HAS_FFMPEG)
    // AMF often writes an AUD before the in-band parameter sets. Check the
    // whole prefix so that an IDR never carries two conflicting sets of CSD.
    bool has_annex_b_config(const AVPacket &packet, bool hevc) noexcept {
      const auto *p = packet.data;
      bool vps = !hevc, sps = false, pps = false;
      for (int i = 0; p && i + 3 < packet.size; ++i) {
        if (p[i] != 0 || p[i + 1] != 0 || p[i + 2] != 1) continue;
        const int type = hevc ? (p[i + 3] >> 1) & 0x3F : p[i + 3] & 0x1F;
        if (hevc ? type < 32 : (type >= 1 && type <= 5)) break;
        if (hevc && type == 32) vps = true;
        if (type == (hevc ? 33 : 7)) sps = true;
        if (type == (hevc ? 34 : 8)) pps = true;
        if (vps && sps && pps) return true;
      }
      return false;
    }
#endif

#if defined(__linux__) && defined(VIBE_HAS_FFMPEG)
    struct VaapiDrmOwner {
      int drm_fd = -1;
      VADisplay display = nullptr;
    };

    void free_vaapi_drm_device(AVHWDeviceContext *ctx) noexcept {
      if (!ctx || !ctx->user_opaque) return;
      auto *owner = static_cast<VaapiDrmOwner *>(ctx->user_opaque);
      if (owner->display) vaTerminate(owner->display);
      if (owner->drm_fd >= 0) ::close(owner->drm_fd);
      delete owner;
      ctx->user_opaque = nullptr;
    }

    AVBufferRef *open_vaapi_drm_node(const char *node) noexcept {
      if (!node || node[0] == '\0') return nullptr;
      AVBufferRef *hw_dev = nullptr;
      if (av_hwdevice_ctx_create(&hw_dev, AV_HWDEVICE_TYPE_VAAPI, node, nullptr, 0) >= 0) {
        return hw_dev;
      }
      // Static FFmpeg builds without CONFIG_VAAPI_DRM still support externally
      // initialized VADisplay handles via av_hwdevice_ctx_alloc + av_hwdevice_ctx_init.
      const int fd = ::open(node, O_RDWR | O_CLOEXEC);
      if (fd < 0) return nullptr;
      VADisplay va_dpy = vaGetDisplayDRM(fd);
      if (!va_dpy) {
        ::close(fd);
        return nullptr;
      }
      int major = 0, minor = 0;
      if (vaInitialize(va_dpy, &major, &minor) != VA_STATUS_SUCCESS) {
        vaTerminate(va_dpy);
        ::close(fd);
        return nullptr;
      }
      hw_dev = av_hwdevice_ctx_alloc(AV_HWDEVICE_TYPE_VAAPI);
      if (!hw_dev) {
        vaTerminate(va_dpy);
        ::close(fd);
        return nullptr;
      }
      auto *dev_ctx = reinterpret_cast<AVHWDeviceContext *>(hw_dev->data);
      auto *va_ctx = static_cast<AVVAAPIDeviceContext *>(dev_ctx->hwctx);
      va_ctx->display = va_dpy;
      dev_ctx->user_opaque = new VaapiDrmOwner {fd, va_dpy};
      dev_ctx->free = &free_vaapi_drm_device;
      if (av_hwdevice_ctx_init(hw_dev) < 0) {
        av_buffer_unref(&hw_dev);
        return nullptr;
      }
      return hw_dev;
    }

    AVBufferRef *open_vaapi_device() noexcept {
      const char *override_dev = std::getenv("VIBE_VAAPI_DEVICE");
      if (override_dev && override_dev[0] != '\0') {
        return open_vaapi_drm_node(override_dev);
      }
      AVBufferRef *hw_dev = nullptr;
      if (av_hwdevice_ctx_create(&hw_dev, AV_HWDEVICE_TYPE_VAAPI, nullptr, nullptr, 0) >= 0) {
        return hw_dev;
      }
      std::error_code ec;
      const std::filesystem::path dri_dir("/dev/dri");
      if (!std::filesystem::is_directory(dri_dir, ec)) return nullptr;
      std::vector<std::string> nodes;
      for (const auto &entry : std::filesystem::directory_iterator(dri_dir, ec)) {
        const auto fname = entry.path().filename().string();
        if (fname.rfind("renderD", 0) == 0) {
          nodes.push_back(entry.path().string());
        }
      }
      std::sort(nodes.begin(), nodes.end());
      for (const auto &node : nodes) {
        if (AVBufferRef *dev = open_vaapi_drm_node(node.c_str())) {
          return dev;
        }
      }
      return nullptr;
    }
#endif

  }  // namespace

  struct HostVideoEncoder::Impl {
    uint32_t width = 0;
    uint32_t height = 0;
    uint32_t fps = 60;
    EncoderBitrate rate;
    EncoderRateControl rate_control;
    bool reopen_pending = false;
    bool prefer_hevc = false;
    uint32_t conversion_flags = 0;
    static int64_t rate_bits(uint32_t kbps,uint32_t flags) noexcept {
      // AMF can sustain a small overshoot of VBR at reduced spatial
      // resolutions. Leave headroom without dropping a reference frame.
      const bool spatial=(flags & video::experiment::fixed_center) != 0;
      return int64_t(std::clamp(kbps,1500U,250000U))*(spatial ? 960 : 1000);
    }
    uint32_t logical_width = 0, logical_height = 0;
    static constexpr uint32_t conversion_options = video::experiment::fused_color | video::experiment::fixed_center;
    std::unique_ptr<SpatialInput> cpu_mapper;
    uint32_t negotiated_codec = 0;
    bool force_next_idr = true;
    int64_t next_pts = 0;
    std::string encoder_name = "uninitialized";

#if defined(VIBE_HAS_FFMPEG)
#if defined(_WIN32)
    std::unique_ptr<D3D11EncoderInput> gpu;
#elif defined(__APPLE__)
    std::unique_ptr<AppleVideoEncoder> apple;
#elif defined(__linux__)
    AVFrame *hw_frame = nullptr;
#endif
    AVCodecContext *codec_ctx = nullptr;
    AVFrame *yuv_frame = nullptr;
    AVPacket *pkt = nullptr;
    SwsContext *sws_ctx = nullptr;
    std::array<int,5> sws_layout {};

    void close() noexcept {
      if (sws_ctx != nullptr) {
        sws_freeContext(sws_ctx);
        sws_ctx = nullptr;
      }
      if (pkt != nullptr) {
        av_packet_free(&pkt);
      }
#if defined(__linux__)
      if (hw_frame != nullptr) {
        av_frame_free(&hw_frame);
      }
#endif
      if (yuv_frame != nullptr) {
        av_frame_free(&yuv_frame);
      }
      if (codec_ctx != nullptr) {
        avcodec_free_context(&codec_ctx);
      }
#if defined(_WIN32)
      gpu.reset();
#elif defined(__APPLE__)
      apple.reset();
#endif
    }

    ~Impl() {
      close();
    }

    bool try_open_named_encoder(
      const char *name,
      uint32_t w,
      uint32_t h,
      uint32_t target_fps,
      uint32_t kbps,
      const CapturedDesktopFrame *source
    ) {
      const AVCodec *codec = avcodec_find_encoder_by_name(name);
#if defined(_WIN32)
      const auto *device_input = source && source->gpu_bgra ? source : nullptr;
      if (device_input && !std::string_view(name).ends_with("_amf") &&
          !std::string_view(name).ends_with("_nvenc")) return false;
#elif defined(__linux__)
      const bool is_vaapi = std::string_view(name).ends_with("_vaapi");
      if (is_vaapi && source && !source->gpu_encode_allowed) return false;
#else
      (void)source;
#endif
      if (codec == nullptr) {
        return false;
      }
      AVCodecContext *ctx = avcodec_alloc_context3(codec);
      if (ctx == nullptr) {
        return false;
      }
      const int safe_fps = static_cast<int>(std::clamp(target_fps, 15U, 240U));
      const int64_t bps = rate_bits(rate.for_limit(kbps),source ? source->experiments : 0);

      ctx->width = static_cast<int>(w & ~1U);
      ctx->height = static_cast<int>(h & ~1U);
      ctx->time_base = AVRational {1, safe_fps};
      ctx->framerate = AVRational {safe_fps, 1};
      ctx->pix_fmt = AV_PIX_FMT_YUV420P;
      set_desktop_sdr(*ctx);
      const AVPixelFormat *supported_fmts = nullptr;
#if LIBAVCODEC_VERSION_INT >= AV_VERSION_INT(61, 13, 100)
      int num_fmts = 0;
      if (avcodec_get_supported_config(
            ctx,
            codec,
            AV_CODEC_CONFIG_PIX_FORMAT,
            0,
            reinterpret_cast<const void **>(&supported_fmts),
            &num_fmts
          ) < 0) {
        supported_fmts = nullptr;
      }
#else
      supported_fmts = codec->pix_fmts;
#endif
      bool supports_d3d11 = false;
      bool supports_vaapi = false;
      if (supported_fmts != nullptr) {
        bool supports_yuv420p = false;
        AVPixelFormat first_fmt = supported_fmts[0];
        for (int i = 0; supported_fmts[i] != AV_PIX_FMT_NONE; ++i) {
          if (supported_fmts[i] == AV_PIX_FMT_D3D11) supports_d3d11 = true;
          if (supported_fmts[i] == AV_PIX_FMT_VAAPI) supports_vaapi = true;
          if (supported_fmts[i] == AV_PIX_FMT_YUV420P) supports_yuv420p = true;
          if (supported_fmts[i] == AV_PIX_FMT_NV12) {
            first_fmt = AV_PIX_FMT_NV12;
          }
        }
        if (!supports_yuv420p && first_fmt != AV_PIX_FMT_NONE) {
          ctx->pix_fmt = first_fmt;
        }
      }
#if defined(_WIN32)
      (void)supports_vaapi;
      std::unique_ptr<D3D11EncoderInput> hw;
      if (device_input) {
        hw = std::make_unique<D3D11EncoderInput>();
        if (!supports_d3d11 || !hw->open(*ctx, device_input->gpu_bgra,
            (device_input->experiments & video::experiment::fused_color) != 0,
            (device_input->experiments & video::experiment::fixed_center) != 0)) {
          avcodec_free_context(&ctx);
          return false;
        }
      } else
#elif defined(__linux__)
      (void)supports_d3d11;
      if (is_vaapi) {
        if (!supports_vaapi) {
          avcodec_free_context(&ctx);
          return false;
        }
        AVBufferRef *hw_dev = open_vaapi_device();
        if (!hw_dev) {
          avcodec_free_context(&ctx);
          return false;
        }
        AVBufferRef *hw_frames = av_hwframe_ctx_alloc(hw_dev);
        if (!hw_frames) {
          av_buffer_unref(&hw_dev);
          avcodec_free_context(&ctx);
          return false;
        }
        auto *fc = reinterpret_cast<AVHWFramesContext *>(hw_frames->data);
        fc->format = AV_PIX_FMT_VAAPI;
        fc->sw_format = AV_PIX_FMT_NV12;
        fc->width = ctx->width;
        fc->height = ctx->height;
        fc->initial_pool_size = 20;
        if (av_hwframe_ctx_init(hw_frames) < 0) {
          av_buffer_unref(&hw_frames);
          av_buffer_unref(&hw_dev);
          avcodec_free_context(&ctx);
          return false;
        }
        ctx->pix_fmt = AV_PIX_FMT_VAAPI;
        ctx->hw_device_ctx = hw_dev;
        ctx->hw_frames_ctx = hw_frames;
      } else
#else
      (void)supports_d3d11;
      (void)supports_vaapi;
#endif
      if (ctx->pix_fmt != AV_PIX_FMT_YUV420P && ctx->pix_fmt != AV_PIX_FMT_NV12) {
        avcodec_free_context(&ctx);
        return false;
      }

      ctx->bit_rate = bps;
      ctx->rc_max_rate = bps;
      // VBV is a bit reservoir, independent of the decoder frame queue.
      // One frame of VBV destroys fine text on IDRs at 144+ Hz.
      // Allow 83–125 ms of redistribution but never over 16 Mbit.
      const bool constrained = rate.for_limit(kbps) < kbps / 2;
      ctx->rc_buffer_size = EncoderRateControl::reservoir(bps, safe_fps, constrained);
      ctx->gop_size = safe_fps * 120;
      ctx->max_b_frames = 0;
      ctx->flags |= AV_CODEC_FLAG_LOW_DELAY;
      ctx->flags &= ~AV_CODEC_FLAG_GLOBAL_HEADER;
      ctx->thread_count = 2;

      if (ctx->priv_data != nullptr) {
        const std::string_view sv(name);
        // A forced I-picture alone need not be an IDR. In particular AMF
        // otherwise emits a non-IDR slice without SPS/PPS on reconnect.
        const bool use_underscore = sv.find("amf") != std::string_view::npos ||
                                    sv.find("qsv") != std::string_view::npos;
        (void) av_opt_set(ctx->priv_data, use_underscore ? "forced_idr" : "forced-idr", "1", 0);
        if (sv.find("x264") != std::string_view::npos || sv.find("x265") != std::string_view::npos) {
          (void) av_opt_set(ctx->priv_data, "preset", "ultrafast", 0);
          (void) av_opt_set(ctx->priv_data, "tune", "zerolatency", 0);
        } else if (sv.find("nvenc") != std::string_view::npos) {
          (void) av_opt_set(ctx->priv_data, "preset", "p1", 0);
          (void) av_opt_set(ctx->priv_data, "tune", "ull", 0);
          (void) av_opt_set(ctx->priv_data, "zerolatency", "1", 0);
          (void) av_opt_set(ctx->priv_data, "delay", "0", 0);
          (void) av_opt_set(ctx->priv_data, "rc", "cbr", 0);
        } else if (sv.find("amf") != std::string_view::npos) {
          const bool av1 = codec->id == AV_CODEC_ID_AV1;
          const bool detail = amf_desktop_detail(av1, w, h, safe_fps, bps);
          if (!detail || av_opt_set(ctx->priv_data, "usage", "lowlatency", 0) < 0) {
            (void) av_opt_set(ctx->priv_data, "usage", "ultralowlatency", 0);
          }
          (void) av_opt_set(ctx->priv_data, "latency", av1 ? "lowest_latency" : "1", 0);
          (void) av_opt_set(ctx->priv_data, "quality", "speed", 0);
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
          } else if (codec->id == AV_CODEC_ID_HEVC) {
            (void) av_opt_set(ctx->priv_data, "header_insertion_mode", "idr", 0);
          }
        } else if (sv.find("qsv") != std::string_view::npos) {
          (void) av_opt_set(ctx->priv_data, "preset", "veryfast", 0);
          (void) av_opt_set(ctx->priv_data, "async_depth", "1", 0);
        } else if (sv.ends_with("_vaapi")) {
          // Zero B-frames, low-latency async depth, and in-band IDR headers.
          (void) av_opt_set(ctx->priv_data, "async_depth", "1", 0);
          (void) av_opt_set(ctx->priv_data, "idr_interval", "0", 0);
          if (av_opt_set(ctx->priv_data, "rc_mode", "CBR", 0) < 0) {
            (void) av_opt_set(ctx->priv_data, "rc_mode", "VBR", 0);
          }
          if (codec->id == AV_CODEC_ID_H264 || codec->id == AV_CODEC_ID_HEVC) {
            (void) av_opt_set(ctx->priv_data, "aud", "0", 0);
          }
        }
      }

      if (avcodec_open2(ctx, codec, nullptr) < 0) {
        avcodec_free_context(&ctx);
        return false;
      }

      AVFrame *frm = av_frame_alloc();
      AVPacket *packet = av_packet_alloc();
#if defined(__linux__)
      AVFrame *hw_frm = (ctx->pix_fmt == AV_PIX_FMT_VAAPI) ? av_frame_alloc() : nullptr;
#endif
      if (frm == nullptr || packet == nullptr
#if defined(__linux__)
          || (ctx->pix_fmt == AV_PIX_FMT_VAAPI && hw_frm == nullptr)
#endif
      ) {
        if (frm != nullptr) av_frame_free(&frm);
        if (packet != nullptr) av_packet_free(&packet);
#if defined(__linux__)
        if (hw_frm != nullptr) av_frame_free(&hw_frm);
#endif
        avcodec_free_context(&ctx);
        return false;
      }
      set_desktop_sdr(*frm);
      frm->format = (ctx->pix_fmt == AV_PIX_FMT_VAAPI) ? AV_PIX_FMT_NV12 : ctx->pix_fmt;
      frm->width = ctx->width;
      frm->height = ctx->height;
      if (ctx->pix_fmt != AV_PIX_FMT_D3D11 && av_frame_get_buffer(frm, 32) < 0) {
        av_frame_free(&frm);
        av_packet_free(&packet);
#if defined(__linux__)
        if (hw_frm != nullptr) av_frame_free(&hw_frm);
#endif
        avcodec_free_context(&ctx);
        return false;
      }

      close();
#if defined(_WIN32)
      gpu = std::move(hw);
#elif defined(__linux__)
      hw_frame = hw_frm;
#endif
      codec_ctx = ctx;
      yuv_frame = frm;
      conversion_flags = source ? source->experiments & conversion_options : 0;
      pkt = packet;
      width = static_cast<uint32_t>(ctx->width);
      height = static_cast<uint32_t>(ctx->height);
      fps = static_cast<uint32_t>(safe_fps);
      rate.opened(kbps);
      rate_control.opened(rate.current(), now_steady_us(), reopen_pending && encoder_name == name);
      reopen_pending = false;
      encoder_name = name;
      force_next_idr = true;
      next_pts = 0;
      return true;
    }
#endif
  };

  HostVideoEncoder::HostVideoEncoder() : impl_(std::make_unique<Impl>()) {}
  HostVideoEncoder::~HostVideoEncoder() = default;

  bool HostVideoEncoder::uses_gpu_input() const noexcept {
#if defined(VIBE_HAS_FFMPEG) && defined(_WIN32)
    return impl_->gpu != nullptr;
#elif defined(VIBE_HAS_FFMPEG) && defined(__APPLE__)
    return impl_->apple != nullptr;
#elif defined(VIBE_HAS_FFMPEG) && defined(__linux__)
    return impl_->codec_ctx != nullptr && impl_->codec_ctx->pix_fmt == AV_PIX_FMT_VAAPI;
#else
    return false;
#endif
  }

  bool HostVideoEncoder::is_open() const noexcept {
#if defined(VIBE_HAS_FFMPEG)
#if defined(__APPLE__)
    if (impl_->apple) return true;
#endif
    return impl_->codec_ctx != nullptr;
#else
    return false;
#endif
  }

  std::string HostVideoEncoder::active_encoder_name() const {
    return impl_->encoder_name;
  }

  uint32_t HostVideoEncoder::configured_width() const noexcept {
    return impl_->width;
  }

  uint32_t HostVideoEncoder::configured_height() const noexcept {
    return impl_->height;
  }

  bool HostVideoEncoder::refresh_due() const noexcept {
#if defined(VIBE_HAS_FFMPEG)
    const auto *ctx = impl_->codec_ctx;
    return impl_->reopen_pending || (ctx && ctx->gop_size > 0 && impl_->next_pts > 0 &&
      impl_->next_pts % ctx->gop_size == 0);
#else
    return false;
#endif
  }

  void HostVideoEncoder::request_idr() noexcept {
    impl_->force_next_idr = true;
  }

  void HostVideoEncoder::update_bitrate_kbps(uint32_t bitrate_kbps) noexcept {
    impl_->rate.recommend(bitrate_kbps);
#if defined(VIBE_HAS_FFMPEG)
#if defined(__APPLE__)
    if (impl_->apple) impl_->apple->set_bitrate(impl_->rate.current());
#endif
    // Apply on the encoder thread with a valid source in configure().
#endif
  }

  uint32_t HostVideoEncoder::bitrate_recommendation() const noexcept {
    return impl_->rate.recommendation();
  }

  bool HostVideoEncoder::configure(
    uint32_t width,
    uint32_t height,
    uint32_t fps,
    uint32_t bitrate_kbps,
    bool prefer_hevc,
    const CapturedDesktopFrame *source,
    uint32_t negotiated_codec
  ) {
    if (negotiated_codec > 3) return false;
    const auto logical_w=std::max(160U,width & ~1U),logical_h=std::max(120U,height & ~1U);
    const bool center=source && (source->experiments & video::experiment::fixed_center);
    if (center && (logical_w<320 || logical_h<240 || logical_w>8192 || logical_h>8192)) return false;
    const uint32_t even_w = center ? video::FixedAxis{logical_w}.coded() : logical_w;
    const uint32_t even_h = center ? video::FixedAxis{logical_h}.coded() : logical_h;
#if defined(VIBE_HAS_FFMPEG)
    bool matching_source = true;
#if defined(_WIN32)
    auto *texture = source ? source->gpu_bgra : nullptr;
    matching_source = impl_->gpu ? impl_->gpu->matches(texture) : !texture;
#elif defined(__APPLE__)
    if (source && source->apple_pixel) {
      if (center || negotiated_codec == 3 || source->width != even_w || source->height != even_h) return false;
      const uint32_t safe_fps = std::clamp(fps, 15U, 240U);
      if (impl_->apple && impl_->width == even_w && impl_->height == even_h &&
          impl_->fps == safe_fps && impl_->rate.matches(bitrate_kbps) &&
          impl_->prefer_hevc == prefer_hevc && impl_->negotiated_codec == negotiated_codec)
        return impl_->apple->set_bitrate(impl_->rate.current());
      auto encoder = std::make_unique<AppleVideoEncoder>();
      const bool hevc = negotiated_codec == 2 || (prefer_hevc && !negotiated_codec);
      if (!encoder->open(even_w, even_h, safe_fps, impl_->rate.for_limit(bitrate_kbps), hevc)) return false;
      impl_->close();
      impl_->apple = std::move(encoder);
      impl_->width = impl_->logical_width = even_w;
      impl_->height = impl_->logical_height = even_h;
      impl_->fps = safe_fps;
      impl_->rate.opened(bitrate_kbps);
      impl_->prefer_hevc = prefer_hevc;
      impl_->negotiated_codec = negotiated_codec;
      impl_->encoder_name = hevc ? "hevc_videotoolbox" : "h264_videotoolbox";
      impl_->force_next_idr = true;
      impl_->next_pts = 0;
      return true;
    }
#elif defined(__linux__)
    if (impl_->codec_ctx && impl_->codec_ctx->pix_fmt == AV_PIX_FMT_VAAPI &&
        source && !source->gpu_encode_allowed) {
      matching_source = false;
    }
#endif
    // AMF and several other backends only read rate control and time_base
    // at open. Keep the user's requested cap separate from transient ABR.
    matching_source = matching_source && impl_->conversion_flags ==
      (source ? source->experiments & Impl::conversion_options : 0) &&
      impl_->logical_width == logical_w && impl_->logical_height == logical_h;
    if (matching_source && impl_->codec_ctx != nullptr && impl_->width == even_w && impl_->height == even_h &&
        impl_->fps == std::clamp(fps, 15U, 240U) && impl_->rate.matches(bitrate_kbps) &&
        impl_->prefer_hevc == prefer_hevc && impl_->negotiated_codec == negotiated_codec) {
      const auto now = now_steady_us();
      const auto target = impl_->rate.current();
      const auto change = impl_->rate_control.decide(impl_->encoder_name, target, bitrate_kbps, now);
      if (change != EncoderRateControl::Change::Reopen) impl_->reopen_pending = false;
      if (change == EncoderRateControl::Change::Update) {
        auto *ctx = impl_->codec_ctx;
        const auto bps = Impl::rate_bits(target, impl_->conversion_flags);
        ctx->bit_rate = ctx->rc_max_rate = bps;
        ctx->rc_buffer_size = EncoderRateControl::reservoir(bps, impl_->fps, target < bitrate_kbps / 2);
        ctx->rc_initial_buffer_occupancy = std::min(ctx->rc_buffer_size, ctx->rc_initial_buffer_occupancy);
        impl_->rate_control.updated(target, now);
      } else if (change == EncoderRateControl::Change::Reopen) {
        // Announce the reset one tick in advance. Its setup must fit the
        // recovery deadline and not lower the steady-state estimate.
        if (!impl_->reopen_pending) {
          impl_->reopen_pending = true;
          return true;
        }
        // The original encoder and its references remain live until the
        // replacement, including its D3D11 input surfaces, has opened.
        const auto name = impl_->encoder_name;
        if (!impl_->try_open_named_encoder(name.c_str(), even_w, even_h, fps, bitrate_kbps, source)) {
          impl_->reopen_pending = false;
          impl_->rate_control.failed(now);
        }
      }
      return true;
    }

#if defined(__linux__)
    static constexpr std::array<const char *, 6> kHevcCandidates {
      "hevc_vaapi", "hevc_nvenc", "hevc_amf", "hevc_qsv", "hevc_mf", "libx265"
    };
    static constexpr std::array<const char *, 8> kH264Candidates {
      "h264_vaapi", "h264_nvenc", "h264_amf", "h264_qsv", "h264_mf", "libx264", "libopenh264", "h264_v4l2m2m"
    };
#else
    static constexpr std::array<const char *, 5> kHevcCandidates {
      "hevc_nvenc", "hevc_amf", "hevc_qsv", "hevc_mf", "libx265"
    };
    static constexpr std::array<const char *, 7> kH264Candidates {
      "h264_nvenc", "h264_amf", "h264_qsv", "h264_mf", "libx264", "libopenh264", "h264_v4l2m2m"
    };
#endif

    const auto open = [&](const char *name) {
      if (!impl_->try_open_named_encoder(name, even_w, even_h, fps, bitrate_kbps, source)) return false;
      impl_->logical_width=logical_w;
      impl_->logical_height=logical_h;
      impl_->negotiated_codec=negotiated_codec;
      impl_->prefer_hevc=prefer_hevc;
      return true;
    };
    if (negotiated_codec >= 2) {
#if defined(__APPLE__)
      if (negotiated_codec == 2) return open("libx265");
#endif
      // Never put AVC bytes on an agreed HEVC or AV1 track. In particular,
      // OBU payloads must not go through an Annex-B packet scanner.
#if defined(__linux__)
      const auto names = negotiated_codec == 3 ?
        std::array<const char *, 4>{"av1_vaapi", "av1_nvenc", "av1_amf", "av1_qsv"} :
        std::array<const char *, 4>{"hevc_vaapi", "hevc_nvenc", "hevc_amf", "hevc_qsv"};
#else
      const auto names = negotiated_codec == 3 ?
        std::array<const char *, 3>{"av1_nvenc", "av1_amf", "av1_qsv"} :
        std::array<const char *, 3>{"hevc_nvenc", "hevc_amf", "hevc_qsv"};
#endif
      for (auto name : names) {
        if (open(name)) return true;
      }
      return false;
    }
    if (prefer_hevc && !negotiated_codec) {
      for (const char *cand : kHevcCandidates) {
        if (open(cand)) return true;
      }
    }
    for (const char *cand : kH264Candidates) {
      if (open(cand)) return true;
    }
    if (const AVCodec *generic = avcodec_find_encoder(AV_CODEC_ID_H264); generic != nullptr) {
      if (open(generic->name)) return true;
    }
    return false;
#else
    (void) even_w;
    (void) even_h;
    (void) fps;
    (void) bitrate_kbps;
    (void) prefer_hevc;
    (void) source;
    return false;
#endif
  }

  bool HostVideoEncoder::encode_bgra_frame(const CapturedDesktopFrame &raw, EncodedAccessUnit &out_au) {
    out_au.annex_b_bytes.clear();
    out_au.is_keyframe = false;
    out_au.experiments_used = 0;
    out_au.encode_dur_us = out_au.convert_dur_us = 0;
    if (raw.width == 0U || raw.height == 0U) {
      return false;
    }
#if defined(VIBE_HAS_FFMPEG)
    if (!is_open()) {
      if (!configure(raw.width, raw.height, impl_->fps, impl_->rate.current(), impl_->prefer_hevc, &raw)) {
        return false;
      }
    }
    const uint64_t t0 = now_steady_us();
#if defined(__APPLE__)
    if (impl_->apple) {
      const bool ok = raw.width == impl_->width && raw.height == impl_->height &&
        impl_->apple->encode(raw, out_au, impl_->next_pts++, impl_->force_next_idr);
      impl_->force_next_idr = !ok;
      out_au.encode_dur_us = uint32_t(std::max<uint64_t>(1, now_steady_us() - t0));
      return ok;
    }
#endif
    const bool center = (impl_->conversion_flags & video::experiment::fixed_center) != 0;
    if (center) out_au.experiments_used |= video::experiment::fixed_center;
    AVFrame *input = impl_->yuv_frame;
#if defined(_WIN32)
    if (impl_->gpu) {
      input = impl_->gpu->convert(*impl_->codec_ctx,raw.gpu_bgra,raw.stretch_to_fit,raw.sdr_white,
                                  impl_->logical_width,impl_->logical_height);
      if (impl_->gpu->used_fusion()) out_au.experiments_used |= video::experiment::fused_color;
      if (!input) return false;
    } else
#endif
    {
      auto *mapped = &raw;
      if (center) {
        if (!impl_->cpu_mapper) impl_->cpu_mapper=std::make_unique<SpatialInput>();
        mapped=impl_->cpu_mapper->map(raw,impl_->logical_width,impl_->logical_height);
        if (!mapped) return false;
      }
      const auto &src=*mapped;
      const auto pixels = src.pixels();
      if (src.stride_bytes < static_cast<uint64_t>(src.width) * 4U ||
          pixels.size() < static_cast<uint64_t>(src.stride_bytes) * src.height ||
          av_frame_make_writable(impl_->yuv_frame) < 0) {
        return false;
      }

      StreamViewport area {0, 0, int(src.width), int(src.height)};
      area.fit(impl_->codec_ctx->width, impl_->codec_ctx->height, src.stretch_to_fit);
      const auto sw_fmt = static_cast<AVPixelFormat>(impl_->yuv_frame->format);
      const std::array<int,5> layout {int(src.width), int(src.height), area.content_w,
                                      area.content_h, int(sw_fmt)};
      if (!impl_->sws_ctx || layout != impl_->sws_layout) {
        impl_->sws_ctx = sws_getCachedContext(
          impl_->sws_ctx, layout[0], layout[1], AV_PIX_FMT_BGRA, area.content_w, area.content_h,
          sw_fmt, SWS_FAST_BILINEAR, nullptr, nullptr, nullptr);
        if (!set_desktop_matrix(impl_->sws_ctx)) {
          sws_freeContext(impl_->sws_ctx);
          impl_->sws_ctx = nullptr;
          return false;
        }
        impl_->sws_layout = layout;
      }

      const uint8_t *in_slices[4] = {pixels.data(), nullptr, nullptr, nullptr};
      const int in_strides[4] = {static_cast<int>(src.stride_bytes), 0, 0, 0};
      AVFrame *frame = impl_->yuv_frame;
      uint8_t *planes[4] = {frame->data[0], frame->data[1], frame->data[2], nullptr};
      if (area.needs_bars()) {
        const ptrdiff_t strides[4] = {frame->linesize[0], frame->linesize[1], frame->linesize[2], 0};
        if (av_image_fill_black(planes, strides, sw_fmt, AVCOL_RANGE_MPEG, frame->width, frame->height) < 0) return false;
        planes[0] += area.top * strides[0] + area.left;
        planes[1] += (area.top / 2) * strides[1] + (sw_fmt == AV_PIX_FMT_NV12 ? area.left : area.left / 2);
        if (planes[2]) planes[2] += (area.top / 2) * strides[2] + area.left / 2;
      }
      if (sws_scale(
        impl_->sws_ctx,
        in_slices,
        in_strides,
        0,
        static_cast<int>(src.height),
        planes,
        impl_->yuv_frame->linesize
      ) != area.content_h) return false;
#if defined(__linux__)
      if (impl_->codec_ctx->pix_fmt == AV_PIX_FMT_VAAPI) {
        if (!impl_->hw_frame || !impl_->codec_ctx->hw_frames_ctx) return false;
        av_frame_unref(impl_->hw_frame);
        if (av_hwframe_get_buffer(impl_->codec_ctx->hw_frames_ctx, impl_->hw_frame, 0) < 0 ||
            av_hwframe_transfer_data(impl_->hw_frame, impl_->yuv_frame, 0) < 0) {
          return false;
        }
        set_desktop_sdr(*impl_->hw_frame);
        input = impl_->hw_frame;
      }
#endif
    }
    out_au.convert_dur_us = static_cast<uint32_t>(now_steady_us() - t0);
    input->pts = impl_->next_pts;
    // The codec's GOP already limits the refresh interval. A second
    // independent periodic IDR schedule causes back-to-back refreshes.
    if (impl_->force_next_idr) {
      input->pict_type = AV_PICTURE_TYPE_I;
    } else {
      input->pict_type = AV_PICTURE_TYPE_NONE;
    }

    const int submitted = avcodec_send_frame(impl_->codec_ctx, input);
    if (submitted < 0) {
      if (submitted != AVERROR(EAGAIN)) impl_->rate_control.rejected_change();
      return false;
    }
    impl_->force_next_idr = false;
    ++impl_->next_pts;

    while (true) {
      const int rc = avcodec_receive_packet(impl_->codec_ctx, impl_->pkt);
      if (rc < 0) {
        if (rc != AVERROR(EAGAIN)) impl_->rate_control.rejected_change();
        break;
      }
      const bool key = (impl_->pkt->flags & AV_PKT_FLAG_KEY) != 0;
      if (key) {
        out_au.is_keyframe = true;
        const auto *ed = impl_->codec_ctx->extradata;
        const int ed_sz = impl_->codec_ctx->extradata_size;
        const bool ed_is_annex_b = ed != nullptr && ed_sz >= 4 &&
          ed[0] == 0x00 && ed[1] == 0x00 &&
          (ed[2] == 0x01 || (ed[2] == 0x00 && ed[3] == 0x01));
        if (impl_->codec_ctx->codec_id != AV_CODEC_ID_AV1 && ed_is_annex_b && out_au.annex_b_bytes.empty() &&
            !has_annex_b_config(*impl_->pkt, impl_->codec_ctx->codec_id == AV_CODEC_ID_HEVC)) {
          out_au.annex_b_bytes.insert(
            out_au.annex_b_bytes.end(),
            ed,
            ed + ed_sz
          );
        }
      }
      if (impl_->pkt->data != nullptr && impl_->pkt->size > 0) {
        out_au.annex_b_bytes.insert(
          out_au.annex_b_bytes.end(),
          impl_->pkt->data,
          impl_->pkt->data + impl_->pkt->size
        );
      }
      av_packet_unref(impl_->pkt);
    }

    const auto done = now_steady_us();
    impl_->rate_control.observe(done, out_au.annex_b_bytes.size(), out_au.is_keyframe);
    out_au.encode_dur_us = static_cast<uint32_t>(std::max<uint64_t>(1U, done - t0));
    return !out_au.annex_b_bytes.empty();
#else
    return false;
#endif
  }

  HostVideoEncoder::HardwareSupport HostVideoEncoder::probe_support() {
    HardwareSupport support {}; // Software AVC remains an ordinary fallback.
#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
    Microsoft::WRL::ComPtr<ID3D11Device> device;
    Microsoft::WRL::ComPtr<ID3D11DeviceContext> context;
    if (FAILED(D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr,
      D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT, nullptr, 0,
      D3D11_SDK_VERSION, &device, nullptr, &context))) return support;
    D3D11_TEXTURE2D_DESC d {};
    d.Width = 1280;
    d.Height = 720;
    d.MipLevels = d.ArraySize = d.SampleDesc.Count = 1;
    d.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
    d.BindFlags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
    Microsoft::WRL::ComPtr<ID3D11Texture2D> blank;
    Microsoft::WRL::ComPtr<ID3D11RenderTargetView> view;
    if (FAILED(device->CreateTexture2D(&d, nullptr, &blank)) ||
        FAILED(device->CreateRenderTargetView(blank.Get(), nullptr, &view))) return support;
    constexpr float black[4] {0,0,0,1};
    context->ClearRenderTargetView(view.Get(), black);
    CapturedDesktopFrame frame {};
    frame.width = d.Width;
    frame.height = d.Height;
    frame.gpu_bgra = blank.Get();
    for (uint32_t codec : {1U,2U,3U}) {
      HostVideoEncoder probe;
      EncodedAccessUnit au;
      if (probe.configure(d.Width, d.Height, 60, 10000, false, &frame, codec) &&
          probe.uses_gpu_input() && probe.encode_bgra_frame(frame, au) && au.is_keyframe &&
          probe.encode_bgra_frame(frame, au)) {
        probe.request_idr();
        if (probe.encode_bgra_frame(frame, au) && au.is_keyframe) support.codecs |= 1U << (codec-1);
      }
    }
    // Validate each acceleration path independently. Reuse the private
    // probe device and blank texture. This never reads a user display.
    if (support.codecs) {
      namespace xp = video::experiment;
      D3D11Damage damage;
      DesktopRect region {0, 0, 16, 16};
      const bool equal = damage.classify(device.Get(), context.Get(), blank.Get(), blank.Get(),
                                         1, &region, true) == 0;
      if (equal && damage.parallel_active()) support.transforms |= xp::parallel_damage;
      FrameReuse cache;
      cache.committed();
      for (int i = 0; i < 2; ++i)
        cache.before_write(device.Get(), context.Get(), blank.Get(), {0, 0, 16, 16}, d.Width, d.Height, true);
      if (equal && cache.same(damage, device.Get(), context.Get(), blank.Get(), true))
        support.transforms |= xp::frame_reuse;
      FusedColor fusion;
      if (fusion.open(device.Get())) support.transforms |= xp::fused_color;
      SpatialInput projection;
      if (projection.map(frame, 320, 240)) support.transforms |= xp::fixed_center;
    }
#elif defined(__APPLE__) && defined(VIBE_HAS_FFMPEG)
    const auto frame = AppleVideoEncoder::probe_frame();
    if (!frame.apple_pixel) return support;
    for (const auto codec : {1u, 2u}) {
      HostVideoEncoder probe;
      EncodedAccessUnit au;
      if (!probe.configure(frame.width, frame.height, 60, 10000, false, &frame, codec) ||
          !probe.encode_bgra_frame(frame, au) || !au.is_keyframe || !probe.encode_bgra_frame(frame, au)) continue;
      probe.request_idr();
      if (probe.encode_bgra_frame(frame, au) && au.is_keyframe) support.codecs |= 1u << (codec - 1);
    }
#elif defined(__linux__) && defined(VIBE_HAS_FFMPEG)
    CapturedDesktopFrame frame {};
    frame.width = 1280U;
    frame.height = 720U;
    frame.stride_bytes = frame.width * 4U;
    frame.bgra_pixels.assign(static_cast<std::size_t>(frame.stride_bytes) * frame.height, 0U);
    for (uint32_t codec : {1U, 2U, 3U}) {
      HostVideoEncoder probe;
      EncodedAccessUnit au;
      if (probe.configure(frame.width, frame.height, 60U, 10000U, false, &frame, codec) &&
          probe.uses_gpu_input() && probe.encode_bgra_frame(frame, au) && au.is_keyframe &&
          probe.encode_bgra_frame(frame, au)) {
        probe.request_idr();
        if (probe.encode_bgra_frame(frame, au) && au.is_keyframe) support.codecs |= 1U << (codec - 1U);
      }
    }
#endif
    return support;
  }

  std::string HostVideoEncoder::probe_working_encoder_label(bool prefer_hevc) {
    HostVideoEncoder probe;
#if defined(__APPLE__) && defined(VIBE_HAS_FFMPEG)
    const auto frame = AppleVideoEncoder::probe_frame();
    if (frame.apple_pixel && probe.configure(frame.width, frame.height, 60, 10000, prefer_hevc, &frame))
      return probe.active_encoder_name();
#elif defined(__linux__) && defined(VIBE_HAS_FFMPEG)
    CapturedDesktopFrame frame {};
    frame.width = 640U;
    frame.height = 360U;
    frame.stride_bytes = frame.width * 4U;
    frame.bgra_pixels.assign(static_cast<std::size_t>(frame.stride_bytes) * frame.height, 0U);
    if (probe.configure(frame.width, frame.height, 60U, 10000U, prefer_hevc, &frame)) {
      if (!probe.uses_gpu_input()) return probe.active_encoder_name();
      EncodedAccessUnit au;
      if (probe.encode_bgra_frame(frame, au) && au.is_keyframe) {
        return probe.active_encoder_name();
      }
      frame.gpu_encode_allowed = false;
      if (probe.configure(frame.width, frame.height, 60U, 10000U, prefer_hevc, &frame)) {
        return probe.active_encoder_name();
      }
    }
    return "unavailable";
#endif
    if (probe.configure(640U, 360U, 60U, 10000U, prefer_hevc)) {
      return probe.active_encoder_name();
    }
    return "unavailable";
  }

}  // namespace vibe::host_daemon
