#pragma once

#if defined(_WIN32)
#include <d3d11.h>
#include <memory>
#include "desktop_rect.h"

namespace vibe::host_daemon {

  // Optional WinRT monitor source. No D3D context work in the callback.
  class WgcCapture {
    struct Impl;
    std::unique_ptr<Impl> impl_;
  public:
    WgcCapture();
    ~WgcCapture();
    WgcCapture(const WgcCapture &) = delete;
    WgcCapture &operator=(const WgcCapture &) = delete;
    enum class Result { Frame, Idle, Lost };

    bool open(ID3D11Device *device, HMONITOR monitor, unsigned fps, bool hdr = false, bool cursor = false);
    bool open_window(ID3D11Device *device, HWND window, unsigned fps, bool hdr = false, bool cursor = false);
    bool open_test_window(ID3D11Device *device, HWND window, unsigned fps);
    [[nodiscard]] bool active() const noexcept;
    // Borrowed, manual-reset event. Only acquire() consumes the notification.
    [[nodiscard]] HANDLE ready_event() const noexcept;
    void close() noexcept;
    // Texture borrowed until release(). Always consume the newest frame.
    Result acquire(ID3D11Texture2D *&texture, DesktopRect &damage, unsigned wait_ms, DirtyRegions *regions = nullptr);
    void release() noexcept;
  };

}  // namespace vibe::host_daemon
#endif
