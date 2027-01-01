/**
 * @file desktop/stage-worker/src/host_screen_capture.h
 * @brief Cross-platform desktop screen capturer for `vv-host-daemon`:
 *        - Windows: DXGI Desktop Duplication (`IDXGIOutput1::DuplicateOutput`) with seamless GDI `BitBlt`
 *          fallback for RDP / headless / hybrid-GPU transitions;
 *        - Linux: XRandR output, XDamage and local shared-memory readback with a bounded polling fallback;
 *        - macOS: ScreenCaptureKit with retained VideoToolbox surfaces;
 *        - Live downscaled 24-bit BMP `data:image/bmp;base64,...` preview encoder for Screen Wall inspection.
 */
#pragma once

#include <cstdint>
#include <functional>
#include <memory>
#include <span>
#include <string>
#include <vector>
#include "host_session_display.h"
#include "desktop_moves.h"
#include "capture_policy.h"

#if defined(_WIN32)
struct ID3D11Texture2D;
#endif

namespace vibe::host_daemon {

  struct CapturedDesktopFrame {
    uint32_t width = 0;
    uint32_t height = 0;
    uint32_t stride_bytes = 0;
    uint32_t capture_dur_us = 0;
    DamageTiming damage_time {};
    bool is_duplicate_idle = false;
    bool stretch_to_fit = false;
    bool source_changed = false;
    bool system_desktop = false;
    uint32_t experiments_used = 0;
    uint32_t experiments = 0;
    float sdr_white = 1.0f;
    bool hdr10 = false;
    uint64_t avoided_copy_bytes = 0;
    bool repeated_redraw = false;
    bool reduced_full_damage = false;
    DirtyRegions regions;
    DesktopMoves moves;
    // Updated pixel coverage, in thousandths. Zero denotes a reusable frame.
    uint32_t changed_permille = 1000;
    DesktopRect changed_bounds {};
    std::string backend_name;
    std::vector<uint8_t> bgra_pixels;
#if defined(_WIN32)
    // Borrowed from the capturer until its next call. CPU storage is unused
    // while this is non-null. No DXGI acquisition is held across calls.
    // BGRA8, or scRGB FP16 while the fused SDR conversion is requested.
    ID3D11Texture2D *gpu_bgra = nullptr;
    uint64_t prepared_input = 0;
    std::span<const uint8_t> gdi_bgra;
#elif defined(__APPLE__)
    // An owned CVPixelBufferRef, in 420v format at the negotiated size.
    std::shared_ptr<void> apple_pixel;
#endif
    [[nodiscard]] std::span<const uint8_t> pixels() const noexcept {
#if defined(_WIN32)
      if (!gdi_bgra.empty()) return gdi_bgra;
#endif
      return bgra_pixels;
    }
  };

  class HostScreenCapturer {
  public:
    HostScreenCapturer();
    ~HostScreenCapturer();

    HostScreenCapturer(const HostScreenCapturer &) = delete;
    HostScreenCapturer &operator=(const HostScreenCapturer &) = delete;

    bool capture_next_frame(uint32_t display_index, CapturedDesktopFrame &out_frame);
#if defined(__APPLE__)
    [[nodiscard]] bool capture_stopped_by_user() const noexcept;
#endif
#if defined(__APPLE__) || defined(VIBE_HAS_X11)
    static bool self_test_frame(CapturedDesktopFrame &out);
#endif
#if defined(VIBE_HAS_X11)
    void set_output_name(const std::string &output);
#endif
    // Rebind even when a resized virtual target keeps its device name.
    // Invalidates borrowed textures and CPU spans from the previous output.
    void set_stream_output(const HostSessionDisplay &display);
    [[nodiscard]] StreamViewport active_capture_viewport() const noexcept;
    // Borrowed frame-arrival event for FramePacer, null for polling backends.
    [[nodiscard]] void *frame_ready_event() const noexcept;

    bool capture_stream_frame(uint32_t display_index, CapturedDesktopFrame &out_frame,
                              StreamCaptureOptions options);
    void committed() noexcept;
    void prepare_idle_scroll();
    [[nodiscard]] bool owns_input(const CapturedDesktopFrame &frame) const noexcept;
    [[nodiscard]] bool same_as_submitted(const CapturedDesktopFrame &frame);
    [[nodiscard]] bool can_publish(const CapturedDesktopFrame &frame, bool allow_system) const;

    [[nodiscard]] std::string active_backend_name() const;
#if defined(_WIN32)
    // Runs on the media thread before the old source is torn down.
    std::function<void()> on_desktop_change;
    [[nodiscard]] bool waiting_for_desktop() const noexcept;
    [[nodiscard]] uint64_t capture_adapter() const noexcept;
#endif
    [[nodiscard]] static std::pair<uint32_t, uint32_t> query_primary_screen_extent();

    /// Encodes a downscaled 24-bit BMP `data:image/bmp;base64,...` URI from a captured BGRA8 frame.
    [[nodiscard]] static std::string encode_preview_bmp_data_uri(
      const CapturedDesktopFrame &frame,
      uint32_t max_width = 320,
      uint32_t max_height = 180
    );

  private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
  };

}  // namespace vibe::host_daemon
