#pragma once

#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
#include "host_video_encoder.h"
#include "host_encoder_catalog.h"
#include "win_render_adapter.h"
#include "d3d11_fused_color.h"
#include "frame_reuse.h"
#include "host_spatial_input.h"
#include "performance_features.h"

namespace vibe::host_daemon::render_adapter {
  inline HostVideoEncoder::HardwareSupport probe_device(const Candidate &gpu, uint32_t wanted,
                                                        const HostEncoderSettings &settings,
                                                        std::array<std::string,3> *verified_names = nullptr) {
    HostVideoEncoder::HardwareSupport support {};
    Microsoft::WRL::ComPtr<ID3D11Device> device;
    Microsoft::WRL::ComPtr<ID3D11DeviceContext> context;
    if (FAILED(D3D11CreateDevice(gpu.adapter.Get(), gpu.adapter ? D3D_DRIVER_TYPE_UNKNOWN : D3D_DRIVER_TYPE_HARDWARE, nullptr,
      D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT, nullptr, 0,
      D3D11_SDK_VERSION, &device, nullptr, &context))) return support;
    if (gpu.id) {
      ComPtr<IDXGIDevice> dxgi;
      ComPtr<IDXGIAdapter> owner;
      DXGI_ADAPTER_DESC desc {};
      if (FAILED(device.As(&dxgi)) || FAILED(dxgi->GetAdapter(&owner)) || FAILED(owner->GetDesc(&desc)) ||
          std::bit_cast<uint64_t>(desc.AdapterLuid) != gpu.id) return support;
    }
    D3D11_TEXTURE2D_DESC d {};
    d.Width = 1280;
    d.Height = 720;
    d.MipLevels = d.ArraySize = d.SampleDesc.Count = 1;
    d.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
    d.BindFlags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
    Microsoft::WRL::ComPtr<ID3D11Texture2D> blank;
    Microsoft::WRL::ComPtr<ID3D11RenderTargetView> view;
    if (FAILED(device->CreateTexture2D(&d, nullptr, &blank)) ||
        FAILED(device->CreateRenderTargetView(blank.Get(), nullptr, &view))) return support;
    constexpr float black[4] {0,0,0,1};
    context->ClearRenderTargetView(view.Get(), black);
    CapturedDesktopFrame frame {};
    frame.width = d.Width;
    frame.height = d.Height;
    frame.gpu_bgra = blank.Get();
    for (uint32_t codec : {1U,2U,3U}) {
      if (!(wanted & (1U << (codec - 1)))) continue;
      HostVideoEncoder probe;
      EncodedAccessUnit au;
      if (probe.configure(d.Width, d.Height, 60, 10000, false, &frame, codec, settings) &&
          probe.uses_gpu_input() && probe.encode_bgra_frame(frame, au) && au.is_keyframe &&
          independent_refresh(au.annex_b_bytes, codec) && probe.encode_bgra_frame(frame, au)) {
        probe.request_idr();
        if (probe.encode_bgra_frame(frame, au) && au.is_keyframe &&
            independent_refresh(au.annex_b_bytes, codec)) {
          support.codecs |= 1U << (codec-1);
          if (verified_names) (*verified_names)[codec-1] = probe.active_encoder_name();
        }
      }
    }
    // Validate each acceleration path independently. Reuse the private
    // probe device and blank texture. This never reads a user display.
    if (support.codecs) {
      namespace xp = video::experiment;
      D3D11Damage damage;
      DesktopRect region {0, 0, 16, 16};
      const bool equal = damage.classify(device.Get(), context.Get(), blank.Get(), blank.Get(),
                                         1, &region, true) == 0;
      if (equal && damage.parallel_active()) support.transforms |= xp::parallel_damage;
      FrameReuse cache;
      cache.committed();
      for (int i = 0; i < 2; ++i)
        cache.before_write(device.Get(), context.Get(), blank.Get(), {0, 0, 16, 16}, d.Width, d.Height, true);
      if (equal && cache.same(damage, device.Get(), context.Get(), blank.Get(), true))
        support.transforms |= xp::frame_reuse;
      FusedColor fusion;
      if (fusion.open(device.Get())) support.transforms |= xp::fused_color;
      SpatialInput projection;
      if (projection.map(frame, 320, 240)) support.transforms |= xp::fixed_center;
      D3D11_TEXTURE2D_DESC dh = d;
      dh.Format = DXGI_FORMAT_R16G16B16A16_FLOAT;
      Microsoft::WRL::ComPtr<ID3D11Texture2D> blank_hdr;
      Microsoft::WRL::ComPtr<ID3D11RenderTargetView> view_hdr;
      if (SUCCEEDED(device->CreateTexture2D(&dh, nullptr, &blank_hdr)) &&
          SUCCEEDED(device->CreateRenderTargetView(blank_hdr.Get(), nullptr, &view_hdr))) {
        context->ClearRenderTargetView(view_hdr.Get(), black);
        CapturedDesktopFrame hdr_frame {};
        hdr_frame.width = dh.Width;
        hdr_frame.height = dh.Height;
        hdr_frame.hdr10 = true;
        hdr_frame.gpu_bgra = blank_hdr.Get();
        for (uint32_t codec : {2U, 3U}) {
          if (!(support.codecs & (1U << (codec - 1)))) continue;
          HostVideoEncoder probe;
          EncodedAccessUnit au;
          if (probe.configure(dh.Width, dh.Height, 60, 10000, false, &hdr_frame, codec, settings, true) &&
              probe.uses_gpu_input() && probe.encode_bgra_frame(hdr_frame, au) && au.is_keyframe &&
              probe.encode_bgra_frame(hdr_frame, au)) {
            probe.request_idr();
            if (probe.encode_bgra_frame(hdr_frame, au) && au.is_keyframe)
              support.hdr10_codecs |= 1U << (codec - 1);
          }
        }
      }
    }
    return support;
  }
}
#endif
