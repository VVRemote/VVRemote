#include "host_encoder_catalog.h"
#include "host_linux_encoder.h"
#include "host_video_encoder.h"

#include <algorithm>
#include <cstring>
#include <iostream>

extern "C" {
  #include <libavcodec/avcodec.h>
}

using namespace vibe::host_daemon;

#define CHECK(expr) do { if (!(expr)) { \
  std::cerr << "Linux encoder check failed at " << __LINE__ << ": " #expr "\n"; return 1; \
} } while (false)

namespace {
  bool fresh_decode(const EncodedAccessUnit &au, unsigned codec) {
    const auto id = codec == 1 ? AV_CODEC_ID_H264 : codec == 2 ? AV_CODEC_ID_HEVC : AV_CODEC_ID_AV1;
    const AVCodec *decoder = codec == 3 ? avcodec_find_decoder_by_name("libdav1d") : nullptr;
    if (!decoder) decoder = avcodec_find_decoder(id);
    if (!decoder || !au.is_keyframe || !independent_refresh(au.annex_b_bytes, codec)) return false;
    auto *ctx = avcodec_alloc_context3(decoder);
    auto *frame = av_frame_alloc();
    auto *packet = av_packet_alloc();
    bool ok = false;
    if (ctx && frame && packet && av_new_packet(packet, static_cast<int>(au.annex_b_bytes.size())) >= 0) {
      std::memcpy(packet->data, au.annex_b_bytes.data(), au.annex_b_bytes.size());
      ctx->thread_count = 1;
      ctx->flags |= AV_CODEC_FLAG_LOW_DELAY;
      if (avcodec_open2(ctx, decoder, nullptr) == 0 && avcodec_send_packet(ctx, packet) == 0) {
        (void)avcodec_send_packet(ctx, nullptr);
        if (avcodec_receive_frame(ctx, frame) == 0 && frame->width == 640 && frame->height == 360 &&
            frame->format == AV_PIX_FMT_YUV420P) {
          const auto *row = frame->data[0] + frame->linesize[0] * 180;
          // 4:3 footage into a 16:9 track. Ensure NV12 padding was uploaded
          // with limited-range black and that the middle is the test image.
          ok = row[32] <= 24 && row[608] <= 24 && row[320] >= 100 && row[320] <= 150;
        }
      }
    }
    av_packet_free(&packet);
    av_frame_free(&frame);
    avcodec_free_context(&ctx);
    return ok;
  }

  bool round_trip(unsigned codec, const HostEncoderSettings &options, bool hardware) {
    CapturedDesktopFrame src {};
    src.width = 320;
    src.height = 240;
    src.stride_bytes = 4 * src.width + 32;
    src.bgra_pixels.resize(src.stride_bytes * src.height, 127);
    HostVideoEncoder encoder;
    EncodedAccessUnit au;
    for (unsigned attempt = 0; attempt < 16; ++attempt) {
      if (!encoder.configure(640, 360, 60, 10000, codec == 1, &src, codec, options)) return false;
      if (encoder.uses_gpu_input() || hardware != encoder.is_hardware_encoder()) return false;
      if (!encoder.encode_bgra_frame(src, au)) {
        if (!encoder.is_open()) continue;
        return false;
      }
      if (!fresh_decode(au, codec)) return false;
      src.bgra_pixels[192] ^= 255;
      if (!encoder.encode_bgra_frame(src, au)) {
        if (!encoder.is_open()) continue;
        return false;
      }
      encoder.request_idr();
      if (!encoder.encode_bgra_frame(src, au)) {
        if (!encoder.is_open()) continue;
        return false;
      }
      if (!fresh_decode(au, codec)) return false;
      std::cout << encoder.active_encoder_name() << " passed fresh decode and requested refresh\n";
      return true;
    }
    return false;
  }
}

int main(int argc, char **argv) {
  const bool hardware = argc == 2 && std::string_view(argv[1]) == "--hardware";
  HostEncoderSettings options;
  if (!hardware) options.vendor = "sw";
  const auto support = HostVideoEncoder::probe_support(options);
  CHECK(!support.transforms && support.codecs == support.cpu_input_codecs);
  if (hardware) {
    if (!support.codecs) {
      std::cout << "No working Linux hardware encoder. Compiled devices do not count.\n";
      return 77;
    }
  } else {
    CHECK(!support.codecs);
    constexpr uint8_t non_idr[] = {0, 0, 1, 7, 0, 0, 1, 8, 0, 0, 1, 1};
    constexpr uint8_t no_vps[] = {0, 0, 1, 66, 0, 0, 1, 68, 0, 0, 1, 38};
    constexpr uint8_t no_sequence[] = {0x32, 0x01, 0x10};
    constexpr uint8_t truncated_obu[] = {0x0a, 0x01, 0x00, 0x32, 0x80};
    CHECK(!independent_refresh(non_idr, 1));
    CHECK(!independent_refresh(no_vps, 2));
    CHECK(!independent_refresh(no_sequence, 3));
    CHECK(!independent_refresh(truncated_obu, 3));
    if (avcodec_find_encoder_by_name("libx264")) CHECK(support.software_codecs & 1);
    if (avcodec_find_encoder_by_name("libx265")) CHECK(support.software_codecs & 2);
    const auto vendors = HostVideoEncoder::available_vendors();
    const auto &working = HostVideoEncoder::working_vendors();
    CHECK(&working == &HostVideoEncoder::working_vendors());
    CHECK((std::find(working.begin(), working.end(), "sw") != working.end()) == bool(support.software_codecs));
    for (const auto &name : working)
      CHECK(std::find(vendors.begin(), vendors.end(), name) != vendors.end());
    const bool has_qsv = avcodec_find_encoder_by_name("h264_qsv") || avcodec_find_encoder_by_name("hevc_qsv") ||
                         avcodec_find_encoder_by_name("av1_qsv");
    CHECK((std::find(vendors.begin(), vendors.end(), "qsv") != vendors.end()) == has_qsv);
    if (!has_qsv && (support.software_codecs & 1)) {
      HostEncoderSettings absent;
      absent.vendor = "qsv";
      CHECK(std::find(working.begin(), working.end(), "qsv") == working.end());
      CHECK(round_trip(1, absent, false));
    }
    if (linux_encoder_devices("h264_vaapi").empty()) {
      HostEncoderSettings missing_display;
      missing_display.vendor = "vaapi";
      CHECK(std::find(working.begin(), working.end(), "vaapi") == working.end());
      const auto fallback = HostVideoEncoder::probe_support(missing_display);
      CHECK(!fallback.codecs && fallback.software_codecs == support.software_codecs);
      if (fallback.software_codecs & 2) CHECK(round_trip(2, missing_display, false));
    }
    HostVideoEncoder unavailable;
    if (!avcodec_find_encoder_by_name("libaom-av1"))
      CHECK(!unavailable.configure(640, 360, 60, 10000, false, nullptr, 3, options));
    CHECK(!unavailable.configure(640, 360, 60, 10000, false, nullptr, 4, options));
  }
  const auto mask = hardware ? support.codecs : support.software_codecs;
  if (!mask) return 77;
  for (unsigned codec = 1; codec <= 3; ++codec) {
    if (mask & (1U << (codec - 1))) CHECK(round_trip(codec, options, hardware));
  }
  return 0;
}
