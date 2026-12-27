#include "host_media_capabilities.h"

#include <iostream>

#define CHECK(expr)                                                                         \
  do {                                                                                      \
    if (!(expr)) {                                                                          \
      std::cerr << "HostMediaCapabilities check failed at line " << __LINE__ << ": " #expr  \
                << '\n';                                                                    \
      return 1;                                                                             \
    }                                                                                       \
  } while (false)

int main() {
  using namespace vibe::host_daemon;

  // 1. Linux X11 host: no HW encoder, software H.264 only, 8-bit SDR capture.
  {
    HostMediaProbeInputs linux_in {};
    linux_in.hw_codecs_mask = 0U;
    linux_in.sw_codecs_mask = kVspCodecBitH264;
    linux_in.capture_hdr10_capable = false;
    linux_in.capture_max_bit_depth = 8U;
    linux_in.hevc_mode = "3";
    linux_in.av1_mode = "3";
    const auto caps = resolve_host_media_capabilities(linux_in);
    CHECK(caps.supported_codecs_mask == kVspCodecBitH264);
    CHECK(caps.hw_codecs_mask == 0U);
    CHECK(!caps.hdr10_capable);
    CHECK(!caps.dynamic_hdr_capable);
    CHECK(caps.max_bit_depth == 8U);
  }

  // 2. macOS host with VideoToolbox H.264 + HEVC and hevc_mode enabled: 8-bit SDR only, no AV1.
  {
    HostMediaProbeInputs mac_in {};
    mac_in.hw_codecs_mask = kVspCodecBitH264 | kVspCodecBitHevc;
    mac_in.sw_codecs_mask = kVspCodecBitH264;
    mac_in.capture_hdr10_capable = false;
    mac_in.capture_max_bit_depth = 8U;
    mac_in.hevc_mode = "3";
    mac_in.av1_mode = "3";
    const auto caps = resolve_host_media_capabilities(mac_in);
    CHECK(caps.supported_codecs_mask == (kVspCodecBitH264 | kVspCodecBitHevc));
    CHECK(caps.hw_codecs_mask == (kVspCodecBitH264 | kVspCodecBitHevc));
    CHECK(!caps.hdr10_capable);
    CHECK(!caps.dynamic_hdr_capable);
    CHECK(caps.max_bit_depth == 8U);

    // Explicitly disabling HEVC restricts macOS host to H.264 only.
    mac_in.hevc_mode = "1";
    const auto avc_only = resolve_host_media_capabilities(mac_in);
    CHECK(avc_only.supported_codecs_mask == kVspCodecBitH264);
    CHECK(avc_only.hw_codecs_mask == kVspCodecBitH264);
    CHECK(!avc_only.hdr10_capable);
  }

  // 3. Windows host with full GPU H.264 + HEVC + AV1 and HDR10 capture.
  {
    HostMediaProbeInputs win_in {};
    win_in.hw_codecs_mask = kVspCodecBitH264 | kVspCodecBitHevc | kVspCodecBitAv1;
    win_in.sw_codecs_mask = kVspCodecBitH264;
    win_in.capture_hdr10_capable = true;
    win_in.capture_max_bit_depth = 10U;
    win_in.hevc_mode = "3";
    win_in.av1_mode = "3";
    const auto caps = resolve_host_media_capabilities(win_in);
    CHECK(caps.supported_codecs_mask == kVspKnownCodecsMask);
    CHECK(caps.hw_codecs_mask == kVspKnownCodecsMask);
    CHECK(caps.hdr10_capable);
    CHECK(!caps.dynamic_hdr_capable);
    CHECK(caps.max_bit_depth == 10U);

    // Windows GPU without AV1 advertises H.264 + HEVC + HDR10 only.
    win_in.hw_codecs_mask = kVspCodecBitH264 | kVspCodecBitHevc;
    const auto no_av1 = resolve_host_media_capabilities(win_in);
    CHECK(no_av1.supported_codecs_mask == (kVspCodecBitH264 | kVspCodecBitHevc));
    CHECK(no_av1.hw_codecs_mask == (kVspCodecBitH264 | kVspCodecBitHevc));
    CHECK(no_av1.hdr10_capable);
    CHECK(no_av1.max_bit_depth == 10U);

    // Windows 8-bit GDI capture disables HDR10 even with 10-bit GPU codecs.
    win_in.capture_hdr10_capable = false;
    win_in.capture_max_bit_depth = 8U;
    const auto gdi = resolve_host_media_capabilities(win_in);
    CHECK(!gdi.hdr10_capable);
    CHECK(gdi.max_bit_depth == 8U);
  }

  // 4. Probe caching: repeated resolve() calls reuse cached probe until invalidated.
  {
    HostMediaCapabilityCache cache;
    unsigned probe_calls = 0;
    const auto probe = [&] {
      ++probe_calls;
      return HostVideoEncoder::HardwareSupport {0U, 0U};
    };
    const nlohmann::json cfg = {{"hevc_mode", "3"}, {"av1_mode", "3"}, {"capture", "auto"}};
    const auto c1 = cache.resolve(cfg, true, "libx264", probe);
    const auto c2 = cache.resolve(cfg, true, "libx264", probe);
    CHECK(probe_calls == 1U);
    CHECK(c1.supported_codecs_mask == kVspCodecBitH264 && c2.supported_codecs_mask == kVspCodecBitH264);
    CHECK(c1.hw_codecs_mask == 0U && !c1.hdr10_capable && c1.max_bit_depth == 8U);
    cache.invalidate();
    (void) cache.resolve(cfg, true, "libx264", probe);
    CHECK(probe_calls == 2U);
  }

  std::cout << "Host media capability resolution & caching verified across Linux/macOS/Windows\n";
  return 0;
}
