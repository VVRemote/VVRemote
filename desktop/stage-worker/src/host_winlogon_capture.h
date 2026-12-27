/**
 * @file desktop/stage-worker/src/host_winlogon_capture.h
 * @brief Zero-copy `DXGI_SHARED_RESOURCE_READ` VRAM capture bridge for Windows `winsta0\Winlogon`
 *        (UAC Secure Desktop & Lock Screen) in `HostScreenCapturer`.
 */
#pragma once

#include "host_screen_capture.h"
#include "host_session_display.h"

#if defined(_WIN32)
  #ifndef WIN32_LEAN_AND_MEAN
    #define WIN32_LEAN_AND_MEAN
  #endif
  #ifndef NOMINMAX
    #define NOMINMAX
  #endif
  #include <cstdint>
  #include <d3d11.h>
  #include <dxgi1_2.h>
  #include <functional>
  #include <string>
  #include <windows.h>
  #include <wrl/client.h>

namespace vibe::host_daemon {

  class WinlogonSharedCapturer {
  public:
    using ConsumeTextureFn = std::function<bool(
      ID3D11Texture2D *texture,
      const D3D11_TEXTURE2D_DESC &desc,
      const StreamViewport &capture_viewport,
      bool pointer_only
    )>;

    [[nodiscard]] static bool is_secure_desktop_via_broker() noexcept;
    [[nodiscard]] static bool is_broker_desktop_available() noexcept;

    void reset() noexcept;

    [[nodiscard]] const StreamViewport &viewport() const noexcept {
      return active_viewport_;
    }

    [[nodiscard]] bool has_viewport() const noexcept {
      return active_viewport_.width > 0 && active_viewport_.height > 0;
    }

    bool capture(
      const std::wstring &preferred_device_name,
      uint32_t display_index,
      const StreamViewport &fallback_viewport,
      bool composite_cursor,
      Microsoft::WRL::ComPtr<ID3D11Device> &d3d_dev,
      Microsoft::WRL::ComPtr<ID3D11DeviceContext> &d3d_ctx,
      CapturedDesktopFrame &out_frame,
      const ConsumeTextureFn &consume_fn
    ) noexcept;

  private:
    bool ensure_target_and_device(
      const std::wstring &preferred_device_name,
      uint32_t display_index,
      const StreamViewport &fallback_viewport,
      Microsoft::WRL::ComPtr<ID3D11Device> &d3d_dev,
      Microsoft::WRL::ComPtr<ID3D11DeviceContext> &d3d_ctx
    ) noexcept;

    bool target_resolved_ = false;
    bool cross_session_auto_target_ = false;
    int8_t last_session_wts_active_ = -1;
    LUID target_luid_ {};
    LUID d3d_adapter_luid_ {};
    LUID broker_preferred_luid_ {};
    uint32_t target_output_idx_ = 0;
    StreamViewport active_viewport_ {};
    uint64_t last_frame_id_ = 0;
    bool last_has_cursor_ = false;
    LONG last_cursor_x_ = 0;
    LONG last_cursor_y_ = 0;
  };

}  // namespace vibe::host_daemon
#endif
