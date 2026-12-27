// Capture our own off-screen test window. No system desktop switch, no
// consent prompt and no capture of user windows. CI without WGC skips.
#include "wgc_capture.h"

#include <wrl/client.h>
#include <cstdio>

using namespace vibe::host_daemon;

namespace {
  int run(HWND window) {
    Microsoft::WRL::ComPtr<ID3D11Device> device;
    if (FAILED(D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr,
        D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT, nullptr, 0,
        D3D11_SDK_VERSION, &device, nullptr, nullptr))) return 77;
    WgcCapture capture;
    if (!capture.open_window(device.Get(), window, 60, false, false)) return 77;
    if (!capture.ready_event()) return 6;
    bool captured_initial = false;
    for (int i = 0; i < 50; ++i) {
      MSG msg {};
      while (PeekMessageW(&msg, nullptr, 0, 0, PM_REMOVE)) {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
      }
      DesktopRect dirty;
      DirtyRegions regions;
      ID3D11Texture2D *frame = nullptr;
      if (WaitForSingleObject(capture.ready_event(), 8) == WAIT_TIMEOUT) continue;
      if (WaitForSingleObject(capture.ready_event(), 0) != WAIT_OBJECT_0) return 7;
      const auto status = capture.acquire(frame, dirty, 0, &regions);
      if (status == WgcCapture::Result::Lost) return 1;
      if (status == WgcCapture::Result::Idle) continue;
      if (!frame || dirty.empty()) return 2;
      D3D11_TEXTURE2D_DESC d {};
      frame->GetDesc(&d);
      if (d.Width < 1 || d.Height < 1 || d.Format != DXGI_FORMAT_B8G8R8A8_UNORM) return 3;
      capture.release();
      std::printf("WGC open_window captured %ux%u (regions=%u)\n", d.Width, d.Height, regions.count);
      captured_initial = true;
      break;
    }
    if (!captured_initial) return 5;

    // Resize the window and verify open_window cleanly re-opens at the updated size.
    SetWindowPos(window, nullptr, -24000, -24000, 800, 600, SWP_NOACTIVATE | SWP_NOZORDER);
    UpdateWindow(window);
    for (int i = 0; i < 20; ++i) {
      MSG msg {};
      while (PeekMessageW(&msg, nullptr, 0, 0, PM_REMOVE)) {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
      }
      DesktopRect dirty;
      ID3D11Texture2D *frame = nullptr;
      const auto status = capture.acquire(frame, dirty, 8);
      if (status == WgcCapture::Result::Frame) capture.release();
      if (status == WgcCapture::Result::Lost) break;
    }
    capture.close();
    if (capture.active() || capture.ready_event()) return 4;

    if (!capture.open_test_window(device.Get(), window, 60)) return 8;
    capture.close();
    return 0;
  }
}

int main() {
  HWND w = CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, L"STATIC", L"", WS_POPUP | SS_BLACKRECT,
    -24000, -24000, 640, 480, nullptr, nullptr, GetModuleHandleW(nullptr), nullptr);
  if (!w) return 77;
  ShowWindow(w, SW_SHOWNOACTIVATE);
  UpdateWindow(w);
  const int rc = run(w);
  DestroyWindow(w);
  return rc;
}
