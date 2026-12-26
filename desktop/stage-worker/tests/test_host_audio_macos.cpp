#include "host_audio_pcm.h"
#if defined(__APPLE__)
  #include "host_audio_sample.h"
#endif

#include <array>
#include <cstdio>
#include <cstdlib>
#include <deque>
#include <random>

using Queue = vibe::host_daemon::mac_audio::StereoPcmQueue;
using Route = vibe::host_daemon::HostAudioRoutingTarget;

namespace {
  void check(bool value, const char *reason) {
    if (value) return;
    std::fprintf(stderr, "test_host_audio_macos: %s\n", reason);
    std::exit(1);
  }

  void sessions() {
    Queue q;
    Queue::Block out{}, input{};
    const int source = 0, next = 0;
    q.attach(&source);
    check(!q.enabled() && !q.mute(), "standby must not route or mute");
    check(!q.push(&source, input.data(), nullptr, Queue::frames), "unexpected standby audio");
    q.route(Route::ActiveHostOnly, 1);
    check(!q.enabled() && !q.mute(), "host playback must not capture");
    q.route(Route::ActiveControllerOnly, 1);
    check(q.enabled() && q.mute(), "expected controller-only mute");
    check(q.push(&source, input.data(), nullptr, Queue::frames), "missing input");
    const auto revision = q.revision();
    q.route(Route::ActiveControllerOnly, 1);
    check(q.revision() == revision && q.ready(), "steady route must not discard samples");
    q.route(Route::ActiveControllerOnly, 2);
    check(q.revision() != revision && !q.pop(out), "same-mode sessions shared samples");
    q.route(Route::ActiveBoth, 2);
    check(q.enabled() && !q.mute(), "both must capture and restore");
    q.attach(&next);
    q.detach(&source);
    check(!q.push(&source, input.data(), nullptr, Queue::frames), "stale source callback accepted");
    check(q.push(&next, input.data(), nullptr, Queue::frames), "new source detached unexpectedly");
    q.detach(&next);
    check(!q.pop(out) && !q.push(&next, input.data(), nullptr, Queue::frames), "detached audio accepted");
    q.route(Route::HoldHostMuteOnly, 0);
    check(!q.enabled() && q.mute(), "privacy hold must mute without capture");
    q.route(Route::StandbyRestore, 0);
    check(!q.enabled() && !q.mute(), "standby must restore");
  }

  void bounded_pcm() {
    Queue q;
    q.attach(&q);
    q.route(Route::ActiveBoth, 1);
    Queue::Block out;
    constexpr std::size_t samples = Queue::capacity + 512;
    std::array<float, samples> left, right;
    std::array<float, 2 * samples> stereo;
    std::deque<float> expected;
    std::mt19937 rng(19);
    unsigned index = 0;
    for (int round = 0; round < 1000; ++round) {
      const std::size_t count = 1U + rng() % samples;
      for (std::size_t i = 0; i < count; ++i) {
        left[i] = stereo[2 * i] = static_cast<float>(++index);
        right[i] = stereo[2 * i + 1] = -left[i];
        expected.push_back(left[i]);
        if (expected.size() > Queue::capacity) expected.pop_front();
      }
      if (round % 2) q.push(&q, left.data(), right.data(), count);
      else q.push(&q, stereo.data(), nullptr, count);
      const auto pops = rng() % 6;
      for (unsigned i = 0; i < pops; ++i) {
        const bool complete = q.pop(out);
        check(complete == (expected.size() >= Queue::frames), "queue violated the 40 ms bound or fabricated a block");
        if (!complete) break;
        for (std::size_t j = 0; j < Queue::frames; ++j) {
          const float sample = expected.front();
          expected.pop_front();
          check(out[2 * j] == sample && out[2 * j + 1] == -sample, "stereo order, overflow or wraparound error");
        }
      }
    }
  }

#if defined(__APPLE__)
  // Exercise CoreMedia's actual AudioBufferList layout without triggering a
  // screen recording permission prompt or changing the runner's audio route.
  void native_sample(bool planar, int rate, bool split = false) {
    AudioStreamBasicDescription fmt{};
    fmt.mSampleRate = rate;
    fmt.mFormatID = kAudioFormatLinearPCM;
    fmt.mFormatFlags = kAudioFormatFlagsNativeFloatPacked;
    if (planar) fmt.mFormatFlags |= kAudioFormatFlagIsNonInterleaved;
    fmt.mBytesPerFrame = fmt.mBytesPerPacket = sizeof(float) * (planar ? 1U : 2U);
    fmt.mFramesPerPacket = 1;
    fmt.mBitsPerChannel = 32;
    fmt.mChannelsPerFrame = 2;
    CMAudioFormatDescriptionRef format = nullptr;
    check(CMAudioFormatDescriptionCreate(nullptr, &fmt, 0, nullptr, 0, nullptr, nullptr, &format) == noErr,
          "CMAudioFormatDescriptionCreate");

    alignas(16) Queue::Block input{};
    for (std::size_t i = 0; i < Queue::frames; ++i) {
      input[planar ? i : 2 * i] = 0.25f;
      input[planar ? Queue::frames + i : 2 * i + 1] = -0.75f;
    }
    CMBlockBufferRef data = nullptr;
    const std::size_t bytes = split ? sizeof(input) / 2 : sizeof(input);
    check(CMBlockBufferCreateWithMemoryBlock(nullptr, input.data(), bytes, kCFAllocatorNull, nullptr,
                                             0, bytes, 0, &data) == noErr,
          "CMBlockBufferCreateWithMemoryBlock");
    if (split)
      check(CMBlockBufferAppendMemoryBlock(data, input.data() + Queue::frames, bytes, kCFAllocatorNull,
                                            nullptr, 0, bytes, 0) == noErr, "CMBlockBufferAppendMemoryBlock");
    CMSampleBufferRef sample = nullptr;
    const CMSampleTimingInfo timing{CMTimeMake(1, rate), kCMTimeZero, kCMTimeInvalid};
    const std::size_t size = fmt.mBytesPerFrame;
    check(CMSampleBufferCreateReady(nullptr, data, format, Queue::frames, 1, &timing,
                                    planar ? 0 : 1, planar ? nullptr : &size, &sample) == noErr,
          "CMSampleBufferCreateReady");
    Queue q;
    q.route(Route::ActiveBoth, 1);
    q.attach(&q);
    using namespace vibe::host_daemon::mac_audio;
    unsigned calls = 0;
    const auto result = with_stereo_pcm(sample, [&](const float *l, const float *r, std::size_t n) {
      ++calls;
      check(n == Queue::frames && (r != nullptr) == planar, "unexpected channel count or frame size");
      q.push(&q, l, r, n);
    });
    const auto expected = rate == 48000 ? PcmRead::Ok : PcmRead::WrongRate;
    if (result != expected || calls != (rate == 48000 ? 1U : 0U)) {
      std::fprintf(stderr, "CoreMedia: planar=%d split=%d rate=%d result=%d calls=%u bytes=%zu frames=%lld\n",
                   planar, split, rate, static_cast<int>(result), calls, CMBlockBufferGetDataLength(data),
                   static_cast<long long>(CMSampleBufferGetNumSamples(sample)));
      check(false, "CoreMedia read rejected valid stereo PCM or accepted an invalid format");
    }
    CFRelease(sample);
    CFRelease(data);
    CFRelease(format);
    Queue::Block block{};
    check(q.pop(block) == (rate == 48000), "CoreMedia sample rate or buffer layout mismatch");
    if (rate == 48000) {
      for (std::size_t i = 0; i < Queue::frames; ++i)
        check(block[2 * i] == 0.25f && block[2 * i + 1] == -0.75f, "lost CoreMedia channel identity");
    }
  }
#endif
}

int main() {
  sessions();
  bounded_pcm();
#if defined(__APPLE__)
  native_sample(true, 48000);
  native_sample(false, 48000);
  native_sample(true, 48000, true);
  native_sample(true, 44100);
#endif
  std::puts("test_host_audio_macos: OK");
}
