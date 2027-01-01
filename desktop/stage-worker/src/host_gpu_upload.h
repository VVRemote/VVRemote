#pragma once

#if defined(_WIN32)
#include "host_screen_capture.h"
#include <d3d11.h>
#include <dxgi1_4.h>
#include <wrl/client.h>
#include <bit>
#include <chrono>
#include <utility>

namespace vibe::host_daemon {
  // Owned by one stream on the media thread. The capture device and the
  // encoder device may differ even for an exclusive virtual desktop.
  class HostGpuUpload {
    template<class T> using Ptr = Microsoft::WRL::ComPtr<T>;
    using Clock = std::chrono::steady_clock;
    Ptr<ID3D11Device> source_, target_;
    Ptr<ID3D11DeviceContext> reader_, writer_;
    Ptr<ID3D11Texture2D> staging_, output_;
    uint64_t source_id_ = 0, target_id_ = 0;
    DXGI_FORMAT format_ = DXGI_FORMAT_UNKNOWN;
    unsigned attempts_ = 0;
    Clock::time_point retry_at_ {};
    CapturedDesktopFrame view_ {};

    static uint64_t luid(ID3D11Device *device) noexcept {
      Ptr<IDXGIDevice> dxgi;
      Ptr<IDXGIAdapter> adapter;
      DXGI_ADAPTER_DESC desc {};
      if (!device || FAILED(device->QueryInterface(IID_PPV_ARGS(&dxgi))) ||
          FAILED(dxgi->GetAdapter(&adapter)) || FAILED(adapter->GetDesc(&desc))) return 0;
      return std::bit_cast<uint64_t>(desc.AdapterLuid);
    }

    void release() noexcept {
      view_.gpu_bgra = nullptr;
      output_.Reset();
      staging_.Reset();
      reader_.Reset();
      writer_.Reset();
      source_.Reset();
      target_.Reset();
      source_id_ = 0;
      format_ = DXGI_FORMAT_UNKNOWN;
    }

    bool failed() noexcept {
      release();
      retry_at_ = Clock::now() + std::chrono::milliseconds(250U << attempts_);
      ++attempts_;
      return false;
    }

    bool open() noexcept {
      Ptr<IDXGIFactory4> factory;
      Ptr<IDXGIAdapter1> adapter;
      DXGI_ADAPTER_DESC1 desc {};
      if (FAILED(CreateDXGIFactory1(IID_PPV_ARGS(&factory))) ||
          FAILED(factory->EnumAdapterByLuid(std::bit_cast<LUID>(target_id_), IID_PPV_ARGS(&adapter))) ||
          FAILED(adapter->GetDesc1(&desc)) ||
          (desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE | DXGI_ADAPTER_FLAG_REMOTE))) return false;
      return SUCCEEDED(D3D11CreateDevice(adapter.Get(), D3D_DRIVER_TYPE_UNKNOWN, nullptr,
               D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
               nullptr, 0, D3D11_SDK_VERSION, &target_, nullptr, &writer_)) &&
             target_ && writer_ && luid(target_.Get()) == target_id_;
    }

    bool route(const CapturedDesktopFrame &frame, uint64_t id, ID3D11Texture2D *&texture) noexcept {
      texture = frame.gpu_bgra;
      // A caller may pass a view that is already prepared. Do not invalidate
      // its borrowed texture by resetting the owner before inspecting it.
      if (texture && texture == output_.Get()) return !id || id == target_id_;
      if (id != target_id_) {
        reset();
        target_id_ = id;
      }
      if (!id) return true;
      if (texture) {
        Ptr<ID3D11Device> device;
        texture->GetDevice(&device);
        if (!device) return false;
        if (device.Get() != source_.Get()) {
          staging_.Reset();
          reader_.Reset();
          source_id_ = luid(device.Get());
          source_ = std::move(device);
        }
        if (!source_id_) return false;
        if (source_id_ == id) {
          attempts_ = 0;
          return true;
        }
      } else if (source_) {
        staging_.Reset();
        reader_.Reset();
        source_.Reset();
        source_id_ = 0;
      }
      // A removed eGPU must not cause a new device open on every slot.
      if (attempts_ && (attempts_ >= 3 || Clock::now() < retry_at_)) return false;
      if (!frame.width || !frame.height || frame.width > D3D11_REQ_TEXTURE2D_U_OR_V_DIMENSION ||
          frame.height > D3D11_REQ_TEXTURE2D_U_OR_V_DIMENSION) return false;

      DXGI_FORMAT fmt = DXGI_FORMAT_B8G8R8A8_UNORM;
      if (texture) {
        D3D11_TEXTURE2D_DESC src {};
        texture->GetDesc(&src);
        if (src.Width != frame.width || src.Height != frame.height || src.SampleDesc.Count != 1 ||
            src.ArraySize != 1 || src.MipLevels != 1 ||
            (src.Format != fmt && src.Format != DXGI_FORMAT_R16G16B16A16_FLOAT)) return false;
        fmt = src.Format;
      } else if (frame.stride_bytes < frame.width * 4U ||
                 frame.pixels().size() < uint64_t(frame.height - 1) * frame.stride_bytes + frame.width * 4U) {
        return false;
      }

      if (!target_ && !open()) return failed();
      D3D11_TEXTURE2D_DESC d {};
      d.Width = frame.width;
      d.Height = frame.height;
      d.MipLevels = d.ArraySize = d.SampleDesc.Count = 1;
      d.Format = fmt;
      if (!output_ || format_ != fmt || view_.width != d.Width || view_.height != d.Height) {
        staging_.Reset();
        d.BindFlags = D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET;
        if (FAILED(target_->CreateTexture2D(&d, nullptr, output_.ReleaseAndGetAddressOf()))) return failed();
        format_ = fmt;
        view_.width = d.Width;
        view_.height = d.Height;
      }
      if (texture) {
        if (!reader_) source_->GetImmediateContext(&reader_);
        if (!reader_) return failed();
        if (!staging_) {
          d.BindFlags = 0;
          d.Usage = D3D11_USAGE_STAGING;
          d.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
          if (FAILED(source_->CreateTexture2D(&d, nullptr, &staging_))) return failed();
        }
        reader_->CopyResource(staging_.Get(), texture);
        D3D11_MAPPED_SUBRESOURCE mapped {};
        if (FAILED(reader_->Map(staging_.Get(), 0, D3D11_MAP_READ, 0, &mapped))) return failed();
        // UpdateSubresource consumes the source bytes before returning.
        // Never store the mapped address or the borrowed capture texture.
        writer_->UpdateSubresource(output_.Get(), 0, nullptr, mapped.pData, mapped.RowPitch, 0);
        reader_->Unmap(staging_.Get(), 0);
      } else {
        writer_->UpdateSubresource(output_.Get(), 0, nullptr, frame.pixels().data(), frame.stride_bytes, 0);
      }
      if (FAILED(target_->GetDeviceRemovedReason())) return failed();
      attempts_ = 0;
      texture = output_.Get();
      return true;
    }

  public:
    bool unavailable() const noexcept { return attempts_ >= 3; }

    void reset() noexcept {
      release();
      target_id_ = 0;
      attempts_ = 0;
    }

    // The returned upload texture is borrowed until the next call or reset.
    bool prepare(CapturedDesktopFrame &frame, uint64_t target_luid) noexcept {
      ID3D11Texture2D *texture = nullptr;
      if (!route(frame, target_luid, texture)) return false;
      frame.gpu_bgra = texture;
      return true;
    }

    // Borrow only what configure() and encode_bgra_frame() read. In
    // particular, do not copy the full BGRA vector for CPU capture.
    const CapturedDesktopFrame *input(const CapturedDesktopFrame &frame, uint64_t target_luid) noexcept {
      ID3D11Texture2D *texture = nullptr;
      if (!route(frame, target_luid, texture)) return nullptr;
      if (texture == frame.gpu_bgra) return &frame;
      view_.gpu_bgra = texture;
      view_.stride_bytes = frame.width * (format_ == DXGI_FORMAT_R16G16B16A16_FLOAT ? 8U : 4U);
      view_.stretch_to_fit = frame.stretch_to_fit;
      view_.experiments = frame.experiments;
      view_.sdr_white = frame.sdr_white;
      view_.hdr10 = frame.hdr10;
      view_.system_desktop = frame.system_desktop;
      return &view_;
    }
  };
}
#endif
