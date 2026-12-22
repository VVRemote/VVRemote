#include "d3d11_scroll.h"
#if defined(_WIN32)
#include <d3dcompiler.h>

namespace vibe::host_daemon {
  namespace {
    static_assert((video::max_move_bytes - video::patch_header_bytes - 16) / 4 == 65526);
    #if defined(VIBE_SCROLL_BYTECODE)
      #include "scroll_search.inc"
      #include "scroll_verify.inc"
    #else
      #include "scroll_source.inc"
    #endif
  }

  bool D3D11Scroll::init(ID3D11Device *device) {
#if defined(VIBE_SCROLL_BYTECODE)
    if (FAILED(device->CreateComputeShader(vibe_search, sizeof(vibe_search), nullptr, &search_)) ||
        FAILED(device->CreateComputeShader(vibe_verify, sizeof(vibe_verify), nullptr, &verify_))) return false;
#else
    // Toolchains without the SDK shader compiler retain the existing fallback.
    const auto compile = [&](const char *name, ComPtr<ID3D11ComputeShader> &shader) {
      ComPtr<ID3DBlob> code;
      return SUCCEEDED(D3DCompile(program, sizeof(program) - 1, nullptr, nullptr, nullptr, name, "cs_5_0",
                                  D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &code, nullptr)) &&
             SUCCEEDED(device->CreateComputeShader(code->GetBufferPointer(), code->GetBufferSize(),
                                                    nullptr, &shader));
    };
    if (!compile("search", search_) || !compile("verify", verify_)) return false;
#endif
    D3D11_BUFFER_DESC desc {};
    desc.ByteWidth = 16;
    desc.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
    if (FAILED(device->CreateBuffer(&desc, nullptr, &box_))) return false;
    desc.ByteWidth = 8;
    desc.BindFlags = D3D11_BIND_UNORDERED_ACCESS;
    D3D11_UNORDERED_ACCESS_VIEW_DESC uav {};
    uav.Format = DXGI_FORMAT_R32_UINT;
    uav.ViewDimension = D3D11_UAV_DIMENSION_BUFFER;
    uav.Buffer.NumElements = 2;
    if (FAILED(device->CreateBuffer(&desc, nullptr, &result_)) ||
        FAILED(device->CreateUnorderedAccessView(result_.Get(), &uav, &view_))) return false;
    desc.BindFlags = 0;
    desc.Usage = D3D11_USAGE_STAGING;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    return SUCCEEDED(device->CreateBuffer(&desc, nullptr, &readback_));
  }

  void D3D11Scroll::prepare(ID3D11Device *device, ID3D11DeviceContext *ctx, ID3D11Texture2D *snapshot) {
    if (disabled_ || ready() || !snapshot) return;
    ComPtr<ID3D11ShaderResourceView> image;
    if (!init(device) || FAILED(device->CreateShaderResourceView(snapshot, nullptr, &image))) {
      disabled_ = true;
      return;
    }
    // The driver may specialize bytecode on its first dispatch. Exercise a
    // single verification group while idle, with no readback or frame output.
    dispatch(ctx, image.Get(), image.Get(), {0, 0, 16, 16});
    ctx->Flush();
  }

  unsigned D3D11Scroll::dispatch(ID3D11DeviceContext *ctx, ID3D11ShaderResourceView *now,
                                 ID3D11ShaderResourceView *last, DesktopRect r) {
    const UINT box[] {r.left, r.top, r.right, r.bottom}, zeros[4] {};
    ctx->UpdateSubresource(box_.Get(), 0, nullptr, box, 0, 0);
    ctx->ClearUnorderedAccessViewUint(view_.Get(), zeros);
    ctx->CSSetConstantBuffers(0, 1, box_.GetAddressOf());
    ID3D11ShaderResourceView *textures[] {now, last};
    ctx->CSSetShaderResources(0, 2, textures);
    ctx->CSSetUnorderedAccessViews(0, 1, view_.GetAddressOf(), nullptr);
    ctx->CSSetShader(search_.Get(), nullptr, 0);
    ctx->Dispatch(2, 1, 1);
    const auto cols = (r.width() + 15) / 16, rows = (r.height() + 15) / 16;
    ctx->CSSetShader(verify_.Get(), nullptr, 0);
    ctx->Dispatch(cols, rows, 1);
    ID3D11Buffer *empty = nullptr;
    ID3D11ShaderResourceView *inputs[2] {};
    ID3D11UnorderedAccessView *none = nullptr;
    ctx->CSSetShaderResources(0, 2, inputs);
    ctx->CSSetConstantBuffers(0, 1, &empty);
    ctx->CSSetUnorderedAccessViews(0, 1, &none, nullptr);
    ctx->CSSetShader(nullptr, nullptr, 0);
    return cols * rows;
  }

  bool D3D11Scroll::find(ID3D11Device *device, ID3D11DeviceContext *ctx,
                        ID3D11ShaderResourceView *now, ID3D11ShaderResourceView *last,
                        DesktopRect r, DesktopMoves &out) {
    if (disabled_ || !now || !last || out.count || !out.pixels.complete || out.pixels.count ||
        r.area() <= video::max_patch_bytes / 4 || r.width() > 4096 || r.height() > 4096) return false;
    if (cooldown_) {
      --cooldown_;
      return false;
    }
    if (!search_ && !init(device)) {
      disabled_ = true;
      return false;
    }
    const unsigned groups = dispatch(ctx, now, last, r);
    ctx->CopyResource(readback_.Get(), result_.Get());
    D3D11_MAPPED_SUBRESOURCE mapped {};
    if (FAILED(ctx->Map(readback_.Get(), 0, D3D11_MAP_READ, 0, &mapped))) {
      disabled_ = true;
      return false;
    }
    const auto *values = static_cast<const UINT *>(mapped.pData);
    const auto key = values[0] & 255U, passed = values[1];
    ctx->Unmap(readback_.Get(), 0);
    if (!key || key > 128 || passed != groups) {
      // Bound failed searches on full-screen video and on animated pages.
      cooldown_ = 7;
      return false;
    }
    const unsigned id = 128 - key, n = 1 + (id >> 2);
    auto from = r, to = r, strip = r;
    if (id & 1) {
      if (n >= r.width()) return false;
      if (id & 2) { from.right -= n; to.left += n; strip.right = to.left; }
      else { from.left += n; to.right -= n; strip.left = to.right; }
    } else {
      if (n >= r.height()) return false;
      if (id & 2) { from.bottom -= n; to.top += n; strip.bottom = to.top; }
      else { from.top += n; to.bottom -= n; strip.top = to.bottom; }
    }
    if (strip.area() * 4 + 16 + video::patch_header_bytes > video::max_move_bytes ||
        !out.add(from, to, r)) return false;
    out.pixels.add(strip);
    return true;
  }
}
#endif
