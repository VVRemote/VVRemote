#pragma once

#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <functional>
#include <memory>
#include <string>
#include <vector>
#include "host_display_scale.h"
#include "virtual_mode_stability.h"
#if defined(_WIN32)
#include "virtual_display_guard.h"
#endif

namespace vibe::host_daemon {
  enum class DisplayMode : int { Mirror = 0, Extend = 1, Exclusive = 2, ResizePhysical = 3 };

  constexpr bool needs_virtual_output(DisplayMode mode) noexcept {
    return mode == DisplayMode::Extend || mode == DisplayMode::Exclusive;
  }

  constexpr DisplayMode choose_display_mode(DisplayMode requested, int physical_w, int physical_h,
                                            int stream_w, int stream_h, bool force_virtual = false) noexcept {
    if (force_virtual) return DisplayMode::Exclusive;
    if (needs_virtual_output(requested)) return requested;
    if (physical_w == stream_w && physical_h == stream_h) return DisplayMode::Mirror;
    if (requested == DisplayMode::ResizePhysical) return requested;
    return DisplayMode::Mirror;
  }

  constexpr uint32_t limit_virtual_display_millihertz(uint32_t fps, uint32_t height,
                                                      uint32_t windows_build) noexcept {
    const uint64_t requested = static_cast<uint64_t>(fps) * 1000ULL;
    if (windows_build >= 26100U) {
      return static_cast<uint32_t>(std::min<uint64_t>(requested, UINT32_MAX));
    }
    const uint64_t cap = 1'000'000'000ULL / static_cast<uint64_t>(height > 0U ? height : 1U);
    return static_cast<uint32_t>(std::min<uint64_t>(requested, cap));
  }

  constexpr std::array<char, 14> format_virtual_display_serial(
    const std::array<uint8_t, 16> *preferred_guid
  ) noexcept {
    if (preferred_guid == nullptr) {
      return {'V', 'i', 'b', 'e', 'S', 't', 'r', 'e', 'a', 'm', '\0', '\0', '\0', '\0'};
    }
    constexpr char hex[] = "0123456789ABCDEF";
    std::array<char, 14> out {};
    out[0] = 'V';
    out[1] = 'D';
    for (std::size_t i = 0; i < 5U; ++i) {
      const uint8_t b = (*preferred_guid)[i];
      out[2U + i * 2U] = hex[(b >> 4U) & 0x0FU];
      out[3U + i * 2U] = hex[b & 0x0FU];
    }
    return out;
  }

  [[nodiscard]] constexpr bool virtual_display_guid_matches(
    const std::array<uint8_t, 16> &active_guid,
    const std::array<uint8_t, 16> *preferred_guid
  ) noexcept {
    return preferred_guid == nullptr || active_guid == *preferred_guid;
  }

  constexpr uint32_t select_best_virtual_mode_frequency(
    uint32_t target_hz, const uint32_t *candidates, std::size_t count
  ) noexcept {
    uint32_t best = 0U;
    uint32_t best_diff = UINT32_MAX;
    for (std::size_t i = 0; i < count; ++i) {
      const uint32_t hz = candidates[i];
      if (hz == 0U) continue;
      const uint32_t diff = hz >= target_hz ? (hz - target_hz) : (target_hz - hz);
      if (diff < best_diff || (diff == best_diff && hz > best && hz <= target_hz + 1U)) {
        best = hz;
        best_diff = diff;
      }
    }
    return best != 0U ? best : target_hz;
  }

  // Source is the desktop rectangle in physical pixels. The content rectangle
  // is its projection inside the encoded image, shared by capture and input.
  struct StreamViewport {
    int x = 0, y = 0, width = 0, height = 0;
    int out_w = 0, out_h = 0;
    int left = 0, top = 0, content_w = 0, content_h = 0;

    void fit(int w, int h, bool stretch = false) noexcept {
      out_w = w;
      out_h = h;
      if (stretch) {
        left = top = 0;
        content_w = w;
        content_h = h;
        return;
      }
      const double scale = std::min(double(w) / width, double(h) / height);
      // NV12 / YUV420 require even plane offsets on both conversion paths.
      content_w = std::max(2, int(std::lround(width * scale)) & ~1);
      content_h = std::max(2, int(std::lround(height * scale)) & ~1);
      left = ((w - content_w) / 2) & ~1;
      top = ((h - content_h) / 2) & ~1;
    }
    bool needs_bars() const { return content_w != out_w || content_h != out_h; }
    int pixel_x(float u) const {
      return x + int(std::lround(std::clamp((u * out_w - left) / content_w, 0.f, 1.f) * (width - 1)));
    }
    int pixel_y(float v) const {
      return y + int(std::lround(std::clamp((v * out_h - top) / content_h, 0.f, 1.f) * (height - 1)));
    }
    bool operator==(const StreamViewport &) const = default;
    constexpr bool needs_source_rebind(const StreamViewport &live, bool isolated) const noexcept {
      if (live.width <= 0 || live.height <= 0 || isolated != (!live.x && !live.y)) return false;
      return x != live.x || y != live.y || width != live.width || height != live.height;
    }
  };

  class HostSessionDisplay {
  public:
    HostSessionDisplay();
    ~HostSessionDisplay();
    static std::array<uint32_t, 3> physical_mode(const std::string &name = {});
    static StreamViewport output_viewport(const std::string &name);
    static std::vector<std::string> output_names();
#if !defined(_WIN32)
    void set_output_name(const std::string &name);
    const std::string &output_name() const { return resolved_output_; }
    bool resize_physical(uint32_t w, uint32_t h, uint32_t fps);
#endif
    bool configure(DisplayMode requested, uint32_t width, uint32_t height, uint32_t fps, bool stretch = false,
                   const std::function<bool()> &still_active = {}, bool force_virtual = false,
                   const std::array<uint8_t, 16> *preferred_guid = nullptr);
    bool keep_alive() noexcept;
    void revalidate_after_resume() noexcept;
    void release() noexcept;
    const StreamViewport &viewport() const { return area_; }
    const std::wstring &device() const { return device_; }
    bool is_virtual() const;
    bool is_exclusive() const;
    bool capture_ready() const;
    bool virtual_failed() const noexcept { return virtual_failed_; }
#if defined(_WIN32)
    void set_render_adapter(uint64_t id) noexcept { render_adapter_ = id; }
    uint64_t selected_adapter() const noexcept;
    unsigned render_request_status() const noexcept;
    static bool waiting_for_desktop() noexcept;
    uint64_t driver_failures() const noexcept;
    const ModeRecoveryStats &mode_recovery() const noexcept;
    uint32_t recreates() const noexcept { return recreates_; }
#endif
#if defined(__APPLE__)
    uint32_t mac_display_id() const noexcept { return mac_display_id_; }
#endif
    bool display_scale(int percent, uint32_t output, DisplayScaleSnapshot &state) noexcept {
      state = {};
      if (!scale_ || !scale_->request(percent, output, state)) return false;
#if !defined(_WIN32)
      if (percent) display_refresh_at_ = {};
#endif
      return true;
    }

  private:
    struct Driver;
    struct PhysicalOverride;
    std::unique_ptr<PhysicalOverride> physical_;
    std::unique_ptr<Driver> driver_;
    StreamViewport area_;
    std::wstring device_;
    uint32_t requested_w_ = 0, requested_h_ = 0, requested_fps_ = 0;
    DisplayMode requested_mode_ = DisplayMode::Mirror;
    bool stretch_ = false;
    bool force_virtual_ = false;
    bool virtual_failed_ = false;
#if defined(_WIN32)
    std::chrono::steady_clock::time_point retry_virtual_after_ {};
    VirtualDisplayRecovery recovery_;
    uint64_t render_adapter_ = 0;
    uint64_t previous_failures_ = 0;
    uint32_t recreates_ = 0;
    bool mode_pending_ = false;
    bool resize_pending_ = false;
#else
    std::chrono::steady_clock::time_point display_refresh_at_ {};
    std::string selected_output_, resolved_output_;
    uint32_t output_id_ = 0;
#if defined(__APPLE__)
    uint32_t mac_display_id_ = 0;
#endif
#endif
    // Must be restored before removing a virtual target or resetting its mode.
    std::unique_ptr<HostDisplayScale> scale_;
  };
}
