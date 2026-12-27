/**
 * @file desktop/stage-worker/src/host_audio_streamer.cpp
 * @brief Implementation of `HostOpusAudioEncoder` and `HostAudioStreamer`.
 */
#include "host_audio_streamer.h"
#include "host_win_audio_router.h"
#include "host_pulse_audio.h"
#if defined(__APPLE__)
  #include "host_audio_macos.h"
#endif

#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstring>
#include <thread>

#if defined(VIBE_HAS_FFMPEG)
extern "C" {
  #include <libavcodec/avcodec.h>
  #include <libavutil/channel_layout.h>
  #include <libavutil/opt.h>
  #include <libavutil/samplefmt.h>
}
#endif

namespace vibe::host_daemon {

  namespace {

#if defined(VIBE_HAS_FFMPEG)
    uint16_t compute_rms_q15(const float *samples, std::size_t total_floats) noexcept {
      if (samples == nullptr || total_floats == 0U) return 0U;
      double sum_sq = 0.0;
      for (std::size_t i = 0; i < total_floats; ++i) {
        const double v = std::clamp(static_cast<double>(samples[i]), -1.0, 1.0);
        sum_sq += v * v;
      }
      const double rms = std::sqrt(sum_sq / static_cast<double>(total_floats));
      return static_cast<uint16_t>(std::clamp(std::lround(rms * 32767.0), 0L, 32767L));
    }
#endif

  }  // namespace

  struct HostOpusAudioEncoder::Impl {
#if defined(VIBE_HAS_FFMPEG)
    AVCodecContext *ctx = nullptr;
    AVFrame *frm = nullptr;
    AVPacket *pkt = nullptr;
    int64_t next_pts = 0;
    uint32_t frame_size = 480U;
    uint16_t active_mask = kAudioMaskStereo;
    uint32_t active_channels = 2U;
    std::vector<float> pending_interleaved;

    ~Impl() { close(); }

    void close() noexcept {
      if (pkt != nullptr) av_packet_free(&pkt);
      if (frm != nullptr) av_frame_free(&frm);
      if (ctx != nullptr) avcodec_free_context(&ctx);
      next_pts = 0;
      pending_interleaved.clear();
    }

    bool configure(uint16_t requested_mask) {
      const uint16_t norm = normalize_audio_channels_mask(requested_mask);
      if (ctx != nullptr && active_mask == norm) return true;
      close();
      active_mask = norm;
      active_channels = audio_channels_from_mask(norm);
      return ensure_open();
    }

    bool ensure_open() {
      if (ctx != nullptr) return true;
      const AVCodec *codec = avcodec_find_encoder_by_name("libopus");
      const bool is_libopus = (codec != nullptr);
      if (codec == nullptr) codec = avcodec_find_encoder(AV_CODEC_ID_OPUS);
      if (codec == nullptr) return false;
      ctx = avcodec_alloc_context3(codec);
      if (ctx == nullptr) return false;
      ctx->sample_rate = 48000;
      ctx->time_base = AVRational {1, 48000};
      if (active_mask == kAudioMask71) {
        ctx->bit_rate = 448000;
        (void) av_channel_layout_from_mask(&ctx->ch_layout, AV_CH_LAYOUT_7POINT1);
      } else if (active_mask == kAudioMask51) {
        ctx->bit_rate = 320000;
        (void) av_channel_layout_from_mask(&ctx->ch_layout, AV_CH_LAYOUT_5POINT1_BACK);
      } else {
        ctx->bit_rate = 128000;
        (void) av_channel_layout_from_mask(&ctx->ch_layout, AV_CH_LAYOUT_STEREO);
      }

      AVSampleFormat chosen_fmt = is_libopus ? AV_SAMPLE_FMT_FLT : AV_SAMPLE_FMT_FLTP;
      const AVSampleFormat *fmts = nullptr;
      int num_fmts = 0;
#if LIBAVCODEC_VERSION_INT >= AV_VERSION_INT(61, 13, 100)
      (void) avcodec_get_supported_config(
        ctx,
        codec,
        AV_CODEC_CONFIG_SAMPLE_FORMAT,
        0,
        reinterpret_cast<const void **>(&fmts),
        &num_fmts
      );
#else
      fmts = codec->sample_fmts;
      if (fmts != nullptr) {
        while (fmts[num_fmts] != AV_SAMPLE_FMT_NONE) ++num_fmts;
      }
#endif
      if (fmts != nullptr && num_fmts > 0) {
        bool supported = false;
        for (int i = 0; i < num_fmts && fmts[i] != AV_SAMPLE_FMT_NONE; ++i) {
          const AVSampleFormat f = fmts[i];
          if (f == AV_SAMPLE_FMT_FLT || f == AV_SAMPLE_FMT_FLTP ||
              f == AV_SAMPLE_FMT_S16 || f == AV_SAMPLE_FMT_S16P) {
            chosen_fmt = f;
            supported = true;
            if (f == AV_SAMPLE_FMT_FLT || f == AV_SAMPLE_FMT_FLTP) break;
          }
        }
        if (!supported) chosen_fmt = fmts[0];
      }
      ctx->sample_fmt = chosen_fmt;
      if (is_libopus && ctx->priv_data != nullptr) {
        (void) av_opt_set(ctx->priv_data, "application", "lowdelay", 0);
        (void) av_opt_set_double(ctx->priv_data, "frame_duration", 10.0, 0);
        (void) av_opt_set_int(ctx->priv_data, "mapping_family", active_channels > 2U ? 1 : 0, 0);
      }
      if (avcodec_open2(ctx, codec, nullptr) < 0) {
        avcodec_free_context(&ctx);
        return false;
      }
      frame_size = (ctx->frame_size > 0) ? static_cast<uint32_t>(ctx->frame_size) : 480U;
      frm = av_frame_alloc();
      pkt = av_packet_alloc();
      if (frm == nullptr || pkt == nullptr) {
        close();
        return false;
      }
      pending_interleaved.reserve(static_cast<std::size_t>(frame_size) * active_channels * 2U);
      return true;
    }
#else
    uint16_t active_mask = kAudioMaskStereo;
    uint32_t active_channels = 2U;
#endif
  };

  HostOpusAudioEncoder::HostOpusAudioEncoder() : impl_(std::make_unique<Impl>()) {}
  HostOpusAudioEncoder::~HostOpusAudioEncoder() = default;

  bool HostOpusAudioEncoder::configure(uint16_t channels_mask) {
#if defined(VIBE_HAS_FFMPEG)
    return impl_->configure(channels_mask);
#else
    impl_->active_mask = normalize_audio_channels_mask(channels_mask);
    impl_->active_channels = audio_channels_from_mask(impl_->active_mask);
    return false;
#endif
  }

  uint32_t HostOpusAudioEncoder::channels() const noexcept {
    return impl_->active_channels;
  }

  uint16_t HostOpusAudioEncoder::channels_mask() const noexcept {
    return impl_->active_mask;
  }

  void HostOpusAudioEncoder::reset() noexcept {
#if defined(VIBE_HAS_FFMPEG)
    impl_->pending_interleaved.clear();
#endif
  }

  uint32_t HostOpusAudioEncoder::frame_samples() const noexcept {
#if defined(VIBE_HAS_FFMPEG)
    return impl_->frame_size;
#else
    return 480U;
#endif
  }

  bool HostOpusAudioEncoder::encode_interleaved_f32(
    const float *interleaved_pcm,
    std::size_t frame_count,
    const EncodedAudioPacketCallback &on_packet
  ) {
    if (interleaved_pcm == nullptr || frame_count == 0U || !on_packet) return false;
#if defined(VIBE_HAS_FFMPEG)
    if (!impl_->ensure_open()) return false;
    const std::size_t ch = impl_->active_channels;
    const std::size_t prev_len = impl_->pending_interleaved.size();
    const std::size_t add_len = frame_count * ch;
    impl_->pending_interleaved.resize(prev_len + add_len);
    for (std::size_t i = 0U; i < add_len; ++i) {
      const float v = interleaved_pcm[i];
      impl_->pending_interleaved[prev_len + i] = std::isfinite(v) ? std::clamp(v, -1.0f, 1.0f) : 0.0f;
    }

    const std::size_t chunk_frames = impl_->frame_size;
    const std::size_t chunk_floats = chunk_frames * ch;
    const uint32_t dur_us = static_cast<uint32_t>((chunk_frames * 1000000ULL) / 48000ULL);
    bool emitted = false;
    std::size_t offset = 0U;

    while (offset + chunk_floats <= impl_->pending_interleaved.size()) {
      const float *src = impl_->pending_interleaved.data() + offset;
      const uint16_t rms_q15 = compute_rms_q15(src, chunk_floats);

      av_frame_unref(impl_->frm);
      impl_->frm->nb_samples = static_cast<int>(chunk_frames);
      impl_->frm->format = impl_->ctx->sample_fmt;
      impl_->frm->sample_rate = 48000;
      (void) av_channel_layout_copy(&impl_->frm->ch_layout, &impl_->ctx->ch_layout);
      if (av_frame_get_buffer(impl_->frm, 0) < 0 || av_frame_make_writable(impl_->frm) < 0) break;

      if (impl_->ctx->sample_fmt == AV_SAMPLE_FMT_FLT) {
        std::memcpy(impl_->frm->data[0], src, chunk_floats * sizeof(float));
      } else if (impl_->ctx->sample_fmt == AV_SAMPLE_FMT_FLTP) {
        for (std::size_t c = 0U; c < ch; ++c) {
          auto *dst = reinterpret_cast<float *>(impl_->frm->extended_data[c]);
          for (std::size_t i = 0U; i < chunk_frames; ++i) {
            dst[i] = src[i * ch + c];
          }
        }
      } else if (impl_->ctx->sample_fmt == AV_SAMPLE_FMT_S16) {
        auto *dst = reinterpret_cast<int16_t *>(impl_->frm->data[0]);
        for (std::size_t i = 0U; i < chunk_floats; ++i) {
          dst[i] = static_cast<int16_t>(std::lround(std::clamp(src[i], -1.0f, 1.0f) * 32767.0f));
        }
      } else if (impl_->ctx->sample_fmt == AV_SAMPLE_FMT_S16P) {
        for (std::size_t c = 0U; c < ch; ++c) {
          auto *dst = reinterpret_cast<int16_t *>(impl_->frm->extended_data[c]);
          for (std::size_t i = 0U; i < chunk_frames; ++i) {
            dst[i] = static_cast<int16_t>(std::lround(std::clamp(src[i * ch + c], -1.0f, 1.0f) * 32767.0f));
          }
        }
      }
      impl_->frm->pts = impl_->next_pts;
      impl_->next_pts += static_cast<int64_t>(chunk_frames);

      if (avcodec_send_frame(impl_->ctx, impl_->frm) == 0) {
        while (avcodec_receive_packet(impl_->ctx, impl_->pkt) == 0) {
          if (impl_->pkt->data != nullptr && impl_->pkt->size > 0) {
            on_packet(impl_->active_mask, rms_q15, dur_us, impl_->pkt->data, static_cast<std::size_t>(impl_->pkt->size));
            emitted = true;
          }
          av_packet_unref(impl_->pkt);
        }
      }
      offset += chunk_floats;
    }

    if (offset > 0U) {
      impl_->pending_interleaved.erase(
        impl_->pending_interleaved.begin(),
        impl_->pending_interleaved.begin() + static_cast<std::ptrdiff_t>(offset)
      );
    }
    return emitted;
#else
    return false;
#endif
  }

  bool HostOpusAudioEncoder::encode_interleaved_stereo_f32(
    const float *interleaved_stereo,
    std::size_t stereo_frames,
    const EncodedAudioPacketCallback &on_packet
  ) {
    if (impl_->active_mask != kAudioMaskStereo && !configure(kAudioMaskStereo)) return false;
    return encode_interleaved_f32(interleaved_stereo, stereo_frames, on_packet);
  }

  struct HostAudioStreamer::Impl {
    std::filesystem::path config_dir;
    EncodedAudioPacketCallback send_cb;
    std::atomic<uint8_t> target_raw {static_cast<uint8_t>(HostAudioRoutingTarget::StandbyRestore)};
    std::atomic<uint16_t> channels_mask_raw {kAudioMaskStereo};
    std::atomic<bool> stop {false};
    std::thread worker;

    Impl(std::filesystem::path dir, EncodedAudioPacketCallback cb)
        : config_dir(std::move(dir)), send_cb(std::move(cb)) {
      worker = std::thread([this]() { run_loop(); });
    }

    ~Impl() { shutdown(); }

    void shutdown() noexcept {
      stop.store(true, std::memory_order_release);
#if defined(__APPLE__)
      if (worker.joinable()) mac_audio::stop();
#endif
      if (worker.joinable()) worker.join();
    }

    void run_loop() {
#if defined(_WIN32)
      const HRESULT com_hr = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
      const bool com_init = SUCCEEDED(com_hr);
      {
        win_audio::WinHostAudioRouter router(config_dir);
        win_audio::WasapiCaptureStream cap;
        HostOpusAudioEncoder encoder;
        std::vector<float> zero_chunk(960U * 2U, 0.0f);
        std::vector<float> pcm_scratch;
        pcm_scratch.reserve(1920U * 2U);
        uint32_t silent_tail_remaining = 0U;
        uint32_t requested_channels = 2U;
        auto last_silence_tick = std::chrono::steady_clock::now();

        while (!stop.load(std::memory_order_acquire)) {
          const auto target = static_cast<HostAudioRoutingTarget>(target_raw.load(std::memory_order_acquire));
          const uint16_t desired_mask = normalize_audio_channels_mask(
            channels_mask_raw.load(std::memory_order_acquire)
          );
          const uint32_t desired_ch = audio_channels_from_mask(desired_mask);
          router.apply_target(target);

          const bool want_capture = (target == HostAudioRoutingTarget::ActiveControllerOnly ||
                                     target == HostAudioRoutingTarget::ActiveBoth);
          if (!want_capture) {
            if (cap.client) {
              cap.close();
              encoder.reset();
              silent_tail_remaining = 0U;
            }
            std::this_thread::sleep_for(std::chrono::milliseconds(30));
            continue;
          }

          if (cap.client && desired_ch != requested_channels) {
            cap.close();
            encoder.reset();
            silent_tail_remaining = 0U;
          }

          if (cap.client && !cap.is_process_loopback) {
            const std::wstring desired_id = router.desired_fallback_capture_endpoint_id();
            if (!desired_id.empty() && cap.bound_endpoint_id != desired_id) cap.close();
          }

          if (!cap.client) {
            requested_channels = desired_ch;
            bool opened = cap.open_process_loopback(requested_channels);
            if (!opened) {
              Microsoft::WRL::ComPtr<IMMDeviceEnumerator> enum_dev;
              if (SUCCEEDED(CoCreateInstance(
                    __uuidof(MMDeviceEnumerator), nullptr, CLSCTX_ALL,
                    __uuidof(IMMDeviceEnumerator), reinterpret_cast<void **>(enum_dev.GetAddressOf())))) {
                opened = cap.open_endpoint_loopback(enum_dev.Get(), router.active_virtual_sink_id(), requested_channels);
              }
            }
            if (!opened) {
              std::this_thread::sleep_for(std::chrono::milliseconds(200));
              continue;
            }
            (void) encoder.configure(cap.active_channels_mask);
            encoder.reset();
            zero_chunk.assign(static_cast<std::size_t>(encoder.frame_samples()) * cap.active_channels, 0.0f);
            last_silence_tick = std::chrono::steady_clock::now();
          }

          if (cap.sample_event != nullptr) {
            (void) WaitForSingleObject(cap.sample_event, 12);
          } else {
            std::this_thread::sleep_for(std::chrono::milliseconds(8));
          }

          const std::size_t active_ch = cap.active_channels;
          if (zero_chunk.size() != static_cast<std::size_t>(encoder.frame_samples()) * active_ch) {
            zero_chunk.assign(static_cast<std::size_t>(encoder.frame_samples()) * active_ch, 0.0f);
          }

          bool any_non_silent = false;
          bool invalidated = false;
          UINT32 pkt_frames = 0;
          while (cap.capture && SUCCEEDED(cap.capture->GetNextPacketSize(&pkt_frames)) && pkt_frames > 0U) {
            BYTE *data = nullptr;
            UINT32 num_frames = 0;
            DWORD flags = 0;
            const HRESULT ghr = cap.capture->GetBuffer(&data, &num_frames, &flags, nullptr, nullptr);
            if (ghr == AUDCLNT_E_DEVICE_INVALIDATED ||
                ghr == AUDCLNT_E_SERVICE_NOT_RUNNING ||
                ghr == AUDCLNT_E_RESOURCES_INVALIDATED) {
              invalidated = true;
              break;
            }
            if (FAILED(ghr)) break;
            if (num_frames > 0U) {
              bool pkt_non_silent = false;
              const std::size_t n_floats = static_cast<std::size_t>(num_frames) * active_ch;
              pcm_scratch.assign(n_floats, 0.0f);
              const bool buf_silent = (flags & AUDCLNT_BUFFERFLAGS_SILENT) != 0 || data == nullptr;
              if (!buf_silent) {
                std::memcpy(pcm_scratch.data(), data, n_floats * sizeof(float));
                for (float &sample : pcm_scratch) {
                  if (!std::isfinite(sample)) {
                    sample = 0.0f;
                  } else if (std::fabs(sample) > 1.0e-5f) {
                    pkt_non_silent = true;
                  }
                }
              }
              if (pkt_non_silent) {
                any_non_silent = true;
                silent_tail_remaining = 25U;
              }
              if (pkt_non_silent || silent_tail_remaining > 0U) {
                (void) encoder.encode_interleaved_f32(pcm_scratch.data(), num_frames, send_cb);
                if (!pkt_non_silent && silent_tail_remaining > 0U) {
                  if (--silent_tail_remaining == 0U) {
                    (void) encoder.encode_interleaved_f32(
                      zero_chunk.data(), encoder.frame_samples(), send_cb
                    );
                    encoder.reset();
                  }
                }
              }
            }
            (void) cap.capture->ReleaseBuffer(num_frames);
          }

          if (invalidated) {
            cap.close();
            continue;
          }

          const auto now = std::chrono::steady_clock::now();
          if (any_non_silent) {
            last_silence_tick = now;
          } else if (silent_tail_remaining > 0U && now - last_silence_tick >= std::chrono::milliseconds(10)) {
            last_silence_tick = now;
            (void) encoder.encode_interleaved_f32(
              zero_chunk.data(), encoder.frame_samples(), send_cb
            );
            if (--silent_tail_remaining == 0U) {
              encoder.reset();
            }
          }
        }

        cap.close();
        router.restore_all(true);
      }
      if (com_init) CoUninitialize();
#elif defined(__APPLE__)
      mac_audio::run(stop, config_dir, send_cb);
#elif defined(VIBE_HAS_PULSE)
      PulseMonitor monitor(send_cb);
      monitor.run(stop, target_raw, channels_mask_raw);
#else
      while (!stop.load(std::memory_order_acquire)) {
        std::this_thread::sleep_for(std::chrono::milliseconds(100));
      }
#endif
    }
  };

  HostAudioStreamer::HostAudioStreamer(std::filesystem::path config_dir, EncodedAudioPacketCallback send_cb)
      : impl_(std::make_unique<Impl>(std::move(config_dir), std::move(send_cb))) {}

  HostAudioStreamer::~HostAudioStreamer() = default;

  void HostAudioStreamer::set_target(
    HostAudioRoutingTarget target,
    [[maybe_unused]] uint64_t session,
    uint16_t channels_mask
  ) noexcept {
    const uint16_t norm_mask = normalize_audio_channels_mask(channels_mask);
    impl_->channels_mask_raw.store(norm_mask, std::memory_order_release);
    impl_->target_raw.store(static_cast<uint8_t>(target), std::memory_order_release);
#if defined(__APPLE__)
    mac_audio::set_target(target, session, audio_channels_from_mask(norm_mask));
#endif
  }

  HostAudioRoutingTarget HostAudioStreamer::current_target() const noexcept {
    return static_cast<HostAudioRoutingTarget>(impl_->target_raw.load(std::memory_order_acquire));
  }

  void HostAudioStreamer::stop_and_restore() noexcept {
    impl_->target_raw.store(static_cast<uint8_t>(HostAudioRoutingTarget::StandbyRestore), std::memory_order_release);
    impl_->shutdown();
  }

  HostAudioEnvironmentProbe probe_host_audio_environment() noexcept {
    HostAudioEnvironmentProbe res {};
#if defined(_WIN32)
    res.supported_os = true;
    win_audio::probe_audio_environment(
      res.physical_render_count, res.virtual_sink_installed, res.virtual_sink_name
    );
#endif
    return res;
  }

}  // namespace vibe::host_daemon
