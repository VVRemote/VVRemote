#include "host_video_encoder.h"
#include "host_chroma_probe.h"

#include <iostream>

namespace {
#if defined(_WIN32) || defined(__linux__)
  bool check_avc444() {
    using namespace vibe::host_daemon;
    auto input = chroma::test_pattern();
    const auto support = HostVideoEncoder::probe_support();
    if (avcodec_find_encoder_by_name("libx264") && !support.avc444.software) return false;
    if (!support.avc444.nvenc) std::cout << "No verified AVC 444 NVENC device\n";
    for (const bool hardware : {false, true}) {
      if (hardware ? !support.avc444.nvenc : !support.avc444.software) continue;
      HostEncoderSettings options {hardware ? "nvenc" : "sw"};
      HostVideoEncoder encoder;
      EncodedAccessUnit au;
      const auto open = [&](int width, int height, unsigned codec = 1) {
        return encoder.configure(width, height, 60, 20000, false, &input, codec, options);
      };
      options.avc444 = Avc444Support {};
      if (open(320, 240)) return false; // No verified path must not select 420.
      options.avc444 = Avc444Support {!hardware, hardware};
      if (open(320, 240, 2) || open(320, 240, 3)) return false;
      input.experiments = 1;
      if (open(320, 240)) return false;
      input.experiments = 0;
      if (!open(320, 240) || encoder.is_hardware_encoder() != hardware || encoder.uses_gpu_input() ||
          !encoder.encode_bgra_frame(input, au) || !chroma::decode_idr(au, chroma::has_full_chroma))
        return false;
      // Check absolute samples as well as contrast, including chroma offsets
      // for letterboxing and pillarboxing. No scaling of the 1px grid here.
      for (auto [width, height] : {std::pair{416, 240}, std::pair{320, 336}, std::pair{320, 240}}) {
        if (!open(width, height) || !encoder.encode_bgra_frame(input, au)) return false;
        if (!chroma::decode_idr(au, [&](const AVFrame &frame) {
          if (frame.format != AV_PIX_FMT_YUV444P || frame.width != width || frame.height != height)
            return false;
          const auto sample = [&](int plane, int x, int y) {
            return frame.data[plane][y * frame.linesize[plane] + x];
          };
          if ((width > 320 || height > 240) &&
              (sample(0, 4, 4) > 24 || sample(1, 4, 4) < 120 || sample(1, 4, 4) > 136 ||
               sample(2, 4, 4) < 120 || sample(2, 4, 4) > 136)) return false;
          const int x = width / 2, y = height / 2;
          const int red_cb = sample(1, x, y), red_cr = sample(2, x, y);
          const int blue_cb = sample(1, x + 1, y), blue_cr = sample(2, x + 1, y);
          std::cout << encoder.active_encoder_name() << " " << width << 'x' << height
                    << " YUV444P Cb/Cr red " << red_cb << '/' << red_cr
                    << " blue " << blue_cb << '/' << blue_cr << '\n';
          return red_cb < 135 && red_cr > 190 && blue_cb > 190 && blue_cr < 155 &&
                 sample(1, x, y + 1) > 190 && sample(2, x, y + 1) < 155;
        })) return false;
      }
      if (!hardware) {
        // Change only the negotiated chroma. The same encoder and geometry
        // must reopen and the alternating colours must now share a sample.
        options.avc444.reset();
        if (!open(320, 240) || !encoder.encode_bgra_frame(input, au) ||
            !chroma::decode_idr(au, [](const AVFrame &frame) {
              if (frame.width != 320 || frame.height != 240 || frame.format != AV_PIX_FMT_YUV420P)
                return false;
              std::cout << "libx264 320x240 YUV420P shared Cb/Cr "
                        << int(frame.data[1][60 * frame.linesize[1] + 80]) << '/'
                        << int(frame.data[2][60 * frame.linesize[2] + 80]) << '\n';
              return true;
            })) return false;
      }
    }
    return true;
  }
#endif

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
#if defined(_WIN32) || defined(__linux__)
  if (!check_avc444()) {
    std::cerr << "AVC 444 round trip or default 420 regression\n";
    return 1;
  }
#endif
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
