#pragma once
#if defined(VIBE_WITH_VSP_QUIC_FFI) && defined(VIBE_HAS_SDL2)
  #include "src/vibe_quic/vsp_uplink_mic_decoder.h"
  #include "vsp_stream_transport.h"

  #include <array>
  #include <cstdint>
  #include <SDL.h>

namespace vibe::stage {
  // A stored preference only negotiates permission. The local device opens on
  // an explicit action for this stream and never reopens on focus or reconnect.
  class StageMicrophone {
    SDL_AudioDeviceID device_ = 0;
    uint16_t sequence_ = 0;
    unsigned failures_ = 0;

  public:
    using Samples = std::array<int16_t, 160>;
    using Packet = std::array<uint8_t, 164>;
    StageMicrophone() = default;
    StageMicrophone(const StageMicrophone &) = delete;
    StageMicrophone &operator=(const StageMicrophone &) = delete;

    ~StageMicrophone() {
      close();
    }

    static Packet encode(const Samples &samples) noexcept {
      // Same 10 ms VM envelope as Android, 480 decoded samples at 48 kHz.
      Packet result {'V', 'M', 0xe0, 0x01};
      for (size_t i = 0; i < samples.size(); ++i) {
        result[i + 4] = vibe::audio::linear16_to_mulaw(samples[i]);
      }
      return result;
    }

    bool active() const noexcept {
      return device_ != 0;
    }

    bool open(uint64_t client) {
      if (active()) {
        return true;
      }
      if (!client || vibe_client_mic_uplink_active(client) != 1 || !SDL_GetKeyboardFocus()) {
        return false;
      }
      SDL_AudioSpec spec {};
      spec.freq = 16000;
      spec.format = AUDIO_S16SYS;
      spec.channels = 1;
      spec.samples = 256;
      device_ = SDL_OpenAudioDevice(nullptr, 1, &spec, nullptr, 0);
      if (!device_) {
        return false;
      }
      failures_ = 0;
      SDL_PauseAudioDevice(device_, 0);
      return true;
    }

    void close() noexcept {
      if (!device_) {
        return;
      }
      SDL_CloseAudioDevice(device_);
      device_ = 0;
    }

    bool pump(VspStreamTransport &transport) {
      if (!device_) {
        return true;
      }
      if (!SDL_GetKeyboardFocus() || SDL_GetAudioDeviceStatus(device_) != SDL_AUDIO_PLAYING) {
        close();
        return false;
      }
      // Keep capture off the real-time SDL audio callback. Do not replay
      // stale speech after blocking UI or an output-device transition.
      auto bytes = SDL_GetQueuedAudioSize(device_);
      if (bytes > 6 * sizeof(Samples)) {
        SDL_ClearQueuedAudio(device_);
        return true;
      }
      Samples samples;
      for (int i = 0; i < 2 && bytes >= sizeof(samples); ++i, bytes -= sizeof(samples)) {
        if (SDL_DequeueAudio(device_, samples.data(), sizeof(samples)) != sizeof(samples)) {
          break;
        }
        const auto packet = encode(samples);
        const auto rc = transport.send_duplex_mic_frame(++sequence_, false, false, true, 0, 0, packet);
        failures_ = rc == 0 ? 0 : failures_ + 1;
        if (failures_ >= 8) {
          close();
          return false;
        }
      }
      return true;
    }
  };
}  // namespace vibe::stage
#endif
