#include "host_video_encoder.h"

#include <iostream>

namespace {
  // Inspect actual wire bytes. An AV_PKT_FLAG_KEY or a forced I picture by
  // itself does not prove a new MediaCodec can start decoding this packet.
  bool is_decodable_avc_idr(const std::vector<uint8_t> &bytes) {
    bool sps = false;
    bool pps = false;
    for (std::size_t i = 0; i + 3 < bytes.size(); ++i) {
      if (bytes[i] || bytes[i + 1] || bytes[i + 2] != 1) continue;
      switch (bytes[i + 3] & 31U) {
        case 7: sps = true; break;
        case 8: pps = true; break;
        case 5: return sps && pps;
        case 1: return false;
      }
    }
    return false;
  }
}

int main() {
  using namespace vibe::host_daemon;
  HostVideoEncoder encoder;
  if (!encoder.configure(1280, 720, 60, 10000, false)) {
    std::cout << "No AVC encoder available\n";
    return 77;
  }
  CapturedDesktopFrame frame {};
  frame.width = 1280;
  frame.height = 720;
  frame.stride_bytes = frame.width * 4;
  frame.bgra_pixels.resize(frame.stride_bytes * frame.height, 127);
  EncodedAccessUnit au;
  int keys = 0;
  int packets = 0;
  for (int tick = 0; tick < 64; ++tick) {
    if (tick == 24) encoder.request_idr();
    frame.bgra_pixels[tick * 4] = 255;
    if (!encoder.encode_bgra_frame(frame, au)) continue;
    if (au.is_keyframe) {
      if (!is_decodable_avc_idr(au.annex_b_bytes)) {
        std::cerr << "Keyframe missing SPS/PPS or IDR at tick " << tick << '\n';
        return 1;
      }
      ++keys;
    } else if (!packets) {
      std::cerr << "First frame not marked as keyframe\n";
      return 1;
    }
    ++packets;
  }
  std::cout << encoder.active_encoder_name() << " produced " << keys
            << " independently decodable keyframes in " << packets << " packets\n";
  if (keys < 2) return 1;
  // Each independent sidebar change must take effect even if size is unchanged.
  const auto check_change = [&](uint32_t w, uint32_t h, uint32_t fps, uint32_t kbps) {
    if (!encoder.configure(w, h, fps, kbps, false)) return false;
    for (int i = 0; i < 32; ++i) {
      if (encoder.encode_bgra_frame(frame, au)) {
        return au.is_keyframe && is_decodable_avc_idr(au.annex_b_bytes) &&
               encoder.configured_width() == w && encoder.configured_height() == h;
      }
    }
    return false;
  };
  return check_change(1280, 720, 30, 10000) && check_change(1280, 720, 30, 5000) &&
         check_change(1920, 1080, 30, 5000) ? 0 : 1;
}
