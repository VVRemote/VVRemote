#include "d3d11_spatial.h"

#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
#include <d3dcompiler.h>

namespace vibe::video {
  bool SpatialTexture::ensure(ID3D11Device *device, unsigned w, unsigned h) {
    if (rtv_ && device_.Get() == device && width_ == w && height_ == h) return true;
    *this = {};
    if (!device || !w || !h) return false;
    D3D11_TEXTURE2D_DESC d {};
    d.Width = width_ = w;
    d.Height = height_ = h;
    d.SampleDesc.Count = d.MipLevels = d.ArraySize = 1;
    d.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
    d.BindFlags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
    device_ = device;
    return SUCCEEDED(device->CreateTexture2D(&d, nullptr, &texture_)) &&
           SUCCEEDED(device->CreateRenderTargetView(texture_.Get(), nullptr, &rtv_));
  }

  bool SpatialFilter::Map::set(ID3D11Device *device, SpatialAxis next) {
    if (srv && spec == next) return true;
    auto data = next.table();
    if (data.empty()) return false;
    D3D11_TEXTURE1D_DESC d {};
    d.Width = UINT(data.size());
    d.MipLevels = d.ArraySize = 1;
    d.Format = DXGI_FORMAT_R32G32B32A32_FLOAT;
    d.Usage = D3D11_USAGE_IMMUTABLE;
    d.BindFlags = D3D11_BIND_SHADER_RESOURCE;
    D3D11_SUBRESOURCE_DATA initial {data.data(), UINT(data.size() * sizeof(SpatialTap)), 0};
    ComPtr<ID3D11Texture1D> tex;
    if (FAILED(device->CreateTexture1D(&d, &initial, &tex)) ||
        FAILED(device->CreateShaderResourceView(tex.Get(), nullptr, srv.ReleaseAndGetAddressOf())))
      return false;
    spec = next;
    return true;
  }

  bool SpatialFilter::init(ID3D11Device *device) {
    *this = {};
    constexpr char program[] = R"(
      Texture2D<float4> src: register(t0);
      Texture1D<float4> xmap: register(t1);
      Texture1D<float4> ymap: register(t2);
      SamplerState lin: register(s0);
      float4 vs(uint id: SV_VertexID): SV_Position {
        return float4(id==2?3:-1,id==1?3:-1,0,1);
      }
      float4 ps(float4 pos: SV_Position): SV_Target {
        float4 x=xmap.Load(int2((int)pos.x,0));
        float4 y=ymap.Load(int2((int)pos.y,0));
        float3 a=src.SampleLevel(lin,float2(x.x,y.x),0).rgb;
        [branch] if (x.z>0 || y.z>0) {
          float3 b=src.SampleLevel(lin,float2(x.y,y.x),0).rgb;
          float3 c=src.SampleLevel(lin,float2(x.x,y.y),0).rgb;
          float3 d=src.SampleLevel(lin,float2(x.y,y.y),0).rgb;
          a=lerp(lerp(a,b,x.z),lerp(c,d,x.z),y.z);
        }
        return float4(a*x.w*y.w,1);
      }
    )";
    const auto compile = [&](const char *name, const char *profile, ID3DBlob **code) {
      return SUCCEEDED(D3DCompile(program, sizeof(program) - 1, nullptr, nullptr, nullptr, name, profile,
                                  D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, code, nullptr));
    };
    ComPtr<ID3DBlob> v, p;
    if (!compile("vs", "vs_5_0", &v) || !compile("ps", "ps_5_0", &p) ||
        FAILED(device->CreateVertexShader(v->GetBufferPointer(), v->GetBufferSize(), nullptr, &vs_)) ||
        FAILED(device->CreatePixelShader(p->GetBufferPointer(), p->GetBufferSize(), nullptr, &ps_)))
      return false;
    D3D11_SAMPLER_DESC sd {};
    sd.Filter = D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT;
    sd.AddressU = sd.AddressV = sd.AddressW = D3D11_TEXTURE_ADDRESS_CLAMP;
    sd.MaxLOD = D3D11_FLOAT32_MAX;
    sd.MaxAnisotropy = 1;
    sd.ComparisonFunc = D3D11_COMPARISON_NEVER;
    if (FAILED(device->CreateSamplerState(&sd, &sampler_))) return false;
    device_ = device;
    device_->GetImmediateContext(&context_);
    return true;
  }

  bool SpatialFilter::draw(ID3D11Texture2D *source, ID3D11RenderTargetView *target, SpatialAxis x,
                           SpatialAxis y) {
    if (!source || !target || !x.valid() || !y.valid() || x.reverse != y.reverse) return false;
    if (input_.Get() != source) {
      ComPtr<ID3D11Device> dev;
      source->GetDevice(&dev);
      if ((dev.Get() != device_.Get() && !init(dev.Get())) ||
          FAILED(dev->CreateShaderResourceView(source, nullptr, source_.ReleaseAndGetAddressOf()))) {
        input_.Reset();
        return false;
      }
      input_ = source;
    }
    if (!x_.set(device_.Get(), x) || !y_.set(device_.Get(), y)) return false;
    const D3D11_VIEWPORT viewport {0, 0, float(x.size()), float(y.size()), 0, 1};
    context_->RSSetState(nullptr);
    context_->RSSetViewports(1, &viewport);
    context_->OMSetBlendState(nullptr, nullptr, 0xffffffff);
    context_->OMSetRenderTargets(1, &target, nullptr);
    context_->IASetInputLayout(nullptr);
    context_->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    context_->VSSetShader(vs_.Get(), nullptr, 0);
    context_->PSSetShader(ps_.Get(), nullptr, 0);
    context_->PSSetSamplers(0, 1, sampler_.GetAddressOf());
    ID3D11ShaderResourceView *srvs[] = {source_.Get(), x_.srv.Get(), y_.srv.Get()};
    context_->PSSetShaderResources(0, 3, srvs);
    context_->Draw(3, 0);
    ID3D11ShaderResourceView *none[3] {};
    context_->PSSetShaderResources(0, 3, none);
    context_->OMSetRenderTargets(0, nullptr, nullptr);
    return true;
  }
} // namespace vibe::video
#endif
