#pragma once
#if defined(_WIN32)
#include "desktop_moves.h"
#include <d3d11.h>
#include <wrl/client.h>

namespace vibe::host_daemon {
  // Optional fallback for virtual outputs/WGC without DXGI move rectangles.
  // A sample only nominates a displacement. The second kernel must prove
  // every RGB texel in the reused part before we publish a move.
  class D3D11Scroll {
    template<class T> using ComPtr = Microsoft::WRL::ComPtr<T>;
    ComPtr<ID3D11ComputeShader> search_, verify_;
    ComPtr<ID3D11Buffer> box_, result_, readback_;
    ComPtr<ID3D11UnorderedAccessView> view_;
    bool disabled_ = false;
    unsigned cooldown_ = 0;

    bool init(ID3D11Device *device);
    unsigned dispatch(ID3D11DeviceContext *ctx, ID3D11ShaderResourceView *now,
                      ID3D11ShaderResourceView *last, DesktopRect r);
  public:
    void prepare(ID3D11Device *device, ID3D11DeviceContext *ctx, ID3D11Texture2D *snapshot);
    [[nodiscard]] bool ready() const noexcept { return !disabled_ && search_ && verify_; }
    bool cooling() const noexcept { return cooldown_ != 0; }
    void skip_cooldown() noexcept { if (cooldown_) --cooldown_; }
    bool find(ID3D11Device *device, ID3D11DeviceContext *context, ID3D11ShaderResourceView *now,
              ID3D11ShaderResourceView *last, DesktopRect rect, DesktopMoves &out);
  };
}
#endif
