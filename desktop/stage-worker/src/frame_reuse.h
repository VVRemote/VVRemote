#pragma once
#include "desktop_rect.h"
#if defined(_WIN32)
  #include "d3d11_damage.h"

namespace vibe::host_daemon {
  // Save pixels from the last admitted image just before coalescing them
  // for the first time. A single 256x256 backing texture costs 256 KiB.
  // The full-size snapshot stays on the capture device throughout.
  class FrameReuse {
    template<class T>
    using ComPtr = Microsoft::WRL::ComPtr<T>;
    ComPtr<ID3D11Texture2D> saved_;
    ComPtr<ID3D11ShaderResourceView> view_;
    DesktopRect area_ {}, changed_ {};
    uint32_t updates_ = 0;
    bool valid_ = false;

    bool prepare(ID3D11Device *dev, DXGI_FORMAT format, uint32_t side) {
      if (view_) {
        return true;
      }
      D3D11_TEXTURE2D_DESC d {};
      d.Width = d.Height = side;
      d.Format = format;
      d.ArraySize = d.MipLevels = d.SampleDesc.Count = 1;
      d.BindFlags = D3D11_BIND_SHADER_RESOURCE;
      return SUCCEEDED(dev->CreateTexture2D(&d, nullptr, saved_.ReleaseAndGetAddressOf())) &&
             SUCCEEDED(dev->CreateShaderResourceView(saved_.Get(), nullptr, &view_));
    }

  public:
    void committed() noexcept {
      valid_ = true;
      updates_ = 0;
      area_ = changed_ = {};
    }

    void forget() noexcept {
      valid_ = false;
    }

    void before_write(ID3D11Device *dev, ID3D11DeviceContext *ctx, ID3D11Texture2D *snapshot, DesktopRect damage, uint32_t width, uint32_t height, bool deferred) {
      if (!valid_) {
        return;
      }
      if (!snapshot || damage.empty() || damage.right > width || damage.bottom > height ||
          damage.width() > 256 || damage.height() > 256) {
        return forget();
      }
      if (updates_ == 0) {
        if (!deferred) {
          return forget();
        }
        D3D11_TEXTURE2D_DESC d {};
        snapshot->GetDesc(&d);
        const uint32_t side = d.Format == DXGI_FORMAT_R16G16B16A16_FLOAT ? 176u : 256u;
        if (damage.width() > side || damage.height() > side || !prepare(dev, d.Format, side)) {
          return forget();
        }
        // Save just the affected neighborhood. A blinking caret should
        // not copy the entire 256 KiB allocation at every deferred edit.
        const auto margin = [side](uint32_t extent, uint32_t limit) {
          return std::min({side, limit, (extent + 47u) & ~31u});
        };
        const auto origin = [](uint32_t lo, uint32_t extent, uint32_t limit, uint32_t span) {
          const auto slack = (span - extent) / 2;
          return std::min(lo - std::min(lo, slack), limit - span);
        };
        const auto w = margin(damage.width(), width), h = margin(damage.height(), height);
        const auto x = origin(damage.left, damage.width(), width, w);
        const auto y = origin(damage.top, damage.height(), height, h);
        area_ = {x, y, x + w, y + h};
        const D3D11_BOX box {x, y, 0, area_.right, area_.bottom, 1};
        ctx->CopySubresourceRegion(saved_.Get(), 0, 0, 0, 0, snapshot, 0, &box);
      }
      if (!area_.contains(damage)) {
        return forget();
      }
      changed_.include(damage);
      if (updates_ < 2) {
        ++updates_;
      }
    }

    // Compare every affected pixel, ignoring alpha. Any unavailable resource
    // or merged change outside the saved area forces the normal send path.
    bool same(D3D11Damage &test, ID3D11Device *dev, ID3D11DeviceContext *ctx, ID3D11Texture2D *snapshot, bool parallel) const {
      if (!valid_ || updates_ < 2 || !snapshot || !view_) {
        return false;
      }
      auto r = changed_;
      return test.classify(dev, ctx, snapshot, snapshot, 1, &r, parallel, view_.Get(), area_.left, area_.top) == 0;
    }
  };
}  // namespace vibe::host_daemon
#endif
