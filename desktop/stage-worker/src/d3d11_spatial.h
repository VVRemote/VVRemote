#pragma once

#include "fixed_center.h"
#include "d3d11_video.h"

#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
namespace vibe::video {
  // Both directions share the same sampling kernel. The presenter builds an
  // inverse table for the actual window, so letterboxing retains input geometry.
  class SpatialFilter {
    template <class T> using ComPtr = Microsoft::WRL::ComPtr<T>;
    ComPtr<ID3D11Device> device_;
    ComPtr<ID3D11DeviceContext> context_;
    ComPtr<ID3D11VertexShader> vs_;
    ComPtr<ID3D11PixelShader> ps_;
    ComPtr<ID3D11SamplerState> sampler_;
    ComPtr<ID3D11Texture2D> input_;
    ComPtr<ID3D11ShaderResourceView> source_;

  public:
    struct Map {
      SpatialAxis spec {};
      ComPtr<ID3D11ShaderResourceView> srv;
      bool set(ID3D11Device *device, SpatialAxis next);
    };

  private:
    Map x_, y_;
    bool init(ID3D11Device *device);

  public:
    bool draw(ID3D11Texture2D *source, ID3D11RenderTargetView *target, SpatialAxis x, SpatialAxis y);
  };

  class SpatialTexture {
    Microsoft::WRL::ComPtr<ID3D11Device> device_;
    Microsoft::WRL::ComPtr<ID3D11Texture2D> texture_;
    Microsoft::WRL::ComPtr<ID3D11RenderTargetView> rtv_;
    unsigned width_ = 0, height_ = 0;

  public:
    bool ensure(ID3D11Device *device, unsigned width, unsigned height);
    ID3D11Texture2D *get() const noexcept { return texture_.Get(); }
    ID3D11RenderTargetView *target() const noexcept { return rtv_.Get(); }
  };
} // namespace vibe::video
#endif
