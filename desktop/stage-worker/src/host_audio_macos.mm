#include "host_audio_macos.h"
#include "host_audio_pcm.h"
#include "host_audio_sample.h"

#import <CoreAudio/CoreAudio.h>
#import <CoreMedia/CoreMedia.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>

#include <cmath>
#include <condition_variable>
#include <cstdio>
#include <fstream>
#include <mutex>
#include <utility>

namespace vibe::host_daemon::mac_audio {
  namespace {
    // One daemon owns one active media session. Never hold this mutex across
    // Opus, QUIC, CoreAudio or a ScreenCaptureKit call.
    struct AudioState {
      std::mutex mutex;
      std::condition_variable wake;
      StereoPcmQueue pcm;
      std::atomic<bool> capture {false};
      std::atomic<uint32_t> channels {2U};
      bool output_changed = false;
    };

    AudioState &state() {
      static AudioState audio;
      return audio;
    }

    constexpr AudioObjectPropertyAddress outputs[] = {
      {kAudioHardwarePropertyDefaultOutputDevice, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain},
      {kAudioHardwarePropertyDefaultSystemOutputDevice, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain}
    };
    constexpr AudioObjectPropertyAddress mute_property {
      kAudioDevicePropertyMute, kAudioObjectPropertyScopeOutput, kAudioObjectPropertyElementMain
    };

    AudioDeviceID device(const AudioObjectPropertyAddress &property) {
      AudioDeviceID id = kAudioObjectUnknown;
      UInt32 size = sizeof(id);
      if (AudioObjectGetPropertyData(kAudioObjectSystemObject, &property, 0, nullptr, &size, &id) != noErr)
        return kAudioObjectUnknown;
      return id;
    }

    OSStatus on_output_change(AudioObjectID, UInt32, const AudioObjectPropertyAddress *, void *) {
      auto &s = state();
      std::lock_guard lock(s.mutex);
      s.output_changed = true;
      s.wake.notify_one();
      return noErr;
    }

    // Restore only the mute switches that this process actually changed.
    // Some digital outputs provide no software mute control.
    class OutputMute {
      struct Entry {
        AudioDeviceID device = kAudioObjectUnknown;
        bool owned = false;
      };
      std::array<Entry, 2> entries_{};
      std::filesystem::path journal_path_;

      static bool write(AudioDeviceID dev, UInt32 value) {
        return AudioObjectSetPropertyData(dev, &mute_property, 0, nullptr, sizeof(value), &value) == noErr;
      }

      void recover_previous_crash_mute() noexcept {
        if (journal_path_.empty()) return;
        std::error_code ec;
        if (!std::filesystem::is_regular_file(journal_path_, ec)) return;
        std::ifstream in(journal_path_);
        unsigned long raw_id = 0;
        while (in >> raw_id) {
          if (raw_id != 0) (void) write(static_cast<AudioDeviceID>(raw_id), 0);
        }
        in.close();
        std::filesystem::remove(journal_path_, ec);
      }

      void sync_journal() noexcept {
        if (journal_path_.empty()) return;
        std::error_code ec;
        const bool any_owned = entries_[0].owned || entries_[1].owned;
        if (!any_owned) {
          std::filesystem::remove(journal_path_, ec);
          return;
        }
        std::filesystem::create_directories(journal_path_.parent_path(), ec);
        const auto tmp = journal_path_.string() + ".tmp";
        {
          std::ofstream out(tmp, std::ios::trunc);
          for (const auto &e : entries_) {
            if (e.owned && e.device != kAudioObjectUnknown) {
              out << static_cast<unsigned long>(e.device) << "\n";
            }
          }
        }
        std::filesystem::rename(tmp, journal_path_, ec);
      }

    public:
      explicit OutputMute(const std::filesystem::path &config_dir) {
        if (!config_dir.empty()) {
          journal_path_ = config_dir / "host_audio_recovery.txt";
        }
        recover_previous_crash_mute();
        for (const auto &p : outputs)
          AudioObjectAddPropertyListener(kAudioObjectSystemObject, &p, on_output_change, nullptr);
      }
      ~OutputMute() {
        for (const auto &p : outputs)
          AudioObjectRemovePropertyListener(kAudioObjectSystemObject, &p, on_output_change, nullptr);
        apply(false);
      }
      void apply(bool mute) {
        const AudioDeviceID playback = mute ? device(outputs[0]) : kAudioObjectUnknown;
        const AudioDeviceID alerts = mute ? device(outputs[1]) : kAudioObjectUnknown;
        for (auto &entry : entries_) {
          if (entry.device == playback || entry.device == alerts) continue;
          if (entry.owned) write(entry.device, 0);
          entry = {};
        }
        for (const auto id : {playback, alerts}) {
          if (!id || entries_[0].device == id || entries_[1].device == id) continue;
          auto &entry = entries_[entries_[0].device ? 1 : 0];
          entry.device = id;
          UInt32 current = 0;
          UInt32 size = sizeof(current);
          if (AudioObjectGetPropertyData(id, &mute_property, 0, nullptr, &size, &current) == noErr) {
            if (current) continue;
            entry.owned = write(id, 1);
          }
          if (!entry.owned) std::fputs("CoreAudio: output does not support software mute\n", stderr);
        }
        sync_journal();
      }
    };

    void receive(SCStream *stream, CMSampleBufferRef sample) {
      if (!enabled()) return;
      with_stereo_pcm(sample, [&](const float *left, const float *right, std::size_t frames) {
        auto &s = state();
        std::lock_guard lock(s.mutex);
        if (s.pcm.push((__bridge const void *)stream, left, right, frames)) s.wake.notify_one();
      });
    }
  }
}

@interface VVHostAudioOutput : NSObject<SCStreamOutput>
@end

@implementation VVHostAudioOutput
- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)sample ofType:(SCStreamOutputType)type {
  if (type == SCStreamOutputTypeAudio) vibe::host_daemon::mac_audio::receive(stream, sample);
}
@end

namespace vibe::host_daemon::mac_audio {
  static VVHostAudioOutput *output() {
    static VVHostAudioOutput *receiver = [VVHostAudioOutput new];
    return receiver;
  }

  bool enabled() noexcept {
    return state().capture.load(std::memory_order_acquire);
  }

  void configure(SCStreamConfiguration *config) noexcept {
    config.capturesAudio = enabled();
    config.sampleRate = 48000;
    const uint32_t ch = state().channels.load(std::memory_order_acquire);
    config.channelCount = (ch >= 8U) ? 8 : ((ch >= 6U) ? 6 : 2);
    config.excludesCurrentProcessAudio = YES;
  }

  void attach(SCStream *stream) noexcept {
    static dispatch_queue_t queue = dispatch_queue_create("com.github.vvremote.host.audio", DISPATCH_QUEUE_SERIAL);
    NSError *error = nil;
    if (![stream addStreamOutput:output() type:SCStreamOutputTypeAudio sampleHandlerQueue:queue error:&error]) {
      std::fprintf(stderr, "ScreenCaptureKit: failed to attach audio (%ld)\n", static_cast<long>(error.code));
      return;
    }
    auto &s = state();
    std::lock_guard lock(s.mutex);
    s.pcm.attach((__bridge const void *)stream);
    s.wake.notify_one();
  }

  void detach(SCStream *stream) noexcept {
    {
      auto &s = state();
      std::lock_guard lock(s.mutex);
      s.pcm.detach((__bridge const void *)stream);
      s.wake.notify_one();
    }
    [stream removeStreamOutput:output() type:SCStreamOutputTypeAudio error:nullptr];
  }

  void set_target(HostAudioRoutingTarget mode, uint64_t session, uint32_t channels) noexcept {
    auto &s = state();
    std::lock_guard lock(s.mutex);
    const uint32_t norm_ch = (channels >= 8U) ? 8U : ((channels >= 6U) ? 6U : 2U);
    s.channels.store(norm_ch, std::memory_order_release);
    if (!s.pcm.route(mode, session)) return;
#if defined(VIBE_HAS_FFMPEG)
    s.capture.store(s.pcm.enabled(), std::memory_order_release);
#endif
    s.wake.notify_one();
  }

  void stop() noexcept {
    auto &s = state();
    std::lock_guard lock(s.mutex);
    s.capture.store(false, std::memory_order_release);
    s.pcm.route(HostAudioRoutingTarget::StandbyRestore, 0);
    s.wake.notify_one();
  }

  void run(const std::atomic<bool> &stop, const std::filesystem::path &config_dir, const EncodedAudioPacketCallback &send) {
    auto &s = state();
    OutputMute outputs(config_dir);
    uint64_t active = 0;
    unsigned tail = 0;
    std::unique_ptr<HostOpusAudioEncoder> encoder;
    const EncodedAudioPacketCallback emit = [&](uint16_t mask, uint16_t rms, uint32_t duration,
                                                const uint8_t *packet, std::size_t bytes) {
      {
        std::lock_guard lock(s.mutex);
        if (s.pcm.revision() != active || !s.pcm.enabled()) return;
      }
      if (send) send(mask, rms, duration, packet, bytes);
    };
    StereoPcmQueue::Block block;
    while (true) {
      std::unique_lock lock(s.mutex);
      s.wake.wait(lock, [&] {
        return stop.load(std::memory_order_acquire) || s.output_changed ||
               active != s.pcm.revision() || s.pcm.ready();
      });
      if (stop.load(std::memory_order_acquire)) break;
      const bool reset = active != s.pcm.revision();
      active = s.pcm.revision();
      const bool refresh = std::exchange(s.output_changed, false);
      const bool mute = s.pcm.mute();
      const bool ready = s.pcm.pop(block);
      lock.unlock();
      if (reset || refresh) outputs.apply(mute);
      if (reset) {
        encoder.reset();
        tail = 0;
      }
      if (!ready) continue;
      const bool audible = std::any_of(block.begin(), block.end(), [](float v) {
        return std::isfinite(v) && std::abs(v) > 1e-5f;
      });
      if (audible) tail = 25;
      else if (!tail) continue;
      if (!encoder) encoder = std::make_unique<HostOpusAudioEncoder>();
      encoder->encode_interleaved_f32(block.data(), StereoPcmQueue::frames, emit);
      if (!audible && --tail == 0) encoder->reset();
    }
  }
}
