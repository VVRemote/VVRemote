#pragma once

#include <CoreAudio/CoreAudio.h>
#include <CoreMedia/CoreMedia.h>
#include <cstddef>

namespace vibe::host_daemon::mac_audio {
  // The pointers are only valid inside the callback, while backing is retained.
  template<class Consumer>
  void with_stereo_pcm(CMSampleBufferRef sample, Consumer consume) {
    if (!sample || !CMSampleBufferIsValid(sample) || !CMSampleBufferDataIsReady(sample)) return;
    const auto desc = CMSampleBufferGetFormatDescription(sample);
    const auto *fmt = desc ? CMAudioFormatDescriptionGetStreamBasicDescription(desc) : nullptr;
    const auto n = CMSampleBufferGetNumSamples(sample);
    if (!fmt || n <= 0 || n > 48000 || fmt->mFormatID != kAudioFormatLinearPCM ||
        fmt->mSampleRate != 48000 || fmt->mChannelsPerFrame != 2 || fmt->mBitsPerChannel != 32 ||
        !(fmt->mFormatFlags & kAudioFormatFlagIsFloat)) return;

    // AudioBufferList has a one-element trailing array. Allow for L/R
    // planes without a heap allocation on every 10 ms callback.
    alignas(AudioBufferList) std::byte storage[offsetof(AudioBufferList, mBuffers) + 2 * sizeof(AudioBuffer)];
    auto *list = reinterpret_cast<AudioBufferList *>(storage);
    CMBlockBufferRef backing = nullptr;
    if (CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
          sample, nullptr, list, sizeof(storage), nullptr, nullptr,
          kCMSampleBufferFlag_AudioBufferList_Assure16ByteAlignment, &backing) != noErr) return;
    const bool planar = (fmt->mFormatFlags & kAudioFormatFlagIsNonInterleaved) != 0;
    const auto frames = static_cast<std::size_t>(n);
    const auto channels = planar ? 1U : 2U;
    auto data = [&](unsigned index) -> const float * {
      const auto &buffer = list->mBuffers[index];
      if (buffer.mNumberChannels != channels || buffer.mDataByteSize < frames * channels * sizeof(float))
        return nullptr;
      return static_cast<const float *>(buffer.mData);
    };
    if (list->mNumberBuffers == (planar ? 2U : 1U) && fmt->mBytesPerFrame == channels * sizeof(float)) {
      const auto *left = data(0);
      const auto *right = planar ? data(1) : nullptr;
      if (left && (!planar || right)) consume(left, right, frames);
    }
    if (backing) CFRelease(backing);
  }
}
