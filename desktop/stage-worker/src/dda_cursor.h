#pragma once
#if defined(_WIN32)
#include "desktop_rect.h"
#include <d3d11.h>
#include <wrl/client.h>

namespace vibe::host_daemon {
  // Composite a separate desktop-duplication pointer on the capture device.
  // Keep the duplication texture read-only. Refresh the old and new sprite
  // rectangles even when Windows only reports a pointer event.
  class DdaCursor {
    template<class T> using Ptr = Microsoft::WRL::ComPtr<T>;
    Ptr<ID3D11VertexShader> vs_;
    Ptr<ID3D11PixelShader> ps_;
    Ptr<ID3D11Texture2D> frame_;
    Ptr<ID3D11RenderTargetView> target_;
    Ptr<ID3D11ShaderResourceView> image_;
    Ptr<ID3D11BlendState> blend_;
    HCURSOR shape_ = nullptr;
    unsigned dpi_ = 0;
    ULONGLONG next_check_ = 0;
    DXGI_FORMAT format_ = DXGI_FORMAT_UNKNOWN;
    int hot_x_ = 0, hot_y_ = 0, w_ = 0, h_ = 0;
    DesktopRect last_ {};
    bool initializing_ = true;
    bool prepare(ID3D11Device *device, D3D11_TEXTURE2D_DESC desc);
    bool update(ID3D11Device *device, HCURSOR cursor);
  public:
    ID3D11Texture2D *composite(ID3D11Device *device, ID3D11DeviceContext *ctx,
        ID3D11Texture2D *source, D3D11_TEXTURE2D_DESC desc, int origin_x, int origin_y,
        DesktopRect &bounds, DirtyRegions &regions, bool pointer_only);
  };
}
#endif
