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
  const auto check_change = [&](uint32_t w, uint32_t h, uint32_t fps, uint32_t kbps,
                                const HostEncoderSettings &settings = {}) {
    if (!encoder.configure(w, h, fps, kbps, false, nullptr, 0, settings)) return false;
    if (encoder.active_settings() != sanitize_encoder_settings(settings)) return false;
    for (int i = 0; i < 32; ++i) {
      if (encoder.encode_bgra_frame(frame, au)) {
        return au.is_keyframe && is_decodable_avc_idr(au.annex_b_bytes) &&
               encoder.configured_width() == w && encoder.configured_height() == h;
      }
    }
    return false;
  };
  if (!check_change(1280, 720, 30, 10000) || !check_change(1280, 720, 30, 5000) ||
      !check_change(1920, 1080, 30, 5000)) {
    return 1;
  }

  // Tuning changes must reopen the encoder cleanly and emit an IDR keyframe.
  const HostEncoderSettings base_tuning {"auto", "3", "faster", "balanced", 24};
  if (!check_change(1920, 1080, 30, 5000, base_tuning)) return 1;
  // Equivalent aliases must not reset the stream. Use the same image and
  // allow buffered CPU encoders to finish producing the next access unit.
  if (!encoder.configure(1920, 1080, 30, 5000, false, nullptr, 0, {"auto", "P3", "faster", "balanced", 24})) {
    return 1;
  }
  bool emitted = false;
  for (int i = 0; i < 32 && !emitted; ++i) emitted = encoder.encode_bgra_frame(frame, au);
  if (!emitted || au.is_keyframe) {
    std::cerr << "Equivalent tuning triggered unexpected reopen\n";
    return 1;
  }
  // Changing any tuning field must trigger a reopen and fresh decodable IDR.
  if (!check_change(1920, 1080, 30, 5000, {"auto", "p3", "faster", "balanced", 18}) ||
      !check_change(1920, 1080, 30, 5000, {"auto", "p7", "faster", "balanced", 18}) ||
      !check_change(1920, 1080, 30, 5000, {"auto", "p7", "medium", "balanced", 18}) ||
      !check_change(1920, 1080, 30, 5000, {"auto", "p7", "medium", "quality", 18})) {
    std::cerr << "Tuning change did not reopen with fresh IDR\n";
    return 1;
  }
  return 0;
}
