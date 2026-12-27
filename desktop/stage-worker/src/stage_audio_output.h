/**
 * @file desktop/stage-worker/src/stage_audio_output.h
 * @brief Multichannel SDL2 audio playback supervisor (2.0 / 5.1 / 7.1) with dynamic
 *        device capability probing, live channel-layout reopen, stereo downmix fallback,
 *        and channel-scaled stale backlog capping.
 */
#pragma once

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <vector>

#if defined(VIBE_HAS_SDL2)
  #include <SDL.h>
#endif

namespace vibe::stage {

  [[nodiscard]] inline uint32_t stage_audio_backlog_cap_bytes(uint32_t active_channels) noexcept {
    const uint32_t ch = (active_channels >= 8U) ? 8U : ((active_channels >= 6U) ? 6U : 2U);
    return (48000U * ch * sizeof(float) * 180U) / 1000U;
  }

  inline void downmix_surround_to_stereo_f32(
    const float *src,
    std::size_t frame_count,
    uint32_t src_channels,
    std::vector<float> &out_stereo
  ) {
    out_stereo.resize(frame_count * 2U);
    if (src == nullptr || frame_count == 0U || src_channels < 2U) {
      std::fill(out_stereo.begin(), out_stereo.end(), 0.0f);
      return;
    }
    constexpr float kInvSqrt2 = 0.70710678f;
    for (std::size_t i = 0U; i < frame_count; ++i) {
      const float *f = src + i * src_channels;
      float l = f[0];
      float r = f[1];
      if (src_channels >= 6U) {
        const float c = f[2] * kInvSqrt2;
        l += c + f[4] * kInvSqrt2;
        r += c + f[5] * kInvSqrt2;
      }
      if (src_channels >= 8U) {
        l += f[6] * kInvSqrt2;
        r += f[7] * kInvSqrt2;
      }
      out_stereo[i * 2U + 0U] = std::clamp(l, -1.0f, 1.0f);
      out_stereo[i * 2U + 1U] = std::clamp(r, -1.0f, 1.0f);
    }
  }

  inline void downmix_71_to_51_f32(
    const float *src,
    std::size_t frame_count,
    std::vector<float> &out_51
  ) {
    out_51.resize(frame_count * 6U);
    if (src == nullptr || frame_count == 0U) {
      std::fill(out_51.begin(), out_51.end(), 0.0f);
      return;
    }
    constexpr float kInvSqrt2 = 0.70710678f;
    for (std::size_t i = 0U; i < frame_count; ++i) {
      const float *f = src + i * 8U;
      out_51[i * 6U + 0U] = f[0];
      out_51[i * 6U + 1U] = f[1];
      out_51[i * 6U + 2U] = f[2];
      out_51[i * 6U + 3U] = f[3];
      out_51[i * 6U + 4U] = std::clamp(f[4] + f[6] * kInvSqrt2, -1.0f, 1.0f);
      out_51[i * 6U + 5U] = std::clamp(f[5] + f[7] * kInvSqrt2, -1.0f, 1.0f);
    }
  }

  class StageAudioOutput {
  public:
    StageAudioOutput() = default;
    ~StageAudioOutput() { close(); }

    StageAudioOutput(const StageAudioOutput &) = delete;
    StageAudioOutput &operator=(const StageAudioOutput &) = delete;

    [[nodiscard]] bool init() noexcept {
#if defined(VIBE_HAS_SDL2)
      if (SDL_InitSubSystem(SDL_INIT_AUDIO) != 0) return false;
      sdl_audio_ready_ = true;
      probe_device_channels();
      return open_device(2U);
#else
      return false;
#endif
    }

    [[nodiscard]] uint32_t device_max_channels() const noexcept { return max_device_channels_; }
    [[nodiscard]] uint32_t active_channels() const noexcept { return active_channels_; }
    [[nodiscard]] bool is_open() const noexcept {
#if defined(VIBE_HAS_SDL2)
      return dev_ != 0U;
#else
      return false;
#endif
    }

    void clear() noexcept {
#if defined(VIBE_HAS_SDL2)
      if (dev_ != 0U && SDL_GetQueuedAudioSize(dev_) > 0U) {
        SDL_ClearQueuedAudio(dev_);
      }
#endif
    }

    void close() noexcept {
#if defined(VIBE_HAS_SDL2)
      if (dev_ != 0U) {
        SDL_CloseAudioDevice(dev_);
        dev_ = 0U;
      }
#endif
      active_channels_ = 2U;
      requested_channels_ = 2U;
    }

    bool reopen_for_channels(uint32_t channels) noexcept {
      const uint32_t norm = (channels >= 8U) ? 8U : ((channels >= 6U) ? 6U : 2U);
#if defined(VIBE_HAS_SDL2)
      if (!sdl_audio_ready_) return false;
      if (dev_ != 0U && requested_channels_ == norm) return true;
      requested_channels_ = norm;
      const uint32_t target = std::min(norm, max_device_channels_);
      if (dev_ != 0U && active_channels_ == target) return true;
      if (open_device(target)) return true;
      if (target > 2U) return open_device(2U);
      return false;
#else
      (void) norm;
      return false;
#endif
    }

    void queue_pcm(const float *pcm, std::size_t sample_count, uint32_t pcm_channels) {
#if defined(VIBE_HAS_SDL2)
      if (pcm == nullptr || sample_count == 0U || pcm_channels == 0U) return;
      if (!reopen_for_channels(pcm_channels) || dev_ == 0U) return;
      const uint32_t cap_bytes = stage_audio_backlog_cap_bytes(active_channels_);
      if (SDL_GetQueuedAudioSize(dev_) > cap_bytes) {
        SDL_ClearQueuedAudio(dev_);
      }
      if (active_channels_ == pcm_channels) {
        (void) SDL_QueueAudio(dev_, pcm, static_cast<uint32_t>(sample_count * sizeof(float)));
        return;
      }
      if (active_channels_ == 6U && pcm_channels == 8U) {
        downmix_71_to_51_f32(pcm, sample_count / 8U, downmix_scratch_);
        (void) SDL_QueueAudio(
          dev_,
          downmix_scratch_.data(),
          static_cast<uint32_t>(downmix_scratch_.size() * sizeof(float))
        );
        return;
      }
      if (active_channels_ == 2U && pcm_channels > 2U) {
        downmix_surround_to_stereo_f32(pcm, sample_count / pcm_channels, pcm_channels, downmix_scratch_);
        (void) SDL_QueueAudio(
          dev_,
          downmix_scratch_.data(),
          static_cast<uint32_t>(downmix_scratch_.size() * sizeof(float))
        );
      }
#else
      (void) pcm;
      (void) sample_count;
      (void) pcm_channels;
#endif
    }

  private:
#if defined(VIBE_HAS_SDL2)
    void probe_device_channels() noexcept {
      SDL_AudioSpec native {};
      bool ok = false;
  #if SDL_VERSION_ATLEAST(2, 24, 0)
      ok = (SDL_GetDefaultAudioInfo(nullptr, &native, 0) == 0);
  #endif
      if (!ok && SDL_GetNumAudioDevices(0) > 0) {
        ok = (SDL_GetAudioDeviceSpec(0, 0, &native) == 0);
      }
      if (ok && native.channels >= 8U) {
        max_device_channels_ = 8U;
      } else if (ok && native.channels >= 6U) {
        max_device_channels_ = 6U;
      } else {
        max_device_channels_ = 2U;
      }
    }

    bool open_device(uint32_t channels) noexcept {
      if (dev_ != 0U) {
        SDL_CloseAudioDevice(dev_);
        dev_ = 0U;
      }
      SDL_AudioSpec want {};
      SDL_AudioSpec have {};
      want.freq = 48000;
      want.format = AUDIO_F32SYS;
      want.channels = static_cast<Uint8>(channels);
      want.samples = 480;  // 10 ms @ 48 kHz
      dev_ = SDL_OpenAudioDevice(nullptr, 0, &want, &have, 0);
      if (dev_ != 0U) {
        active_channels_ = have.channels > 0 ? static_cast<uint32_t>(have.channels) : channels;
        SDL_PauseAudioDevice(dev_, 0);
        return true;
      }
      active_channels_ = 2U;
      return false;
    }

    SDL_AudioDeviceID dev_ = 0U;
    bool sdl_audio_ready_ = false;
    std::vector<float> downmix_scratch_;
#endif
    uint32_t max_device_channels_ = 2U;
    uint32_t active_channels_ = 2U;
    uint32_t requested_channels_ = 2U;
  };

}  // namespace vibe::stage
