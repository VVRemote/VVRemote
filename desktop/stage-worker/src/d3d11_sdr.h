#pragma once
#if defined(_WIN32)
#include "desktop_rect.h"
#include <d3d11.h>
#include <wrl/client.h>

namespace vibe::host_daemon {
  struct MonitorColor {
    bool hdr = false;
    float sdr_white = 1.f; // Windows scRGB units: 1.0 = 80 nits
  };
  MonitorColor monitor_color(HMONITOR monitor);

  // Convert linear scRGB capture surfaces to the host's 8-bit SDR contract.
  class ScRgbToSdr {
    template<class T> using ComPtr = Microsoft::WRL::ComPtr<T>;
    ComPtr<ID3D11Texture2D> output_;
    ComPtr<ID3D11RenderTargetView> rtv_;
    ComPtr<ID3D11VertexShader> vertex_;
    ComPtr<ID3D11PixelShader> pixel_;
    ComPtr<ID3D11Buffer> constants_;
    bool init(ID3D11Device *device, unsigned width, unsigned height, float white);
  public:
    ID3D11Texture2D *convert(ID3D11Device *device, ID3D11DeviceContext *context,
                            ID3D11Texture2D *frame, float white, DesktopRect rect, bool roi_only = false);
  };
}
#endif
