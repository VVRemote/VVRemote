#include "host_apple_annex.h"
#include "host_apple_encoder.h"
#include "host_apple_wake.h"

#include <iostream>
#include <thread>

#define CHECK(condition) do { if (!(condition)) { std::cerr << #condition << " failed\n"; return 1; } } while (false)

int main() {
  using namespace vibe::host_daemon;
  using apple::Access;
  const uint8_t h264[] {0, 0, 0, 2, 0x06, 1, 0, 0, 0, 3, 0x65, 2, 3};
  const uint8_t hevc[] {0, 3, 38, 1, 9};
  const uint8_t delta[] {2, 0x41, 3};
  const uint8_t mixed[] {1, 0x41, 1, 0x65};
  const uint8_t bad[] {0xff, 0xff, 0xff, 0xff, 0x65};
  CHECK(apple::classify(h264, 4, false) == Access::Anchor);
  CHECK(apple::classify(hevc, 2, true) == Access::Anchor);
  CHECK(apple::classify(delta, 1, false) == Access::Delta);
  CHECK(apple::classify(std::span(h264).first<12>(), 4, false) == Access::Invalid);
  CHECK(apple::classify(mixed, 1, false) == Access::Invalid);
  CHECK(apple::classify(delta, 0, false) == Access::Invalid);
  CHECK(apple::classify(bad, 4, false) == Access::Invalid);
  std::vector<uint8_t> bytes;
  apple::append_validated(bytes, h264, 4);
  apple::append_validated(bytes, hevc, 2);
  const std::vector<uint8_t> expected {0, 0, 0, 1, 6, 1, 0, 0, 0, 1, 0x65, 2, 3, 0, 0, 0, 1, 38, 1, 9};
  CHECK(bytes == expected);

  using Clock = std::chrono::steady_clock;
  vibe::video::AppleFrameWake wake;
  CHECK(!wake.wait_until(Clock::now()));
  {
    std::lock_guard guard(wake.lock);
    for (int i = 0; i < 1000; ++i) wake.publish_locked();
  }
  CHECK(wake.wait_until(Clock::now()));
  {
    std::lock_guard guard(wake.lock);
    wake.drain_locked();
  }
  CHECK(!wake.wait_until(Clock::now()));
  std::thread producer([&] {
    std::lock_guard guard(wake.lock);
    wake.publish_locked();
  });
  const bool woke = wake.wait_until(Clock::now() + std::chrono::seconds(1));
  producer.join();
  CHECK(woke);

#if defined(__APPLE__)
  // Runs without any screen-recording or accessibility permission.
  CapturedDesktopFrame preview;
  CHECK(HostScreenCapturer::self_test_frame(preview));
  CHECK(!HostScreenCapturer::encode_preview_bmp_data_uri(preview).empty());
  auto frame = AppleVideoEncoder::probe_frame();
  CHECK(frame.apple_pixel && frame.bgra_pixels.empty());
  HostVideoEncoder encoder;
  if (!encoder.configure(frame.width, frame.height, 60, 10000, false, &frame, 1)) {
    std::cout << "VideoToolbox hardware encoder unavailable on this machine\n";
    return 77;
  }
  for (auto codec : {1u, 2u}) {
    if (codec == 2 && !encoder.configure(frame.width, frame.height, 60, 10000, false, &frame, codec)) continue;
    CHECK(encoder.is_open() && encoder.uses_gpu_input());
    CHECK(!encoder.configure(frame.width, frame.height, 60, 10000, false, &frame, 3));
    CHECK(!encoder.configure(frame.width + 16, frame.height, 60, 10000, false, &frame, codec));
    EncodedAccessUnit unit;
    for (auto i = 0; i < 6; ++i) {
      if (i == 2) encoder.update_bitrate_kbps(7500);
      if (i == 4) encoder.request_idr();
      CHECK(encoder.configure(frame.width, frame.height, 60, 10000, false, &frame, codec));
      CHECK(encoder.encode_bgra_frame(frame, unit));
      CHECK(unit.annex_b_bytes.size() > 5 && unit.annex_b_bytes[3] == 1);
      if (i == 0 || i == 4) {
        CHECK(unit.is_keyframe);
        const int first = unit.annex_b_bytes[4];
        CHECK(codec == 1 ? (first & 31) == 7 : ((first >> 1) & 63) == 32);
      }
    }
  }
#endif
  return 0;
}
