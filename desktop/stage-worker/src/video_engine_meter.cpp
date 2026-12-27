#include "video_engine_meter.h"

#if defined(_WIN32)
  #include <algorithm>
  #include <bit>
  #include <d3d11.h>
  #include <dxgi.h>
  #include <string_view>
  #include <windows.h>
  #include <winternl.h>
  #include <wrl/client.h>
  #if __has_include(<d3dkmthk.h>) && defined(_MSC_VER)
    #include <d3dkmthk.h>
    #define VIBE_WDDM_COUNTERS 1
  #endif

namespace vibe::video {
  bool VideoEngineMeter::bind(ID3D11Texture2D *texture, Engine engine) {
    nodes_ = 0;
  #if defined(VIBE_WDDM_COUNTERS)
    using Microsoft::WRL::ComPtr;
    if (!texture) {
      return false;
    }
    ComPtr<ID3D11Device> device;
    ComPtr<IDXGIDevice> dxgi;
    ComPtr<IDXGIAdapter> dxgi_adapter;
    DXGI_ADAPTER_DESC desc {};
    texture->GetDevice(&device);
    if (FAILED(device.As(&dxgi)) || FAILED(dxgi->GetAdapter(&dxgi_adapter)) ||
        FAILED(dxgi_adapter->GetDesc(&desc))) {
      return false;
    }
    low_ = desc.AdapterLuid.LowPart;
    high_ = desc.AdapterLuid.HighPart;
    D3DKMT_QUERYSTATISTICS info {};
    info.Type = D3DKMT_QUERYSTATISTICS_ADAPTER;
    info.AdapterLuid = desc.AdapterLuid;
    if (D3DKMTQueryStatistics(&info) < 0) {
      return false;
    }
    D3DKMT_OPENADAPTERFROMLUID adapter {};
    adapter.AdapterLuid = desc.AdapterLuid;
    if (D3DKMTOpenAdapterFromLuid(&adapter) < 0) {
      return false;
    }
    const auto count = std::min<ULONG>(64, info.QueryResult.AdapterInformation.NodeCount);
    for (UINT i = 0; i < count; ++i) {
      D3DKMT_NODEMETADATA meta {};
      meta.NodeOrdinalAndAdapterIndex = i;
      D3DKMT_QUERYADAPTERINFO query {};
      query.hAdapter = adapter.hAdapter;
      query.Type = KMTQAITYPE_NODEMETADATA;
      query.pPrivateDriverData = &meta;
      query.PrivateDriverDataSize = sizeof(meta);
      if (D3DKMTQueryAdapterInfo(&query) < 0) {
        continue;
      }
      const auto type = meta.NodeData.EngineType;
      // AMD can expose "Video Codec Engine" as ENGINE_TYPE_OTHER.
      const std::wstring_view name(meta.NodeData.FriendlyName, std::size(meta.NodeData.FriendlyName));
      const bool codec = type == DXGK_ENGINE_TYPE_VIDEO_ENCODE || type == DXGK_ENGINE_TYPE_VIDEO_CODEC ||
                         (type == DXGK_ENGINE_TYPE_OTHER && (name.find(L"Video Codec") != name.npos ||
                                                             name.find(L"Video Encode") != name.npos));
      if ((engine == Engine::Codec && codec) ||
          (engine == Engine::Graphics && type == DXGK_ENGINE_TYPE_3D) ||
          (engine == Engine::Copy && type == DXGK_ENGINE_TYPE_COPY) ||
          (engine == Engine::Processing && type == DXGK_ENGINE_TYPE_VIDEO_PROCESSING)) {
        nodes_ |= uint64_t {1} << i;
      }
    }
    D3DKMT_CLOSEADAPTER close {};
    close.hAdapter = adapter.hAdapter;
    D3DKMTCloseAdapter(&close);
  #else
    (void) texture;
    (void) engine;
  #endif
    return nodes_ != 0;
  }

  std::optional<uint64_t> VideoEngineMeter::read_us() const {
  #if defined(VIBE_WDDM_COUNTERS)
    if (!nodes_) {
      return {};
    }
    D3DKMT_QUERYSTATISTICS node {};
    node.Type = D3DKMT_QUERYSTATISTICS_PROCESS_NODE;
    node.AdapterLuid = {low_, high_};
    node.hProcess = GetCurrentProcess();
    uint64_t ticks = 0;
    for (auto mask = nodes_; mask; mask &= mask - 1) {
      node.QueryProcessNode.NodeId = std::countr_zero(mask);
      if (D3DKMTQueryStatistics(&node) < 0) {
        return {};
      }
      const auto running = node.QueryResult.ProcessNodeInformation.RunningTime.QuadPart;
      if (running < 0 || uint64_t(running) > UINT64_MAX - ticks) {
        return {};
      }
      ticks += uint64_t(running);
    }
    return ticks / 10;  // WDDM process running time uses 100 ns ticks.
  #else
    return {};
  #endif
  }
}  // namespace vibe::video
#endif
