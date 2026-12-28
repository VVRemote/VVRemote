#pragma once

#include <AudioToolbox/AudioToolbox.h>
#include <AudioUnit/AudioUnit.h>
#include <CoreAudio/CoreAudio.h>
#include <atomic>

namespace vibe::host_daemon {
  class PlatformMicEndpoint final : public VirtualMicEndpoint {
    AudioDeviceID id_ = kAudioObjectUnknown;
    AudioUnit unit_ = nullptr;
    bool started_ = false;
    std::array<int16_t, 1440> queue_ {};
    std::atomic<uint32_t> read_ {0}, written_ {0};

    static UInt32 property(AudioObjectID id, AudioObjectPropertySelector selector) {
      AudioObjectPropertyAddress key {selector, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain};
      UInt32 value = 0, bytes = sizeof(value);
      return AudioObjectGetPropertyData(id, &key, 0, nullptr, &bytes, &value) == noErr ? value : 0;
    }

    static bool has_stream(AudioDeviceID id, AudioObjectPropertyScope scope) {
      AudioObjectPropertyAddress key {kAudioDevicePropertyStreams, scope, kAudioObjectPropertyElementMain};
      UInt32 size = 0;
      return AudioObjectGetPropertyDataSize(id, &key, 0, nullptr, &size) == noErr && size >= sizeof(AudioStreamID);
    }

    // The HAL render thread needs only the SPSC ring. Never call QUIC or
    // allocate memory in the callback. Underruns are silent.
    static OSStatus render(void *data, AudioUnitRenderActionFlags *, const AudioTimeStamp *,
                           UInt32, UInt32 frames, AudioBufferList *buffers) {
      auto &self = *static_cast<PlatformMicEndpoint *>(data);
      if (!buffers || buffers->mNumberBuffers != 1 || !buffers->mBuffers[0].mData ||
          frames > buffers->mBuffers[0].mDataByteSize / (2 * sizeof(float))) return kAudio_ParamError;
      auto *out = static_cast<float *>(buffers->mBuffers[0].mData);
      auto index = self.read_.load(std::memory_order_relaxed);
      const auto end = self.written_.load(std::memory_order_acquire);
      for (UInt32 i = 0; i < frames; ++i) {
        const float value = index == end ? 0.0f : self.queue_[index++ % self.queue_.size()] / 32768.0f;
        *out++ = value;
        *out++ = value;
      }
      self.read_.store(index, std::memory_order_release);
      return noErr;
    }

  public:
    ~PlatformMicEndpoint() override {
      if (unit_) {
        if (started_) AudioOutputUnitStop(unit_);
        AudioUnitUninitialize(unit_);
        AudioComponentInstanceDispose(unit_);
      }
    }

    bool open() override {
      CFStringRef uid = CFSTR("BlackHole2ch_UID");
      AudioObjectPropertyAddress key {kAudioHardwarePropertyTranslateUIDToDevice,
                                      kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain};
      UInt32 bytes = sizeof(id_);
      if (AudioObjectGetPropertyData(kAudioObjectSystemObject, &key, sizeof(uid), &uid, &bytes, &id_) != noErr ||
          id_ == kAudioObjectUnknown || property(id_, kAudioDevicePropertyTransportType) != kAudioDeviceTransportTypeVirtual ||
          !property(id_, kAudioDevicePropertyDeviceIsAlive) || !has_stream(id_, kAudioDevicePropertyScopeInput) ||
          !has_stream(id_, kAudioDevicePropertyScopeOutput) ||
          id_ == property(kAudioObjectSystemObject, kAudioHardwarePropertyDefaultOutputDevice) ||
          id_ == property(kAudioObjectSystemObject, kAudioHardwarePropertyDefaultSystemOutputDevice)) return false;

      // HALOutput pins this stream to a device ID. DefaultOutput may migrate
      // to speakers, so it cannot be used for microphone injection.
      AudioComponentDescription desc {kAudioUnitType_Output, kAudioUnitSubType_HALOutput,
                                      kAudioUnitManufacturer_Apple, 0, 0};
      auto component = AudioComponentFindNext(nullptr, &desc);
      if (!component || AudioComponentInstanceNew(component, &unit_) != noErr) return false;
      AudioStreamBasicDescription format {};
      format.mSampleRate = 48000;
      format.mFormatID = kAudioFormatLinearPCM;
      format.mFormatFlags = kAudioFormatFlagsNativeFloatPacked;
      format.mBytesPerPacket = format.mBytesPerFrame = 2 * sizeof(float);
      format.mFramesPerPacket = 1;
      format.mChannelsPerFrame = 2;
      format.mBitsPerChannel = 32;
      AURenderCallbackStruct callback {render, this};
      return AudioUnitSetProperty(unit_, kAudioOutputUnitProperty_CurrentDevice, kAudioUnitScope_Global,
                                  0, &id_, sizeof(id_)) == noErr &&
             AudioUnitSetProperty(unit_, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Input,
                                  0, &format, sizeof(format)) == noErr &&
             AudioUnitSetProperty(unit_, kAudioUnitProperty_SetRenderCallback, kAudioUnitScope_Input,
                                  0, &callback, sizeof(callback)) == noErr &&
             AudioUnitInitialize(unit_) == noErr;
    }

    int writable() override {
      AudioDeviceID current = kAudioObjectUnknown;
      UInt32 size = sizeof(current);
      if (AudioUnitGetProperty(unit_, kAudioOutputUnitProperty_CurrentDevice, kAudioUnitScope_Global,
                               0, &current, &size) != noErr || current != id_ ||
          !property(id_, kAudioDevicePropertyDeviceIsAlive)) return -1;
      const auto queued = written_.load(std::memory_order_relaxed) - read_.load(std::memory_order_acquire);
      return static_cast<int>(queue_.size() - queued);
    }

    bool write(std::span<const int16_t> pcm) override {
      auto index = written_.load(std::memory_order_relaxed);
      for (auto sample : pcm) queue_[index++ % queue_.size()] = sample;
      written_.store(index, std::memory_order_release);
      if (!started_) started_ = AudioOutputUnitStart(unit_) == noErr;
      return started_;
    }
  };
}
