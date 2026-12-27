#include "dda_cursor.h"
#if defined(_WIN32)
  #include "host_cursor_bitmap.h"
  #include "host_win_session.h"
  #include "src/platform/windows/winlogon_broker_client.h"

  #include <d3dcompiler.h>

namespace vibe::host_daemon {
  bool DdaCursor::prepare(ID3D11Device *device, D3D11_TEXTURE2D_DESC desc) {
    if (target_ && format_ == desc.Format) {
      return true;
    }
    *this = {};
    static constexpr char source[] = R"(
      struct V { float4 pos : SV_Position; float2 uv : TEXCOORD; };
      V vert(uint id:SV_VertexID) {
        V o;
        o.uv = float2((id << 1) & 2, id & 2);
        o.pos = float4(o.uv.x*2-1, 1-o.uv.y*2, 0, 1);
        return o;
      }
      Texture2D<float4> image : register(t0);
      float4 pixel(V p) : SV_Target {
        uint w,h;
        image.GetDimensions(w,h);
        return image.Load(int3(uint2(p.uv*float2(w,h)),0));
      })";
    Ptr<ID3DBlob> v, p;
    if (FAILED(D3DCompile(source, sizeof(source) - 1, nullptr, nullptr, nullptr, "vert", "vs_4_0", 0, 0, &v, nullptr)) ||
        FAILED(D3DCompile(source, sizeof(source) - 1, nullptr, nullptr, nullptr, "pixel", "ps_4_0", 0, 0, &p, nullptr)) ||
        FAILED(device->CreateVertexShader(v->GetBufferPointer(), v->GetBufferSize(), nullptr, &vs_)) ||
        FAILED(device->CreatePixelShader(p->GetBufferPointer(), p->GetBufferSize(), nullptr, &ps_))) {
      return false;
    }
    D3D11_BLEND_DESC blend {};
    auto &rt = blend.RenderTarget[0];
    rt.BlendEnable = TRUE;
    rt.SrcBlend = D3D11_BLEND_SRC_ALPHA;
    rt.DestBlend = D3D11_BLEND_INV_SRC_ALPHA;
    rt.BlendOp = D3D11_BLEND_OP_ADD;
    rt.SrcBlendAlpha = D3D11_BLEND_ONE;
    rt.DestBlendAlpha = D3D11_BLEND_ZERO;
    rt.BlendOpAlpha = D3D11_BLEND_OP_ADD;
    rt.RenderTargetWriteMask = D3D11_COLOR_WRITE_ENABLE_ALL;
    if (FAILED(device->CreateBlendState(&blend, &blend_))) {
      return false;
    }
    desc.MiscFlags = desc.CPUAccessFlags = 0;
    desc.BindFlags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
    desc.Usage = D3D11_USAGE_DEFAULT;
    if (FAILED(device->CreateTexture2D(&desc, nullptr, &frame_)) ||
        FAILED(device->CreateRenderTargetView(frame_.Get(), nullptr, &target_))) {
      return false;
    }
    format_ = desc.Format;
    return true;
  }

  bool DdaCursor::update(ID3D11Device *device, HCURSOR cursor) {
    if (shape_ == cursor && image_) {
      return true;
    }
    std::vector<uint8_t> pixels;
    std::array<int32_t, 11> meta {};
    if (!custom_cursor(cursor, meta, pixels, dpi_)) {
      return false;
    }
    D3D11_TEXTURE2D_DESC d {};
    d.Width = meta[5];
    d.Height = meta[6];
    d.MipLevels = d.ArraySize = d.SampleDesc.Count = 1;
    d.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    d.BindFlags = D3D11_BIND_SHADER_RESOURCE;
    d.Usage = D3D11_USAGE_IMMUTABLE;
    D3D11_SUBRESOURCE_DATA data {pixels.data(), d.Width * 4U, 0};
    Ptr<ID3D11Texture2D> texture;
    if (FAILED(device->CreateTexture2D(&d, &data, &texture)) ||
        FAILED(device->CreateShaderResourceView(texture.Get(), nullptr, image_.ReleaseAndGetAddressOf()))) {
      return false;
    }
    hot_x_ = meta[3];
    hot_y_ = meta[4];
    w_ = meta[5];
    h_ = meta[6];
    shape_ = cursor;
    return true;
  }

  ID3D11Texture2D *DdaCursor::composite(ID3D11Device *device, ID3D11DeviceContext *ctx, ID3D11Texture2D *source, D3D11_TEXTURE2D_DESC desc, int origin_x, int origin_y, DesktopRect &bounds, DirtyRegions &regions, bool pointer_only) {
    CURSORINFO c {};
    c.cbSize = sizeof(c);
    bool show = win_session::is_current_session_wts_active() &&
                GetCursorInfo(&c) && c.flags == CURSOR_SHOWING && c.hCursor;
    if (!show) {
      POINT wl_pt {};
      if (platf::winlogon_broker::WinlogonBrokerClient::instance().latest_winlogon_cursor_pos(wl_pt)) {
        c.ptScreenPos = wl_pt;
        c.hCursor = LoadCursorW(nullptr, MAKEINTRESOURCEW(32512));
        show = c.hCursor != nullptr;
      }
    }
    const int x = c.ptScreenPos.x - origin_x, y = c.ptScreenPos.y - origin_y;
    show = show && x >= 0 && y >= 0 && x < int(desc.Width) && y < int(desc.Height);
    if (pointer_only) {
      bounds = {};
      regions.clear();
    }
    if (!last_.empty()) {
      bounds.include(last_);
      regions.add(last_);
    }
    if (!show) {
      last_ = {};
      initializing_ = true;
      return source;
    }
    if (!prepare(device, desc)) {
      return nullptr;
    }
    if (auto now = GetTickCount64(); now >= next_check_) {
      auto dpi = cursor_dpi(c.ptScreenPos);
      if (dpi != dpi_) {
        shape_ = nullptr;
      }
      dpi_ = dpi;
      next_check_ = now + 400;
    }
    if (!update(device, c.hCursor) && !update(device, LoadCursorW(nullptr, MAKEINTRESOURCEW(32512)))) {
      return nullptr;
    }
    const int left = x - hot_x_, top = y - hot_y_;
    last_ = {uint32_t(std::max(0, left)), uint32_t(std::max(0, top)), std::min(desc.Width, uint32_t(left + w_)), std::min(desc.Height, uint32_t(top + h_))};
    bounds.include(last_);
    regions.add(last_);
    if (initializing_ || bounds.empty() || bounds.right > desc.Width || bounds.bottom > desc.Height ||
        bounds.area() > uint64_t(desc.Width) * desc.Height / 2) {
      ctx->CopyResource(frame_.Get(), source);
      initializing_ = false;
    } else {
      auto copy = [&](DesktopRect r) {
        const D3D11_BOX b {r.left, r.top, 0, r.right, r.bottom, 1};
        ctx->CopySubresourceRegion(frame_.Get(), 0, r.left, r.top, 0, source, 0, &b);
      };
      if (pointer_only) {
        for (uint32_t i = 0; i < regions.count; ++i) {
          copy(regions.rects[i]);
        }
      } else {
        copy(bounds);
      }
    }
    const D3D11_VIEWPORT vp {float(left), float(top), float(w_), float(h_), 0.f, 1.f};
    ctx->RSSetViewports(1, &vp);
    ctx->RSSetState(nullptr);
    ctx->OMSetRenderTargets(1, target_.GetAddressOf(), nullptr);
    ctx->OMSetBlendState(blend_.Get(), nullptr, 0xffffffff);
    ctx->VSSetShader(vs_.Get(), nullptr, 0);
    ctx->PSSetShader(ps_.Get(), nullptr, 0);
    ctx->PSSetShaderResources(0, 1, image_.GetAddressOf());
    ctx->IASetInputLayout(nullptr);
    ctx->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    ctx->Draw(3, 0);
    ID3D11ShaderResourceView *none = nullptr;
    ctx->PSSetShaderResources(0, 1, &none);
    ctx->OMSetRenderTargets(0, nullptr, nullptr);
    ctx->OMSetBlendState(nullptr, nullptr, 0xffffffff);
    return frame_.Get();
  }
}  // namespace vibe::host_daemon
#endif
