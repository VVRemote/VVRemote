/**
 * @file desktop/stage-worker/src/host_video_encoder.cpp
 * @brief Implementation of `HostVideoEncoder` using `libavcodec` + `libswscale`.
 */
#include "host_video_encoder.h"
#include "host_encoder_catalog.h"
#include "host_chroma_probe.h"
#include "host_linux_encoder.h"
#include "desktop_sdr.h"
#include "encoder_bitrate.h"
#include "amf_encoder.h"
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
#include <cstring>
#include <string_view>

#if defined(VIBE_HAS_FFMPEG)
extern "C" {
  #include <libavcodec/avcodec.h>
  #include <libavutil/imgutils.h>
  #include <libavutil/opt.h>
  #include <libswscale/swscale.h>
}
#endif

namespace vibe::host_daemon {

  namespace {

#if defined(VIBE_HAS_FFMPEG)
    uint64_t now_steady_us() noexcept {
      using namespace std::chrono;
      return static_cast<uint64_t>(
        duration_cast<microseconds>(steady_clock::now().time_since_epoch()).count()
      );
    }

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

  }  // namespace

  struct HostVideoEncoder::Impl {
    uint32_t width = 0;
    uint32_t height = 0;
    uint32_t fps = 60;
    EncoderBitrate rate;
    EncoderRateControl rate_control;
    bool reopen_pending = false;
    bool prefer_hevc = false;
    bool hdr10 = false;
    HostEncoderSettings settings;
    bool hardware_only = false;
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
    std::unique_ptr<AmfReplacement> replacement;
#elif defined(__APPLE__)
    std::unique_ptr<AppleVideoEncoder> apple;
#elif defined(__linux__)
    LinuxEncoderDevice active;
    std::vector<LinuxEncoderDevice> failed;
    AVFrame *uploaded = nullptr;
    bool recovering = false;
#endif
    AVCodecContext *codec_ctx = nullptr;
    AVFrame *yuv_frame = nullptr;
    AVPacket *pkt = nullptr;
    SwsContext *sws_ctx = nullptr;
    std::array<int,5> sws_layout {};

    void close() noexcept {
#if defined(_WIN32)
      replacement.reset();
#endif
      if (sws_ctx != nullptr) { sws_freeContext(sws_ctx); sws_ctx = nullptr; }
      if (pkt != nullptr) av_packet_free(&pkt);
      if (yuv_frame != nullptr) av_frame_free(&yuv_frame);
      if (codec_ctx != nullptr) avcodec_free_context(&codec_ctx);
#if defined(_WIN32)
      gpu.reset();
#elif defined(__APPLE__)
      apple.reset();
#elif defined(__linux__)
      av_frame_free(&uploaded);
#endif
    }

    ~Impl() {
      close();
    }

    bool reject_frame() {
#if defined(__linux__)
      if (hardware_candidate(active.name)) {
        // Never re-submit to an encoder that could not upload a frame,
        // produce immediate output, or restart a decoder. Reopen on the
        // next paced tick so the replacement gets its own frame budget.
        failed.push_back(active);
        recovering = true;
        close();
      }
#endif
      return false;
    }

    bool try_open_named_encoder(
      const char *name, uint32_t w, uint32_t h, uint32_t target_fps, uint32_t kbps,
      const CapturedDesktopFrame *source, const HostEncoderSettings &options,
      bool use_hdr10 = false, [[maybe_unused]] bool prepare_rate = false
    ) {
      if (!options.accepts(name) || (hardware_only && !hardware_candidate(name))) return false;
      const AVCodec *codec = avcodec_find_encoder_by_name(name);
      if (!codec) return false;
#if defined(__linux__)
      for (const auto &device : linux_encoder_devices(name)) {
        if (std::find(failed.begin(), failed.end(), device) != failed.end()) continue;
        if (open_codec(codec, name, w, h, target_fps, kbps, source, options, use_hdr10, device.node)) {
          active = device;
          recovering = false;
          return true;
        }
      }
      return false;
#else
      return open_codec(codec, name, w, h, target_fps, kbps, source, options, use_hdr10, {}, prepare_rate);
#endif
    }

    bool open_codec(const AVCodec *codec, const char *name, uint32_t w, uint32_t h, uint32_t target_fps,
                    uint32_t kbps, const CapturedDesktopFrame *source, const HostEncoderSettings &options,
                    bool use_hdr10 = false, [[maybe_unused]] const std::string &render_node = {},
                    bool prepare_rate = false) {
#if defined(_WIN32)
      const auto *device_input = source && source->gpu_bgra ? source : nullptr;
      const bool is_qsv = std::string_view(name).ends_with("_qsv");
      if (device_input && !std::string_view(name).ends_with("_amf") &&
          !std::string_view(name).ends_with("_nvenc") && !is_qsv) return false;
      if (use_hdr10 && (!device_input || !codec ||
          (codec->id != AV_CODEC_ID_HEVC && codec->id != AV_CODEC_ID_AV1))) return false;
#else
      (void)source;
      if (use_hdr10) return false;
#endif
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
      if (use_hdr10) set_desktop_hdr10(*ctx);
      else set_desktop_sdr(*ctx);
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
      [[maybe_unused]] bool supports_d3d11 = false;
      [[maybe_unused]] bool supports_qsv = false;
      bool supports_yuv444p = false;
      if (supported_fmts != nullptr) {
        bool supports_yuv420p = false;
        AVPixelFormat first_fmt = supported_fmts[0];
        for (int i = 0; supported_fmts[i] != AV_PIX_FMT_NONE; ++i) {
          if (supported_fmts[i] == AV_PIX_FMT_D3D11) supports_d3d11 = true;
          if (supported_fmts[i] == AV_PIX_FMT_QSV) supports_qsv = true;
          if (supported_fmts[i] == AV_PIX_FMT_YUV420P) supports_yuv420p = true;
          if (supported_fmts[i] == AV_PIX_FMT_YUV444P) supports_yuv444p = true;
          if (supported_fmts[i] == AV_PIX_FMT_NV12) {
            first_fmt = AV_PIX_FMT_NV12;
          }
        }
        if (!supports_yuv420p && first_fmt != AV_PIX_FMT_NONE) {
          ctx->pix_fmt = first_fmt;
        }
      }
      if (options.avc444) {
        const char *profile = std::string_view(name) == "h264_nvenc" ? "high444p" : "high444";
        if (!supports_yuv444p || !ctx->priv_data || av_opt_set(ctx->priv_data, "profile", profile, 0) < 0) {
          avcodec_free_context(&ctx);
          return false;
        }
        ctx->pix_fmt = AV_PIX_FMT_YUV444P;
      }
      bool surface = false;
#if defined(_WIN32)
      std::unique_ptr<D3D11EncoderInput> hw;
      if (prepare_rate) {
        // Same device, frame pool, format and geometry. Do not retain the
        // borrowed capture texture or run shader probes on another thread.
        ctx->pix_fmt = AV_PIX_FMT_D3D11;
        ctx->hw_frames_ctx = av_buffer_ref(codec_ctx->hw_frames_ctx);
        if (!ctx->hw_frames_ctx) {
          avcodec_free_context(&ctx);
          return false;
        }
        surface = true;
      } else if (device_input) {
        hw = std::make_unique<D3D11EncoderInput>();
        const bool supports_hw = is_qsv ? supports_qsv : supports_d3d11;
        if (!supports_hw || !hw->open(*ctx, device_input->gpu_bgra,
            use_hdr10 || (device_input->experiments & video::experiment::fused_color) != 0,
            !use_hdr10 && (device_input->experiments & video::experiment::fixed_center) != 0,
            is_qsv, use_hdr10)) {
          avcodec_free_context(&ctx);
          return false;
        }
        surface = true;
      }
#elif defined(__linux__)
      if (!linux_encoder_open_input(*ctx, name, render_node)) {
        avcodec_free_context(&ctx);
        return false;
      }
      surface = ctx->pix_fmt == AV_PIX_FMT_VAAPI && ctx->hw_frames_ctx;
#endif
      const bool valid_input = options.avc444 ? !surface && ctx->pix_fmt == AV_PIX_FMT_YUV444P :
          surface || ctx->pix_fmt == AV_PIX_FMT_YUV420P || ctx->pix_fmt == AV_PIX_FMT_NV12;
      if (!valid_input) {
        avcodec_free_context(&ctx);
        return false;
      }

      ctx->bit_rate = bps;
      ctx->rc_max_rate = bps;
      // VBV is a bit reservoir, independent of the decoder frame queue.
      // One frame of VBV destroys fine text on IDRs at 144+ Hz.
      // Allow 83â€“125 ms of redistribution but never over 16 Mbit.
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
          if (options.qp) ctx->qmin = *options.qp;
          if (sv == "libx265") {
            (void) av_opt_set(ctx->priv_data, "x265-params",
                              "pools=none:frame-threads=1:open-gop=0:repeat-headers=1:log-level=error", 0);
          }
        } else if (sv == "libaom-av1") {
          (void) av_opt_set(ctx->priv_data, "usage", "realtime", 0);
          (void) av_opt_set(ctx->priv_data, "cpu-used", "8", 0);
          (void) av_opt_set(ctx->priv_data, "lag-in-frames", "0", 0);
        } else if (sv.find("nvenc") != std::string_view::npos) {
          (void) av_opt_set(ctx->priv_data, "preset", options.nvenc_preset.c_str(), 0);
          (void) av_opt_set(ctx->priv_data, "tune", "ull", 0);
          (void) av_opt_set(ctx->priv_data, "zerolatency", "1", 0);
          (void) av_opt_set(ctx->priv_data, "delay", "0", 0);
          // FFmpeg applies NVENC's QP floor in VBR. Keep the same peak
          // bitrate and VBV, and retain CBR when there is no explicit floor.
          (void) av_opt_set(ctx->priv_data, "rc", options.qp ? "vbr" : "cbr", 0);
          if (options.qp && av_opt_set_int(ctx->priv_data, "qmin", *options.qp, 0) < 0)
            ctx->qmin = *options.qp;
        } else if (sv.find("amf") != std::string_view::npos) {
          configure_amf(ctx, options, w, h, safe_fps, bps, constrained, use_hdr10);
        } else if (sv.find("qsv") != std::string_view::npos) {
          (void) av_opt_set(ctx->priv_data, "preset", options.qsv_preset.c_str(), 0);
          (void) av_opt_set(ctx->priv_data, "async_depth", "1", 0);
          if (options.qp) {
            ctx->qmin = *options.qp;
            ctx->qmax = 51;
          }
        }
        if (use_hdr10) configure_hdr10_profile(*ctx);
      }

#if defined(_WIN32)
      if (prepare_rate) {
        replacement->submit(ctx, rate.current());
        return true;
      }
      const bool opened = std::string_view(name).ends_with("_amf") ? open_amf(ctx) :
                          avcodec_open2(ctx, codec, nullptr) >= 0;
#else
      (void)prepare_rate;
      const bool opened = avcodec_open2(ctx, codec, nullptr) >= 0;
#endif
      if (!opened || (options.avc444 && ctx->pix_fmt != AV_PIX_FMT_YUV444P)) {
        avcodec_free_context(&ctx);
        return false;
      }

      AVFrame *frm = av_frame_alloc();
      AVPacket *packet = av_packet_alloc();
      if (frm == nullptr || packet == nullptr) {
        if (frm != nullptr) av_frame_free(&frm);
        if (packet != nullptr) av_packet_free(&packet);
        avcodec_free_context(&ctx);
        return false;
      }
      if (use_hdr10) set_desktop_hdr10(*frm);
      else set_desktop_sdr(*frm);
      frm->format = ctx->pix_fmt == AV_PIX_FMT_VAAPI ? AV_PIX_FMT_NV12 : ctx->pix_fmt;
      frm->width = ctx->width;
      frm->height = ctx->height;
      if (ctx->pix_fmt != AV_PIX_FMT_D3D11 && ctx->pix_fmt != AV_PIX_FMT_QSV &&
          av_frame_get_buffer(frm, 32) < 0) {
        av_frame_free(&frm);
        av_packet_free(&packet);
        avcodec_free_context(&ctx);
        return false;
      }

      close();
#if defined(_WIN32)
      gpu = std::move(hw);
#endif
      codec_ctx = ctx;
      yuv_frame = frm;
      conversion_flags = source ? source->experiments & conversion_options : 0;
      hdr10 = use_hdr10;
      pkt = packet;
      width = static_cast<uint32_t>(ctx->width);
      height = static_cast<uint32_t>(ctx->height);
      fps = static_cast<uint32_t>(safe_fps);
      rate.opened(kbps);
      rate_control.opened(rate.current(), now_steady_us(), reopen_pending && encoder_name == name);
      reopen_pending = false;
      encoder_name = name;
      settings = options;
      force_next_idr = true;
      next_pts = 0;
      return true;
    }
#endif
  };

  HostVideoEncoder::HostVideoEncoder() : impl_(std::make_unique<Impl>()) {}
  HostVideoEncoder::~HostVideoEncoder() = default;

  std::vector<std::string> HostVideoEncoder::available_vendors() {
    std::vector<std::string> result;
#if defined(VIBE_HAS_FFMPEG) && defined(__APPLE__)
    result.emplace_back("vt");
#elif defined(VIBE_HAS_FFMPEG)
    for (const auto vendor : {"nvenc", "qsv", "amd", "vaapi", "sw"}) {
      const HostEncoderSettings options {vendor};
      const auto compiled = [&](const char *name) {
        return (std::string_view(name).starts_with("lib") == (options.vendor == "sw")) &&
               options.accepts(name) && avcodec_find_encoder_by_name(name);
      };
      for (const auto codec : {1U, 2U, 3U}) {
        const auto names = encoder_candidates(codec);
        if (std::any_of(names.begin(), names.end(), compiled)) {
          result.emplace_back(vendor);
          break;
        }
      }
    }
#endif
    return result;
  }

  const std::vector<std::string> &HostVideoEncoder::working_vendors() {
    // A registered encoder may have no usable driver. Require an independent
    // refresh, a subsequent frame and another refresh. Never count a successful
    // software fallback as evidence of support for the requested hardware.
    static const auto verified = [] {
      std::vector<std::string> result;
#if defined(VIBE_HAS_FFMPEG) && !defined(__APPLE__)
      for (const auto &vendor : available_vendors()) {
        HostEncoderSettings settings;
        settings.vendor = vendor;
        for (const auto codec : {1U, 2U, 3U}) {
          if (probe_cpu_input(codec, settings, vendor != "sw").empty()) continue;
          result.push_back(vendor);
          break;
        }
      }
#elif defined(__APPLE__) && defined(VIBE_HAS_FFMPEG)
      if (probe_support().codecs) result.emplace_back("vt");
#endif
      return result;
    }();
    return verified;
  }

  bool HostVideoEncoder::is_hardware_encoder() const noexcept {
    return is_open() && hardware_candidate(impl_->encoder_name);
  }

  bool HostVideoEncoder::uses_gpu_input() const noexcept {
#if defined(VIBE_HAS_FFMPEG) && defined(_WIN32)
    return impl_->gpu != nullptr;
#elif defined(VIBE_HAS_FFMPEG) && defined(__APPLE__)
    return impl_->apple != nullptr;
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

  HostEncoderSettings HostVideoEncoder::active_settings() const {
    return impl_->settings;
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
    if (ctx && ctx->gop_size > 0 && impl_->next_pts > 0 && impl_->next_pts % ctx->gop_size == 0)
      return true;
#if defined(_WIN32)
    // ABR may have reversed between announcing a handoff and pacing it.
    if (impl_->reopen_pending && impl_->replacement)
      return impl_->replacement->ready_for(impl_->rate_control.applied(), impl_->rate.current());
#endif
    return impl_->reopen_pending;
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
    uint32_t width, uint32_t height, uint32_t fps, uint32_t bitrate_kbps, bool prefer_hevc,
    const CapturedDesktopFrame *source, uint32_t negotiated_codec, const HostEncoderSettings &settings, bool hdr10
  ) {
    if (negotiated_codec > 3) return false;
    if (hdr10 && (negotiated_codec == 1 || settings.avc444)) return false;
    if (settings.avc444 && (negotiated_codec != 1 || (source && source->experiments))) return false;
    const auto logical_w=std::max(160U,width & ~1U),logical_h=std::max(120U,height & ~1U);
    const bool center=!hdr10 && source && (source->experiments & video::experiment::fixed_center);
    if (center && (logical_w<320 || logical_h<240 || logical_w>8192 || logical_h>8192)) return false;
    const uint32_t even_w = center ? video::FixedAxis{logical_w}.coded() : logical_w;
    const uint32_t even_h = center ? video::FixedAxis{logical_h}.coded() : logical_h;
#if defined(VIBE_HAS_FFMPEG)
    // Skip normalization and string copies on the steady-state frame path.
    const auto normalized = impl_->settings == settings
        ? std::nullopt : std::optional{sanitize_encoder_settings(settings)};
    const auto &clean_settings = normalized ? *normalized : settings;
    bool matching_source = !normalized || impl_->settings == clean_settings;
#if defined(_WIN32)
    auto *texture = source ? source->gpu_bgra : nullptr;
    if (settings.avc444 && texture) return false;
    matching_source = matching_source && (impl_->gpu ? impl_->gpu->matches(texture, hdr10) : (!texture && !hdr10));
#elif defined(__linux__)
    if (!matching_source || impl_->logical_width != logical_w || impl_->logical_height != logical_h ||
        impl_->negotiated_codec != negotiated_codec) impl_->failed.clear();
#elif defined(__APPLE__)
    if (source && source->apple_pixel) {
      if (settings.avc444) return false;
      if (center || negotiated_codec == 3 || source->width != even_w || source->height != even_h) return false;
      const bool hevc = negotiated_codec == 2 || (prefer_hevc && !negotiated_codec);
      if (!clean_settings.accepts(hevc ? "hevc_videotoolbox" : "h264_videotoolbox")) return false;
      const uint32_t safe_fps = std::clamp(fps, 15U, 240U);
      if (matching_source && impl_->apple && impl_->width == even_w && impl_->height == even_h &&
          impl_->fps == safe_fps && impl_->rate.matches(bitrate_kbps) &&
          impl_->prefer_hevc == prefer_hevc && impl_->negotiated_codec == negotiated_codec)
        return impl_->apple->set_bitrate(impl_->rate.current());
      auto encoder = std::make_unique<AppleVideoEncoder>();
      if (!encoder->open(even_w, even_h, safe_fps, impl_->rate.for_limit(bitrate_kbps), hevc)) return false;
      impl_->close();
      impl_->apple = std::move(encoder);
      impl_->width = impl_->logical_width = even_w;
      impl_->height = impl_->logical_height = even_h;
      impl_->fps = safe_fps;
      impl_->rate.opened(bitrate_kbps);
      impl_->prefer_hevc = prefer_hevc;
      impl_->settings = clean_settings;
      impl_->negotiated_codec = negotiated_codec;
      impl_->encoder_name = hevc ? "hevc_videotoolbox" : "h264_videotoolbox";
      impl_->force_next_idr = true;
      impl_->next_pts = 0;
      return true;
    }
#endif
    // AMF and several other backends only read rate control and time_base
    // at open. Keep the user's requested cap separate from transient ABR.
    matching_source = matching_source && impl_->hdr10 == hdr10 && impl_->conversion_flags ==
      (source ? source->experiments & Impl::conversion_options : 0) &&
      impl_->logical_width == logical_w && impl_->logical_height == logical_h;
    if (matching_source && impl_->codec_ctx != nullptr && impl_->width == even_w && impl_->height == even_h &&
        impl_->fps == std::clamp(fps, 15U, 240U) && impl_->rate.matches(bitrate_kbps) &&
        impl_->prefer_hevc == prefer_hevc && impl_->negotiated_codec == negotiated_codec) {
      const auto now = now_steady_us();
      const auto target = impl_->rate.current();
      const auto change = impl_->rate_control.decide(impl_->encoder_name, target, bitrate_kbps, now);
#if defined(_WIN32)
      if (impl_->gpu && impl_->encoder_name.ends_with("_amf")) {
        const bool needed = change == EncoderRateControl::Change::Reopen;
        if (!needed && !impl_->replacement) return true;
        if (!impl_->replacement) {
          try {
            impl_->replacement = std::make_unique<AmfReplacement>();
          } catch (const std::system_error &) {
            impl_->rate_control.failed(now);
            return true;
          }
        }
        uint32_t opened = 0;
        const auto step = impl_->replacement->poll(impl_->codec_ctx, impl_->rate_control.applied(),
          needed ? target : 0, impl_->reopen_pending, opened);
        // Arm a recovery slot only once the new driver session is ready.
        impl_->reopen_pending = step == AmfReplacement::Result::Announce;
        if (step == AmfReplacement::Result::Switched) {
          impl_->rate_control.opened(opened, now, true);
          impl_->force_next_idr = true;
          impl_->next_pts = 0;
        } else if (step == AmfReplacement::Result::Failed ||
                   (step == AmfReplacement::Result::Idle && needed && !impl_->try_open_named_encoder(
                     impl_->encoder_name.c_str(), even_w, even_h, fps, bitrate_kbps, source, clean_settings,
                     hdr10, true))) {
          impl_->rate_control.failed(now);
        }
        return true;
      }
#endif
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
        if (!impl_->try_open_named_encoder(name.c_str(), even_w, even_h, fps, bitrate_kbps, source, clean_settings, hdr10)) {
          impl_->reopen_pending = false;
          impl_->rate_control.failed(now);
        }
      }
      return true;
    }

    const auto open = [&](uint32_t codec) {
      for (const auto *name : encoder_candidates(codec)) {
        if (!impl_->try_open_named_encoder(name, even_w, even_h, fps, bitrate_kbps, source, clean_settings, hdr10)) continue;
        impl_->logical_width = logical_w;
        impl_->logical_height = logical_h;
        impl_->negotiated_codec = negotiated_codec;
        impl_->prefer_hevc = prefer_hevc;
        return true;
      }
      return false;
    };
    if (negotiated_codec) return open(negotiated_codec);
    return (prefer_hevc && open(2)) || open(1);
#else
    (void)even_w; (void)even_h; (void)fps; (void)bitrate_kbps; (void)prefer_hevc; (void)source; (void)settings;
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
      if (!configure(impl_->logical_width ? impl_->logical_width : raw.width,
                     impl_->logical_height ? impl_->logical_height : raw.height, impl_->fps,
                     impl_->rate.current(), impl_->prefer_hevc, &raw, impl_->negotiated_codec, impl_->settings,
                     impl_->hdr10)) {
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
      // swscale always targets ordinary memory. VAAPI consumes the NV12
      // staging image only after the bars, projection and colour conversion.
      const auto fmt = static_cast<AVPixelFormat>(impl_->yuv_frame->format);
      const std::array<int,5> layout {int(src.width), int(src.height), area.content_w,
                                      area.content_h, int(fmt)};
      if (!impl_->sws_ctx || layout != impl_->sws_layout) {
        impl_->sws_ctx = sws_getCachedContext(
          impl_->sws_ctx, layout[0], layout[1], AV_PIX_FMT_BGRA, area.content_w, area.content_h,
          fmt, SWS_FAST_BILINEAR | (fmt == AV_PIX_FMT_YUV444P ? SWS_FULL_CHR_H_INP : 0),
          nullptr, nullptr, nullptr);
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
        if (av_image_fill_black(planes, strides, fmt, AVCOL_RANGE_MPEG, frame->width, frame->height) < 0) return false;
        planes[0] += area.top * strides[0] + area.left;
        const int divisor = fmt == AV_PIX_FMT_YUV444P ? 1 : 2;
        const auto top = area.top / divisor, left = area.left / divisor;
        planes[1] += top * strides[1] + (fmt == AV_PIX_FMT_NV12 ? area.left : left);
        if (planes[2]) planes[2] += top * strides[2] + left;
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
        if (!linux_encoder_upload(*impl_->codec_ctx, impl_->uploaded, frame)) return impl_->reject_frame();
        input = impl_->uploaded;
      }
#endif
    }
    out_au.convert_dur_us = static_cast<uint32_t>(now_steady_us() - t0);
    input->pts = impl_->next_pts;
    // The codec's GOP already limits the refresh interval. A second
    // independent periodic IDR schedule causes back-to-back refreshes.
    const bool refresh = impl_->force_next_idr;
    if (refresh) {
      input->pict_type = AV_PICTURE_TYPE_I;
      if (impl_->hdr10) attach_hdr10_static_metadata(*input);
    } else {
      input->pict_type = AV_PICTURE_TYPE_NONE;
    }

    const int submitted = avcodec_send_frame(impl_->codec_ctx, input);
    if (submitted < 0) {
      if (submitted != AVERROR(EAGAIN)) impl_->rate_control.rejected_change();
      return impl_->reject_frame();
    }
    impl_->force_next_idr = false;
    ++impl_->next_pts;

    while (true) {
      const int rc = avcodec_receive_packet(impl_->codec_ctx, impl_->pkt);
      if (rc < 0) {
        if (rc != AVERROR(EAGAIN)) {
          impl_->rate_control.rejected_change();
#if defined(__linux__)
          return impl_->reject_frame();
#endif
        }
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
    bool validate = impl_->settings.avc444.has_value();
#if defined(__linux__)
    validate = validate || is_hardware_encoder();
#endif
    const auto codec = impl_->codec_ctx->codec_id == AV_CODEC_ID_AV1 ? 3U :
                       impl_->codec_ctx->codec_id == AV_CODEC_ID_HEVC ? 2U : 1U;
    if (validate && (out_au.annex_b_bytes.empty() || (refresh && !out_au.is_keyframe) ||
        (out_au.is_keyframe && !independent_refresh(out_au.annex_b_bytes, codec)))) {
      out_au.annex_b_bytes.clear();
      out_au.is_keyframe = false;
      return impl_->reject_frame();
    }
    impl_->rate_control.observe(done, out_au.annex_b_bytes.size(), out_au.is_keyframe);
    out_au.encode_dur_us = static_cast<uint32_t>(std::max<uint64_t>(1U, done - t0));
    return !out_au.annex_b_bytes.empty();
#else
    return false;
#endif
  }

  std::string HostVideoEncoder::probe_cpu_input(uint32_t codec, const HostEncoderSettings &settings,
                                               bool hardware_only) {
    CapturedDesktopFrame frame {};
    frame.width = 640;
    frame.height = 360;
    frame.stride_bytes = frame.width * 4;
    frame.bgra_pixels.resize(frame.stride_bytes * frame.height, 127);
    HostVideoEncoder probe;
    probe.impl_->hardware_only = hardware_only;
    while (probe.configure(frame.width, frame.height, 60, 10000, false, &frame, codec, settings)) {
      EncodedAccessUnit au;
      const auto refresh = [&] {
        probe.request_idr();
        return probe.encode_bgra_frame(frame, au) && au.is_keyframe &&
               independent_refresh(au.annex_b_bytes, codec);
      };
      if (refresh() && probe.encode_bgra_frame(frame, au) && refresh() &&
          (!hardware_only || probe.is_hardware_encoder())) return probe.active_encoder_name();
#if defined(__linux__) && defined(VIBE_HAS_FFMPEG)
      // reject_frame removed just the failed adapter. Try the next one.
      if (probe.impl_->recovering) continue;
#endif
      break;
    }
    return {};
  }

  HostVideoEncoder::HardwareSupport HostVideoEncoder::probe_support(const HostEncoderSettings &settings) {
    HardwareSupport support {};
#if defined(VIBE_HAS_FFMPEG)
    auto software = settings;
    software.vendor = "sw";
    for (const auto codec : {1U, 2U, 3U}) {
      if (!probe_cpu_input(codec, software, false).empty()) support.software_codecs |= 1U << (codec - 1);
    }
#if defined(_WIN32) || defined(__linux__)
    if (support.software_codecs & 1u) support.avc444.software = chroma::probe(software, false);
    if (settings.vendor == "sw") return support;
    for (const auto codec : {1U, 2U, 3U}) {
      const auto name = probe_cpu_input(codec, settings, true);
      if (!name.empty()) support.cpu_input_codecs |= 1U << (codec - 1);
      if (name == "h264_nvenc") support.avc444.nvenc = chroma::probe(settings, true);
    }
#endif
#else
    (void)settings;
#endif
#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
    Microsoft::WRL::ComPtr<ID3D11Device> device;
    Microsoft::WRL::ComPtr<ID3D11DeviceContext> context;
    if (FAILED(D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr,
      D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT, nullptr, 0,
      D3D11_SDK_VERSION, &device, nullptr, &context))) return support;
    D3D11_TEXTURE2D_DESC d {};
    d.Width = 1280; d.Height = 720; d.MipLevels = d.ArraySize = d.SampleDesc.Count = 1;
    d.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
    d.BindFlags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
    Microsoft::WRL::ComPtr<ID3D11Texture2D> blank;
    Microsoft::WRL::ComPtr<ID3D11RenderTargetView> view;
    if (FAILED(device->CreateTexture2D(&d, nullptr, &blank)) ||
        FAILED(device->CreateRenderTargetView(blank.Get(), nullptr, &view))) return support;
    constexpr float black[4] {0,0,0,1};
    context->ClearRenderTargetView(view.Get(), black);
    CapturedDesktopFrame frame {};
    frame.width = d.Width; frame.height = d.Height; frame.gpu_bgra = blank.Get();
    for (uint32_t codec : {1U,2U,3U}) {
      HostVideoEncoder probe;
      EncodedAccessUnit au;
      if (probe.configure(d.Width, d.Height, 60, 10000, false, &frame, codec, settings) &&
          probe.uses_gpu_input() && probe.encode_bgra_frame(frame, au) && au.is_keyframe &&
          independent_refresh(au.annex_b_bytes, codec) && probe.encode_bgra_frame(frame, au)) {
        probe.request_idr();
        if (probe.encode_bgra_frame(frame, au) && au.is_keyframe &&
            independent_refresh(au.annex_b_bytes, codec)) support.codecs |= 1U << (codec-1);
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
      D3D11_TEXTURE2D_DESC dh = d;
      dh.Format = DXGI_FORMAT_R16G16B16A16_FLOAT;
      Microsoft::WRL::ComPtr<ID3D11Texture2D> blank_hdr;
      Microsoft::WRL::ComPtr<ID3D11RenderTargetView> view_hdr;
      if (SUCCEEDED(device->CreateTexture2D(&dh, nullptr, &blank_hdr)) &&
          SUCCEEDED(device->CreateRenderTargetView(blank_hdr.Get(), nullptr, &view_hdr))) {
        context->ClearRenderTargetView(view_hdr.Get(), black);
        CapturedDesktopFrame hdr_frame {};
        hdr_frame.width = dh.Width; hdr_frame.height = dh.Height;
        hdr_frame.hdr10 = true; hdr_frame.gpu_bgra = blank_hdr.Get();
        for (uint32_t codec : {2U, 3U}) {
          if (!(support.codecs & (1U << (codec - 1)))) continue;
          HostVideoEncoder probe;
          EncodedAccessUnit au;
          if (probe.configure(dh.Width, dh.Height, 60, 10000, false, &hdr_frame, codec, settings, true) &&
              probe.uses_gpu_input() && probe.encode_bgra_frame(hdr_frame, au) && au.is_keyframe &&
              probe.encode_bgra_frame(hdr_frame, au)) {
            probe.request_idr();
            if (probe.encode_bgra_frame(hdr_frame, au) && au.is_keyframe) support.hdr10_codecs |= 1U << (codec - 1);
          }
        }
      }
    }
#elif defined(__APPLE__) && defined(VIBE_HAS_FFMPEG)
    const auto frame = AppleVideoEncoder::probe_frame();
    if (!frame.apple_pixel) return support;
    for (const auto codec : {1u, 2u}) {
      HostVideoEncoder probe;
      EncodedAccessUnit au;
      if (!probe.configure(frame.width, frame.height, 60, 10000, false, &frame, codec, settings) ||
          !probe.encode_bgra_frame(frame, au) || !au.is_keyframe || !probe.encode_bgra_frame(frame, au)) continue;
      probe.request_idr();
      if (probe.encode_bgra_frame(frame, au) && au.is_keyframe) support.codecs |= 1u << (codec - 1);
    }
#elif defined(__linux__) && defined(VIBE_HAS_FFMPEG)
    support.codecs = support.cpu_input_codecs;
#endif
    return support;
  }

  std::string HostVideoEncoder::probe_working_encoder_label(bool prefer_hevc, const HostEncoderSettings &settings) {
#if defined(__linux__) && defined(VIBE_HAS_FFMPEG)
    if (prefer_hevc) {
      const auto hevc = probe_cpu_input(2, settings, false);
      if (!hevc.empty()) return hevc;
    }
    const auto avc = probe_cpu_input(1, settings, false);
    return avc.empty() ? "unavailable" : avc;
#else
    HostVideoEncoder probe;
#if defined(__APPLE__) && defined(VIBE_HAS_FFMPEG)
    const auto frame = AppleVideoEncoder::probe_frame();
    if (frame.apple_pixel && probe.configure(frame.width, frame.height, 60, 10000, prefer_hevc, &frame, 0, settings))
      return probe.active_encoder_name();
#endif
    if (probe.configure(640U, 360U, 60U, 10000U, prefer_hevc, nullptr, 0, settings))
      return probe.active_encoder_name();
    return "unavailable";
#endif
  }

}  // namespace vibe::host_daemon
