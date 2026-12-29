#pragma once

#include <algorithm>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <mutex>
#include <string>
#include <string_view>
#include <vector>

#if defined(_WIN32)
#include "win_render_adapter.h"
#endif

namespace vibe::host_daemon {
  struct HostGpu {
    std::string key, name;
    uint64_t luid = 0, dedicated_mb = 0;
    uint32_t vendor_id = 0, device_id = 0;
    std::vector<std::string> encoders {};
    uint32_t codec_mask = 0;
    std::string slot {};

    bool supports(std::string_view vendor) const {
      return luid && codec_mask && !encoders.empty() && (vendor == "auto" ||
        std::find(encoders.begin(), encoders.end(), vendor) != encoders.end());
    }
  };
  using HostGpus = std::vector<HostGpu>;

  inline const HostGpu *find_gpu(const HostGpus &gpus, const std::string &key) {
    if (key.empty() || key == "auto") return nullptr;
    const HostGpu *found = nullptr;
    for (const auto &gpu : gpus) {
      if (gpu.key != key) continue;
      if (found) return nullptr; // Duplicate device addresses cannot identify a card.
      found = &gpu;
    }
    return found;
  }

  inline uint64_t preferred_render_gpu(const HostGpus &gpus, const std::string &key, uint64_t automatic) {
    if (const auto *gpu = find_gpu(gpus, key)) return gpu->luid;
    return automatic;
  }

#if defined(_WIN32)
  // LUIDs are valid only until reboot. Locate identical models by PCI slot,
  // never by DXGI enumeration order, display name, or a device serial number.
  inline std::string gpu_key(const DXGI_ADAPTER_DESC1 &desc, std::string *slot = nullptr) {
    char text[96] {};
    std::snprintf(text, sizeof(text), "gpu-%04x-%04x-%08x", desc.VendorId, desc.DeviceId, desc.SubSysId);
    std::string key = text;
#if defined(_MSC_VER) && __has_include(<d3dkmthk.h>)
    D3DKMT_OPENADAPTERFROMLUID adapter {};
    adapter.AdapterLuid = desc.AdapterLuid;
    if (D3DKMTOpenAdapterFromLuid(&adapter) >= 0) {
      D3DKMT_ADAPTERADDRESS addr {};
      D3DKMT_QUERYADAPTERINFO info {};
      info.hAdapter = adapter.hAdapter;
      info.Type = KMTQAITYPE_ADAPTERADDRESS;
      info.pPrivateDriverData = &addr;
      info.PrivateDriverDataSize = sizeof(addr);
      const auto status = D3DKMTQueryAdapterInfo(&info);
      D3DKMT_CLOSEADAPTER close {};
      close.hAdapter = adapter.hAdapter;
      D3DKMTCloseAdapter(&close);
      if (status >= 0) {
        std::snprintf(text, sizeof(text), "-%x-%x-%x", addr.BusNumber, addr.DeviceNumber, addr.FunctionNumber);
        key += text;
        if (slot && addr.BusNumber <= 255 && addr.DeviceNumber <= 31 && addr.FunctionNumber <= 7) {
          std::snprintf(text,sizeof(text),"PCI %02x:%02x.%x",addr.BusNumber,addr.DeviceNumber,addr.FunctionNumber);
          *slot = text;
        }
      }
    }
#endif
    return key;
  }
#endif

  inline HostGpus enumerate_host_gpus() {
    HostGpus gpus;
#if defined(_WIN32)
    for (const auto &gpu : render_adapter::enumerate()) {
      DXGI_ADAPTER_DESC1 desc {};
      if (FAILED(gpu.adapter->GetDesc1(&desc))) continue;
      desc.Description[127] = 0;
      char name[512] {};
      if (WideCharToMultiByte(CP_UTF8, 0, desc.Description, -1, name, sizeof(name), nullptr, nullptr) <= 1) continue;
      std::string slot;
      auto key = gpu_key(desc,&slot);
      gpus.push_back({key, name, gpu.id, desc.DedicatedVideoMemory >> 20, desc.VendorId, desc.DeviceId});
      gpus.back().slot = std::move(slot);
    }
    std::sort(gpus.begin(), gpus.end(), [](const auto &a, const auto &b) { return a.key < b.key; });
    for (size_t i = gpus.size(); i-- > 0;) {
      const auto same = std::count_if(gpus.begin(), gpus.begin() + i, [&](const auto &g) {
        return g.name == gpus[i].name;
      });
      if (same) gpus[i].name += " (" + std::to_string(same + 1) + ")";
    }
#endif
    return gpus;
  }

  // Settings are polled by the workbench. Avoid re-enumerating every
  // adapter on each refresh. Revalidate a manual choice at session start.
  inline HostGpus host_gpus(bool refresh = false) {
    using Clock = std::chrono::steady_clock;
    static std::mutex lock;
    static HostGpus cached;
    static Clock::time_point until;
    std::lock_guard guard(lock);
    if (refresh || Clock::now() >= until) {
      cached = enumerate_host_gpus();
      until = Clock::now() + std::chrono::seconds(5);
    }
    return cached;
  }
}
