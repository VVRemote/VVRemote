#pragma once
#if defined(_WIN32)
#include <cstdint>
#include <chrono>
#include "desktop_rect.h"
#include "capture_policy.h"
#include "d3d11_scroll.h"
#include <d3d11.h>
#include <wrl/client.h>

namespace vibe::host_daemon {
  // Virtual displays and flip-model applications can report the entire
  // output dirty even when only a few pixels actually changed.
  class D3D11Damage {
    template<class T> using ComPtr = Microsoft::WRL::ComPtr<T>;
    ComPtr<ID3D11ComputeShader> shader_;
    ComPtr<ID3D11Buffer> region_;
    DesktopRect last_region_ {};
    uint32_t last_x_ = 0, last_y_ = 0;
    std::chrono::steady_clock::time_point last_motion_ {};
    ComPtr<ID3D11Buffer> counter_;
    ComPtr<ID3D11UnorderedAccessView> uav_;
    ComPtr<ID3D11Buffer> staging_;
    ComPtr<ID3D11ShaderResourceView> previous_;
    bool support_regions_ = false;
    bool last_split_ = false;
    bool disabled_ = false;
    bool parallel_ = false;
    unsigned motion_skip_ = 0;
    D3D11Scroll scroll_;
    // Only one tiny readback can be in flight. It may predict the cost of
    // the next comparison, never the next frame's bounds or equality.
    unsigned dense_ = 0;
    bool pending_ = false;
    uint8_t bypass_ = 0, probe_phase_ = 0;
    bool stagger_ = false;
    uint32_t tile_count_ = 0;

    bool init(ID3D11Device *device, ID3D11Texture2D *last);
  public:
    [[nodiscard]] bool parallel_active() const noexcept { return parallel_ && shader_ && !disabled_; }
    [[nodiscard]] bool scroll_ready() const noexcept { return scroll_.ready(); }
    void prepare_scroll(ID3D11Device *dev, ID3D11DeviceContext *ctx, ID3D11Texture2D *cache) {
      if (!disabled_) scroll_.prepare(dev, ctx, cache);
    }
    // Reuse the previous texture allocation on this device. A supplied dirty
    // rectangle narrows the comparison and is refined to the changed tiles.
    uint32_t classify(ID3D11Device *device, ID3D11DeviceContext *ctx, ID3D11Texture2D *now,
                      ID3D11Texture2D *last, uint32_t metadata_permille, DesktopRect *bounds = nullptr,
                      bool parallel = false, ID3D11ShaderResourceView *saved = nullptr,
                      uint32_t ref_x = 0, uint32_t ref_y = 0, DirtyRegions *regions = nullptr,
                      bool check_repaints = false, DesktopMoves *find_scroll = nullptr,
                      bool sustained = false, DamageTiming *timing = nullptr);
  };
}  // namespace vibe::host_daemon
#endif
