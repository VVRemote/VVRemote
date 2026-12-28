#pragma once
#if defined(VIBE_HAS_SDL2) && defined(VIBE_HAS_DEAR_IMGUI) && defined(VIBE_WITH_VSP_QUIC_FFI)

#include "stage_capture_controls.h"
#include <SDL.h>
#include <array>
#include <vector>

namespace vibe::stage {
  class StageAudioPlayback {
    SDL_AudioDeviceID device_;
    StageFfmpegAudioDecoder decoder_;
    std::array<uint8_t, 4096> opus_ {};
    std::vector<float> pcm_;
    bool playing_ = false;

  public:
    explicit StageAudioPlayback(SDL_AudioDeviceID device) : device_(device) {}

    void reset() {
      if (device_) SDL_ClearQueuedAudio(device_);
      decoder_.reset();
      playing_ = false;
    }

    void pump(uint64_t client, bool play_local, StageCaptureControls &capture) {
      const bool record_audio = capture.wants_audio();
      if (!client || (!device_ && !record_audio)) return;
      if (playing_ && !play_local) reset();
      playing_ = device_ && play_local;
      for (int i = 0; i < 24; ++i) {
        uint16_t channels = 0;
        uint32_t sequence = 0;
        const auto length = vibe_client_pop_audio_frame(
          client, &channels, &sequence, opus_.data(), opus_.size());
        if (length <= 0 || static_cast<size_t>(length) > opus_.size()) break;
        const auto size = static_cast<size_t>(length);
        // Muting this player only affects the SDL device. Record the original
        // downlink Opus packets, without local microphone input or re-encoding.
        if (record_audio) capture.audio_packet(opus_.data(), size);
        if (!playing_ || !decoder_.decode_opus_packet(opus_.data(), size, pcm_)) continue;
        // Allow normal jitter bursts while capping the stale playback backlog.
        if (SDL_GetQueuedAudioSize(device_) > (48000U * 2U * sizeof(float) * 180U) / 1000U)
          SDL_ClearQueuedAudio(device_);
        (void)SDL_QueueAudio(device_, pcm_.data(), static_cast<uint32_t>(pcm_.size() * sizeof(float)));
      }
    }
  };
}
#endif
