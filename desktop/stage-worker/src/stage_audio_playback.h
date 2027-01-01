#pragma once
#if defined(VIBE_HAS_SDL2) && defined(VIBE_HAS_DEAR_IMGUI) && defined(VIBE_WITH_VSP_QUIC_FFI)

#include "stage_audio_output.h"
#include "stage_capture_controls.h"
#include <array>
#include <vector>

namespace vibe::stage {
  class StageAudioPlayback {
    StageAudioOutput &output_;
    StageFfmpegAudioDecoder decoder_;
    std::array<uint8_t, 4096> opus_ {};
    std::vector<float> pcm_;
    bool playing_ = false;

  public:
    explicit StageAudioPlayback(StageAudioOutput &output) : output_(output) {}

    void reset() {
      output_.clear();
      decoder_.reset();
      playing_ = false;
    }

    void pump(uint64_t client, bool play_local, StageCaptureControls &capture) {
      const bool record_audio = capture.wants_audio();
      const bool has_output = output_.is_open();
      if (!client || (!has_output && !record_audio)) return;
      if (playing_ && !play_local) reset();
      playing_ = has_output && play_local;
      for (int i = 0; i < 24; ++i) {
        uint16_t ch_mask = 0;
        uint32_t sequence = 0;
        const auto length = vibe_client_pop_audio_frame(
          client, &ch_mask, &sequence, opus_.data(), opus_.size());
        if (length <= 0 || static_cast<size_t>(length) > opus_.size()) break;
        const auto size = static_cast<size_t>(length);
        // Muting this player only affects the SDL device. Record the original
        // downlink Opus packets, without local microphone input or re-encoding.
        if (record_audio) capture.audio_packet(opus_.data(), size);
        if (!playing_ || !decoder_.decode_opus_packet(opus_.data(), size, pcm_, ch_mask)) continue;
        output_.queue_pcm(pcm_.data(), pcm_.size(), decoder_.active_channels());
      }
    }
  };
}
#endif
