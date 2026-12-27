#pragma once

#include <CoreAudio/CoreAudio.h>
#include <CoreMedia/CoreMedia.h>
#include <cstddef>
#include <cstdint>

namespace vibe::host_daemon::mac_audio {
  enum class PcmRead {
    Ok,
    NotReady,
    BadFormat,
    WrongRate,
    WrongStride,
    BufferError,
    BadLayout
  };

  // Pointers are only valid inside the callback, while the sample or
  // temporary AudioBufferList backing is retained.
  template<class Consumer>
  PcmRead with_stereo_pcm(CMSampleBufferRef sample, Consumer consume) {
    if (!sample || !CMSampleBufferIsValid(sample) || !CMSampleBufferDataIsReady(sample)) {
      return PcmRead::NotReady;
    }
    const auto desc = CMSampleBufferGetFormatDescription(sample);
    const auto *fmt = desc ? CMAudioFormatDescriptionGetStreamBasicDescription(desc) : nullptr;
    const auto n = CMSampleBufferGetNumSamples(sample);
    if (!fmt || n <= 0 || n > 48000 || fmt->mFormatID != kAudioFormatLinearPCM ||
        fmt->mChannelsPerFrame != 2 || fmt->mBitsPerChannel != 32 ||
        !(fmt->mFormatFlags & kAudioFormatFlagIsFloat) ||
        (fmt->mFormatFlags & kAudioFormatFlagIsBigEndian)) {
      return PcmRead::BadFormat;
    }
    if (fmt->mSampleRate != 48000) {
      return PcmRead::WrongRate;
    }
    const bool planar = (fmt->mFormatFlags & kAudioFormatFlagIsNonInterleaved) != 0;
    const auto frames = static_cast<std::size_t>(n);
    const auto channels = planar ? 1U : 2U;
    if (fmt->mBytesPerFrame != channels * sizeof(float)) {
      return PcmRead::WrongStride;
    }

    // A single CMBlockBuffer can contain both planar channels. Its number
    // of memory blocks is not a channel count. Only infer the plane offset
    // when we know it has no padding and the whole range is accessible.
    auto bytes = CMSampleBufferGetDataBuffer(sample);
    std::size_t contiguous = 0, total = 0;
    char *address = nullptr;
    if (bytes && CMBlockBufferGetDataPointer(bytes, 0, &contiguous, &total, &address) == noErr &&
        address && total == 2 * frames * sizeof(float) &&
        reinterpret_cast<std::uintptr_t>(address) % alignof(float) == 0) {
      const auto *samples = reinterpret_cast<const float *>(address);
      if (contiguous == total) {
        consume(samples, planar ? samples + frames : nullptr, frames);
        return PcmRead::Ok;
      }
      if (planar && contiguous == total / 2 &&
          CMBlockBufferGetDataPointer(bytes, total / 2, &contiguous, nullptr, &address) == noErr &&
          address && contiguous == total / 2 && reinterpret_cast<std::uintptr_t>(address) % alignof(float) == 0) {
        consume(samples, reinterpret_cast<const float *>(address), frames);
        return PcmRead::Ok;
      }
    }

    // AudioBufferList has a one-element trailing array. Allow for L/R
    // planes without a heap allocation on every 10 ms callback.
    alignas(AudioBufferList) std::byte storage[offsetof(AudioBufferList, mBuffers) + 2 * sizeof(AudioBuffer)];
    auto *list = reinterpret_cast<AudioBufferList *>(storage);
    CMBlockBufferRef backing = nullptr;
    if (CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
          sample,
          nullptr,
          list,
          sizeof(storage),
          nullptr,
          nullptr,
          kCMSampleBufferFlag_AudioBufferList_Assure16ByteAlignment,
          &backing
        ) != noErr) {
      return PcmRead::BufferError;
    }
    auto data = [&](unsigned index) -> const float * {
      const auto &buffer = list->mBuffers[index];
      if (buffer.mNumberChannels != channels || buffer.mDataByteSize < frames * channels * sizeof(float)) {
        return nullptr;
      }
      return static_cast<const float *>(buffer.mData);
    };
    auto result = PcmRead::BadLayout;
    if (list->mNumberBuffers == (planar ? 2U : 1U)) {
      const auto *left = data(0);
      const auto *right = planar ? data(1) : nullptr;
      if (left && (!planar || right)) {
        consume(left, right, frames);
        result = PcmRead::Ok;
      }
    }
    if (backing) {
      CFRelease(backing);
    }
    return result;
  }
}  // namespace vibe::host_daemon::mac_audio
