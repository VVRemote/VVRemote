#pragma once

#if defined(_WIN32)
#include "host_capture_target.h"
#include <windows.h>
#include <d3d11.h>
#include <dxgi1_2.h>
#include <wrl/client.h>
#include <algorithm>
#include <chrono>

namespace vibe::host_daemon {
  inline bool capture_monitor_matches(const WindowsCaptureTarget &target, std::wstring_view name,
                                      const RECT &r) noexcept {
    return target.matches(name, r.left, r.top, r.right, r.bottom) &&
           (target.name.empty() || (r.left == target.area.x && r.top == target.area.y &&
            int64_t(r.right) - r.left == target.area.width &&
            int64_t(r.bottom) - r.top == target.area.height));
  }

  // A virtual monitor's CCD target can live on the indirect driver while its
  // actual DXGI output belongs to a different GPU. Bind by the live output.
  template<class NextAdapter, class NextOutput>
  bool find_capture_output(const WindowsCaptureTarget &target, HMONITOR monitor,
                           NextAdapter adapter, NextOutput output) {
    if ((!monitor && target.name.empty()) || !target.valid()) return false;
    for (UINT a = 0; adapter(a); ++a) {
      DXGI_OUTPUT_DESC d {};
      for (UINT i = 0; output(i, d); ++i) {
        if (!d.AttachedToDesktop || (monitor && monitor != d.Monitor)) continue;
        if (capture_monitor_matches(target, d.DeviceName, d.DesktopCoordinates)) return true;
      }
    }
    return false;
  }

  struct CaptureAdapter {
    Microsoft::WRL::ComPtr<IDXGIFactory1> factory;

    bool stale() const noexcept { return factory && !factory->IsCurrent(); }

    bool resolve(const WindowsCaptureTarget &target, HMONITOR monitor,
                 Microsoft::WRL::ComPtr<IDXGIAdapter1> &adapter,
                 Microsoft::WRL::ComPtr<IDXGIOutput> &output) {
      factory.Reset();
      if (FAILED(CreateDXGIFactory1(IID_PPV_ARGS(&factory)))) return false;
      return find_capture_output(target, monitor, [&](UINT i) {
        return SUCCEEDED(factory->EnumAdapters1(i, adapter.ReleaseAndGetAddressOf())) && adapter;
      }, [&](UINT i, DXGI_OUTPUT_DESC &d) {
        if (FAILED(adapter->EnumOutputs(i, output.ReleaseAndGetAddressOf())) || !output) return false;
        if (FAILED(output->GetDesc(&d))) d = {};
        return true;
      }) && !stale();
    }
  };

  // Do not reopen a broken duplicator every slot while a GDI fallback is
  // serving the same desktop. Hotplug and display rebind clear this delay.
  class DdaRetry {
    using Time = std::chrono::steady_clock::time_point;
    Time retry_at_ {};
    unsigned wait_ms_ = 0;
  public:
    void failed(Time now) noexcept {
      wait_ms_ = wait_ms_ ? std::min(5000U, wait_ms_ * 2U) : 250U;
      retry_at_ = now + std::chrono::milliseconds(wait_ms_);
    }
    bool ready(Time now) const noexcept { return wait_ms_ && now >= retry_at_; }
  };
}
#endif
