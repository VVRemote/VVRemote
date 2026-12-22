#include "d3d11_sdr.h"

#if defined(_WIN32)
#include <d3dcompiler.h>
#include <dxgi1_6.h>
#include <vector>

namespace vibe::host_daemon {

  MonitorColor monitor_color(HMONITOR monitor) {
    MonitorColor result {};
    MONITORINFOEXW info {};
    info.cbSize = sizeof(info);
    if (!monitor || !GetMonitorInfoW(monitor, &info)) return result;
    UINT32 n = 0, m = 0;
    if (GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &n, &m) != ERROR_SUCCESS) return result;
    std::vector<DISPLAYCONFIG_PATH_INFO> paths(n);
    std::vector<DISPLAYCONFIG_MODE_INFO> modes(m);
    if (QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &n, paths.data(), &m, modes.data(), nullptr) != ERROR_SUCCESS)
      return result;
    for (UINT i = 0; i < n; ++i) {
      const auto &p = paths[i];
      DISPLAYCONFIG_SOURCE_DEVICE_NAME source {};
      source.header = {DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, sizeof(source), p.sourceInfo.adapterId, p.sourceInfo.id};
      if (DisplayConfigGetDeviceInfo(&source.header) != ERROR_SUCCESS ||
          _wcsicmp(info.szDevice, source.viewGdiDeviceName) != 0) continue;

      DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO color {};
      color.header = {DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, sizeof(color),
                      p.targetInfo.adapterId, p.targetInfo.id};
      if (DisplayConfigGetDeviceInfo(&color.header) == ERROR_SUCCESS && color.advancedColorEnabled) {
        result.hdr = true;
        DISPLAYCONFIG_SDR_WHITE_LEVEL level {};
        level.header = {DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, sizeof(level),
                        p.targetInfo.adapterId, p.targetInfo.id};
        if (DisplayConfigGetDeviceInfo(&level.header) == ERROR_SUCCESS && level.SDRWhiteLevel >= 1000)
          result.sdr_white = level.SDRWhiteLevel / 1000.f;
      }
      break;
    }
    return result;
  }

  bool ScRgbToSdr::init(ID3D11Device *device, unsigned width, unsigned height, float white) {
    constexpr char source[] = R"(
      cbuffer White : register(b0) { float scale; };
      Texture2D<float4> frame : register(t0);
      float4 vs(uint id : SV_VertexID) : SV_Position {
        return float4(id == 2 ? 3 : -1, id == 1 ? 3 : -1, 0, 1);
      }
      float4 ps(float4 pos : SV_Position) : SV_Target {
        float3 rgb = max(0.0, frame.Load(int3(pos.xy, 0)).rgb * scale);
        // Keep SDR text linear to paper white. Compress only highlights
        // with a hue-preserving shoulder. Output is ordinary BGRA8.
        float peak = max(rgb.r, max(rgb.g, rgb.b));
        if (peak > 0.98) {
          float above = peak - 0.98;
          rgb *= (0.98 + above / (1.0 + 50.0 * above)) / peak;
        }
        float3 srgb = lerp(rgb * 12.92, 1.055 * pow(rgb, 1.0 / 2.4) - 0.055, step(0.0031308, rgb));
        return float4(srgb, 1);
      }
    )";
    ComPtr<ID3DBlob> vs, ps;
    if (FAILED(D3DCompile(source, sizeof(source)-1, nullptr, nullptr, nullptr, "vs", "vs_5_0",
                          D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &vs, nullptr)) ||
        FAILED(D3DCompile(source, sizeof(source)-1, nullptr, nullptr, nullptr, "ps", "ps_5_0",
                          D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &ps, nullptr)) ||
        FAILED(device->CreateVertexShader(vs->GetBufferPointer(), vs->GetBufferSize(), nullptr, &vertex_)) ||
        FAILED(device->CreatePixelShader(ps->GetBufferPointer(), ps->GetBufferSize(), nullptr, &pixel_))) return false;
    D3D11_BUFFER_DESC cb {};
    cb.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
    cb.ByteWidth = 16;
    cb.Usage = D3D11_USAGE_IMMUTABLE;
    const float values[4] {1.f / std::max(white, 1.f)};
    D3D11_SUBRESOURCE_DATA initial {values,0,0};
    if (FAILED(device->CreateBuffer(&cb, &initial, &constants_))) return false;
    D3D11_TEXTURE2D_DESC desc {};
    desc.Width = width;
    desc.Height = height;
    desc.MipLevels = desc.ArraySize = desc.SampleDesc.Count = 1;
    desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
    desc.BindFlags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
    if (FAILED(device->CreateTexture2D(&desc, nullptr, &output_))) return false;
    D3D11_RENDER_TARGET_VIEW_DESC view {};
    view.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
    view.ViewDimension = D3D11_RTV_DIMENSION_TEXTURE2D;
    return SUCCEEDED(device->CreateRenderTargetView(output_.Get(), &view, &rtv_));
  }

  ID3D11Texture2D *ScRgbToSdr::convert(ID3D11Device *device, ID3D11DeviceContext *ctx,
                                       ID3D11Texture2D *frame, float white, DesktopRect rect, bool roi_only) {
    D3D11_TEXTURE2D_DESC desc {};
    frame->GetDesc(&desc);
    if (desc.Format != DXGI_FORMAT_R16G16B16A16_FLOAT) return nullptr;
    if (!rtv_) {
      *this = {};
      if (!init(device, desc.Width, desc.Height, white)) return nullptr;
      if (!roi_only) rect = {0, 0, desc.Width, desc.Height};
    }
    if (rect.empty() || rect.right > desc.Width || rect.bottom > desc.Height)
      rect = {0, 0, desc.Width, desc.Height};
    ComPtr<ID3D11ShaderResourceView> input;
    if (FAILED(device->CreateShaderResourceView(frame, nullptr, &input))) return nullptr;
    const D3D11_VIEWPORT viewport {float(rect.left), float(rect.top), float(rect.width()), float(rect.height()), 0, 1};
    ctx->RSSetViewports(1, &viewport);
    ctx->OMSetRenderTargets(1, rtv_.GetAddressOf(), nullptr);
    ctx->IASetInputLayout(nullptr);
    ctx->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    ctx->VSSetShader(vertex_.Get(), nullptr, 0);
    ctx->PSSetShader(pixel_.Get(), nullptr, 0);
    ctx->PSSetConstantBuffers(0, 1, constants_.GetAddressOf());
    ctx->PSSetShaderResources(0, 1, input.GetAddressOf());
    ctx->Draw(3, 0);
    ID3D11ShaderResourceView *none = nullptr;
    ctx->PSSetShaderResources(0, 1, &none);
    ctx->OMSetRenderTargets(0, nullptr, nullptr);
    return output_.Get();
  }
}  // namespace vibe::host_daemon
#endif
