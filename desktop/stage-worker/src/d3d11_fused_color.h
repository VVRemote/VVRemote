#pragma once

#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
#include "host_session_display.h"
#include "d3d11_spatial.h"
#include <d3d11.h>
#include <wrl/client.h>

namespace vibe::host_daemon {
  // Single pass from scRGB or BGRA8 to an NV12 encoder surface. A missing
  // capability falls back to the normal video processor for the whole stream.
  class FusedColor {
    template <typename T> using ComPtr = Microsoft::WRL::ComPtr<T>;
    struct Views {
      ComPtr<ID3D11Texture2D> target;
      ComPtr<ID3D11UnorderedAccessView> y, uv;
    };
    ComPtr<ID3D11Device> device_;
    ComPtr<ID3D11DeviceContext> context_;
    ComPtr<ID3D11ComputeShader> shader_;
    ComPtr<ID3D11SamplerState> sampler_;
    video::SpatialFilter::Map x_, y_;
    bool spatial_ = false;
    bool hdr10_ = false;
    ComPtr<ID3D11Buffer> constants_;
    ComPtr<ID3D11ShaderResourceView> source_;
    ComPtr<ID3D11Texture2D> input_;
    std::array<Views, 4> outputs_;
    StreamViewport viewport_ {};
    float white_ = 0;
    unsigned next_ = 0;
    bool disabled_ = false;
    bool writing_snapshot_ = false;
    ComPtr<ID3D11Texture2D> cache_;
    ComPtr<ID3D11UnorderedAccessView> cache_view_;

    bool bind_target(ID3D11Texture2D *dst, Views &view);
    bool probe();

  public:
    bool open(ID3D11Device *device, bool spatial = false, bool hdr10 = false);
    bool convert(ID3D11Texture2D *src, ID3D11Texture2D *dst, const StreamViewport &area, float white,
                 ID3D11Texture2D *snapshot = nullptr);
    [[nodiscard]] bool available() const noexcept { return shader_ && !disabled_; }
    [[nodiscard]] bool hdr10() const noexcept { return hdr10_; }
  };
} // namespace vibe::host_daemon
#endif
