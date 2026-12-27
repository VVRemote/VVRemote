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
  if (!check_change(1280, 720, 30, 10000) || !check_change(1280, 720, 30, 5000) ||
      !check_change(1920, 1080, 30, 5000)) {
    return 1;
  }

  // Verify vendor candidate filtering and preset normalization.
  const auto nv_hevc = HostVideoEncoder::select_encoder_candidates(2, true, "nvenc");
  if (nv_hevc.size() != 1 || std::string(nv_hevc[0]) != "hevc_nvenc") return 2;
  const auto sw_h264 = HostVideoEncoder::select_encoder_candidates(0, false, "sw");
  if (sw_h264.size() != 2 || std::string(sw_h264[0]) != "libx264") return 3;
  if (HostVideoEncoder::normalize_nvenc_preset("5") != "p5" ||
      HostVideoEncoder::normalize_qsv_preset("faster") != "faster" ||
      HostVideoEncoder::normalize_amd_quality("quality") != "quality") {
    return 4;
  }

  // Selecting explicit software encoder must open a software encoder and apply ultrafast preset on x264.
  HostVideoEncoder sw_encoder;
  EncoderPreference sw_pref {"sw", "5", "faster", "quality"};
  if (sw_encoder.configure(1280, 720, 60, 10000, false, nullptr, 0, sw_pref)) {
    if (!HostVideoEncoder::encoder_matches_vendor(sw_encoder.active_encoder_name(), "sw")) {
      std::cerr << "Expected software encoder for vendor=sw, got " << sw_encoder.active_encoder_name() << '\n';
      return 5;
    }
    if (sw_encoder.active_encoder_name().find("x264") != std::string::npos &&
        sw_encoder.applied_preset_option() != "ultrafast") {
      std::cerr << "Expected ultrafast preset on libx264, got " << sw_encoder.applied_preset_option() << '\n';
      return 6;
    }
  }

  // Selecting an explicit hardware vendor must either open a matching hardware encoder with the
  // configured preset or fall back cleanly to software AVC on CPU input.
  for (const auto &[vendor, expected_preset] : std::vector<std::pair<std::string, std::string>>{
         {"nvenc", "p5"}, {"qsv", "faster"}, {"amd", "quality"},
       }) {
    HostVideoEncoder vendor_encoder;
    EncoderPreference pref {vendor, "5", "faster", "quality"};
    if (vendor_encoder.configure(1280, 720, 60, 10000, false, nullptr, 0, pref)) {
      const auto active = vendor_encoder.active_encoder_name();
      if (HostVideoEncoder::encoder_matches_vendor(active, vendor)) {
        if (vendor_encoder.applied_preset_option() != expected_preset) {
          std::cerr << "Preset mismatch for " << active << ": got " << vendor_encoder.applied_preset_option()
                    << ", expected " << expected_preset << '\n';
          return 7;
        }
      } else if (!HostVideoEncoder::encoder_matches_vendor(active, "sw")) {
        std::cerr << "Unexpected non-matching fallback encoder for " << vendor << ": " << active << '\n';
        return 8;
      }
    }
  }
  return 0;
}
