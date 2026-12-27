/**
 * @file desktop/stage-worker/src/host_capture_preview.cpp
 * @brief 24-bit BMP data-URI preview encoder for `HostScreenCapturer`.
 */
#include "host_screen_capture.h"

#include <algorithm>
#include <cstdint>
#include <string>
#include <utility>
#include <vector>

#if defined(_WIN32)
  #include <windows.h>
#elif defined(__APPLE__)
  #include "host_apple_capture.h"
#elif defined(VIBE_HAS_X11)
  #include <X11/Xlib.h>
#endif

namespace vibe::host_daemon {

  namespace detail {

    void render_synthetic_fallback_bgra(uint32_t tick, CapturedDesktopFrame &out_frame) {
      constexpr uint32_t w = 1280U, h = 720U;
      out_frame.width = w; out_frame.height = h; out_frame.stride_bytes = w * 4U;
      out_frame.is_duplicate_idle = false; out_frame.backend_name = "headless-synthetic";
      out_frame.bgra_pixels.resize(static_cast<std::size_t>(w) * h * 4U);
      for (uint32_t y = 0; y < h; ++y) {
        uint8_t *row = out_frame.bgra_pixels.data() + static_cast<std::size_t>(y) * out_frame.stride_bytes;
        for (uint32_t x = 0; x < w; ++x) {
          row[x * 4U + 0U] = static_cast<uint8_t>((x + tick * 4U) & 0xFFU);
          row[x * 4U + 1U] = static_cast<uint8_t>((y + tick * 2U) & 0xFFU);
          row[x * 4U + 2U] = static_cast<uint8_t>(((x ^ y) + tick) & 0x7FU);
          row[x * 4U + 3U] = 0xFFU;
        }
      }
    }

  }  // namespace detail

  std::pair<uint32_t, uint32_t> HostScreenCapturer::query_primary_screen_extent() {
#if defined(_WIN32)
    const int w = GetSystemMetrics(SM_CXSCREEN);
    const int h = GetSystemMetrics(SM_CYSCREEN);
    if (w > 0 && h > 0) {
      return {static_cast<uint32_t>(w), static_cast<uint32_t>(h)};
    }
#elif defined(__APPLE__)
    return AppleScreenCapture::extent();
#elif defined(VIBE_HAS_X11)
    if (Display *dpy = XOpenDisplay(nullptr); dpy != nullptr) {
      const int scr = DefaultScreen(dpy);
      const uint32_t w = static_cast<uint32_t>(std::max(640, DisplayWidth(dpy, scr)));
      const uint32_t h = static_cast<uint32_t>(std::max(480, DisplayHeight(dpy, scr)));
      XCloseDisplay(dpy);
      return {w, h};
    }
#endif
    return {1920U, 1080U};
  }

  namespace {

    std::string base64_encode(const uint8_t *data, std::size_t len) {
      static constexpr char kTable[] =
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
      std::string out;
      out.reserve(((len + 2U) / 3U) * 4U);
      for (std::size_t i = 0; i < len; i += 3U) {
        const uint32_t b0 = data[i], b1 = (i + 1U < len) ? data[i + 1U] : 0U;
        const uint32_t b2 = (i + 2U < len) ? data[i + 2U] : 0U;
        const uint32_t triple = (b0 << 16U) | (b1 << 8U) | b2;
        out.push_back(kTable[(triple >> 18U) & 0x3FU]);
        out.push_back(kTable[(triple >> 12U) & 0x3FU]);
        out.push_back((i + 1U < len) ? kTable[(triple >> 6U) & 0x3FU] : '=');
        out.push_back((i + 2U < len) ? kTable[triple & 0x3FU] : '=');
      }
      return out;
    }

  }  // namespace

  std::string HostScreenCapturer::encode_preview_bmp_data_uri(
    const CapturedDesktopFrame &frame, uint32_t max_width, uint32_t max_height
  ) {
    if (frame.width == 0U || frame.height == 0U || frame.bgra_pixels.empty()) return {};
    const uint32_t dst_w = std::max(16U, std::min(frame.width, max_width));
    const uint32_t dst_h = std::max(16U, std::min(frame.height, max_height));
    const uint32_t row_padded = ((dst_w * 3U) + 3U) & ~3U;
    const uint32_t pixel_bytes = row_padded * dst_h, total_bytes = 54U + pixel_bytes;
    std::vector<uint8_t> bmp(total_bytes, 0U);
    bmp[0] = 'B'; bmp[1] = 'M';
    auto put_u32 = [&bmp](std::size_t off, uint32_t v) {
      for (std::size_t k = 0; k < 4U; ++k) bmp[off + k] = static_cast<uint8_t>((v >> (k * 8U)) & 0xFFU);
    };
    put_u32(2U, total_bytes); put_u32(10U, 54U); put_u32(14U, 40U);
    put_u32(18U, dst_w); put_u32(22U, dst_h);
    bmp[26] = 1U; bmp[28] = 24U; put_u32(34U, pixel_bytes);
    for (uint32_t y = 0; y < dst_h; ++y) {
      const uint32_t src_y = ((dst_h - 1U - y) * frame.height) / dst_h;
      const uint8_t *src_row = frame.bgra_pixels.data() + static_cast<std::size_t>(src_y) * frame.stride_bytes;
      uint8_t *dst_row = bmp.data() + 54U + static_cast<std::size_t>(y) * row_padded;
      for (uint32_t x = 0; x < dst_w; ++x) {
        const uint32_t src_x = (x * frame.width) / dst_w;
        dst_row[x * 3U + 0U] = src_row[src_x * 4U + 0U];
        dst_row[x * 3U + 1U] = src_row[src_x * 4U + 1U];
        dst_row[x * 3U + 2U] = src_row[src_x * 4U + 2U];
      }
    }
    return "data:image/bmp;base64," + base64_encode(bmp.data(), bmp.size());
  }

}  // namespace vibe::host_daemon
