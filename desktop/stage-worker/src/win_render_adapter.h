#pragma once

#if defined(_WIN32)
#include <windows.h>
#include <winternl.h>
#include <d3d11.h>
#include <dxgi1_6.h>
#include <wrl/client.h>
#include <algorithm>
#include <bit>
#include <cstdint>
#include <vector>
#if defined(_MSC_VER) && __has_include(<d3dkmthk.h>)
#include <d3dkmthk.h>
#endif

namespace vibe::host_daemon::render_adapter {
  using Microsoft::WRL::ComPtr;

  // DXGI also enumerates indirect displays, often with a copy of the real
  // adapter's name and vendor ID. Never give one of those LUIDs to the IDD.
  inline bool physical(LUID id) noexcept {
#if defined(_MSC_VER) && __has_include(<d3dkmthk.h>)
    if (!id.HighPart && !id.LowPart) return false;
    D3DKMT_OPENADAPTERFROMLUID opened {};
    opened.AdapterLuid = id;
    if (D3DKMTOpenAdapterFromLuid(&opened) < 0) return false;
    D3DKMT_ADAPTERTYPE type {};
    D3DKMT_QUERYADAPTERINFO info {};
    info.hAdapter = opened.hAdapter;
    info.Type = KMTQAITYPE_ADAPTERTYPE;
    info.pPrivateDriverData = &type;
    info.PrivateDriverDataSize = sizeof(type);
    const auto result = D3DKMTQueryAdapterInfo(&info);
    D3DKMT_CLOSEADAPTER close {};
    close.hAdapter = opened.hAdapter;
    D3DKMTCloseAdapter(&close);
    return result >= 0 && type.RenderSupported && !type.SoftwareDevice && !type.IndirectDisplayDevice;
#else
    (void)id;
    return false;
#endif
  }

  struct Candidate {
    ComPtr<IDXGIAdapter1> adapter;
    uint64_t id = 0;
  };

  // Never search for adapters on the capture hot path. Prefer Windows' GPU
  // order, then test actual texture input and refresh support on each device.
  inline std::vector<Candidate> enumerate() {
    ComPtr<IDXGIFactory1> factory;
    if (FAILED(CreateDXGIFactory1(IID_PPV_ARGS(&factory)))) return {};
    ComPtr<IDXGIFactory6> ordered;
    (void)factory.As(&ordered);
    std::vector<Candidate> devices;
    for (UINT i = 0;; ++i) {
      ComPtr<IDXGIAdapter1> adapter;
      const auto hr = ordered
        ? ordered->EnumAdapterByGpuPreference(i, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
                                              IID_PPV_ARGS(&adapter))
        : factory->EnumAdapters1(i, &adapter);
      if (FAILED(hr) || !adapter) break;
      DXGI_ADAPTER_DESC1 desc {};
      if (FAILED(adapter->GetDesc1(&desc)) ||
          (desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE | DXGI_ADAPTER_FLAG_REMOTE)) ||
          !physical(desc.AdapterLuid)) continue;
      const auto id = std::bit_cast<uint64_t>(desc.AdapterLuid);
      if (std::none_of(devices.begin(), devices.end(), [id](const auto &gpu) { return id == gpu.id; }))
        devices.push_back({adapter, id});
    }
    return devices;
  }

  // Keep the first working GPU per codec. Only advertise transforms shared
  // by the selected devices; transforms are negotiated before codec selection.
  template<class Support, class Probe>
  void choose(Support &support, const std::vector<Candidate> &devices, Probe probe) {
    for (const auto &device : devices) {
      if (support.codecs == 7) break;
      const auto caps = probe(device, 7u & ~support.codecs);
      const auto added = caps.codecs & ~support.codecs & 7u;
      if (!added) continue;
      support.transforms = support.codecs ? support.transforms & caps.transforms : caps.transforms;
      support.codecs |= added;
      support.hdr10_codecs |= caps.hdr10_codecs & added;
      if (devices.size() > 1) {
        for (unsigned bit = 0; bit < 3; ++bit)
          if (added & (1u << bit)) support.render_adapters[bit] = device.id;
      }
    }
  }

  inline bool configured_by_user() noexcept {
    wchar_t name[128] {};
    DWORD bytes = sizeof(name);
    const auto rc = RegGetValueW(HKEY_LOCAL_MACHINE, L"SOFTWARE\\SudoMaker\\SudoVDA", L"gpuName",
                                 RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY, nullptr, name, &bytes);
    if (rc == ERROR_FILE_NOT_FOUND || rc == ERROR_PATH_NOT_FOUND) return false;
    return rc != ERROR_SUCCESS || name[0] != 0;
  }

  // Changing an IDD's preference recreates all of its current swap chains.
  // Require a fresh, unambiguous physical desktop before the first add.
  template<class IsPhysical>
  bool can_set(uint64_t id, bool configured, const std::vector<DISPLAYCONFIG_PATH_INFO> &paths,
               IsPhysical is_physical) {
    if (!id || configured || paths.empty() || !is_physical(std::bit_cast<LUID>(id))) return false;
    for (const auto &path : paths) {
      const auto &target = path.targetInfo;
      if (!(path.flags & DISPLAYCONFIG_PATH_ACTIVE) || !target.targetAvailable ||
          target.outputTechnology == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_VIRTUAL ||
          target.outputTechnology == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_WIRED ||
          !is_physical(target.adapterId)) return false;
    }
    return true;
  }
}
#endif
