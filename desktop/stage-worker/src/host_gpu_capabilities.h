#pragma once

#include "host_gpu_catalog.h"
#include <array>
#include <future>
#include <string_view>
#include <utility>
#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
#include "host_d3d11_probe.h"
#endif

namespace vibe::host_daemon {
  namespace gpu_capabilities {
    using Names = std::array<std::string, 3>;

    // PCI IDs only narrow the candidates. Capability evidence must come
    // from an actual D3D11 encode and independent refresh on this adapter.
    inline std::string_view candidate(uint32_t vendor) noexcept {
      switch (vendor) {
        case 0x10de: return "nvenc";
        case 0x8086: return "qsv";
        case 0x1002: return "amd";
        default: return {};
      }
    }

    inline void verified(HostGpu &gpu, uint32_t mask, const Names &names) {
      gpu.encoders.clear();
      gpu.codec_mask = 0;
      const auto vendor = candidate(gpu.vendor_id);
      if (!gpu.luid || gpu.key.empty() || vendor.empty()) return;
      const auto suffix = vendor == "amd" ? "amf" : vendor;
      constexpr std::array<std::string_view, 3> codecs {"h264", "hevc", "av1"};
      for (unsigned i = 0; i < names.size(); ++i) {
        const std::string_view name = names[i];
        const auto split = name.find('_');
        if ((mask & (1u << i)) && split != name.npos && name.substr(0, split) == codecs[i] &&
            name.substr(split + 1) == suffix) gpu.codec_mask |= 1u << i;
      }
      if (gpu.codec_mask) gpu.encoders.emplace_back(vendor);
    }

    inline bool same(const HostGpu &a, const HostGpu &b) noexcept {
      return a.luid == b.luid && a.key == b.key && a.vendor_id == b.vendor_id && a.device_id == b.device_id;
    }

    class Cache {
      using Clock = std::chrono::steady_clock;
      struct Entry {
        HostGpu gpu;
        Clock::time_point retry;
      };
      std::mutex lock_;
      std::vector<Entry> ready_;
      // A single owned worker. No detached callbacks can use the cache
      // after shutdown, and settings readers never wait on the GPU driver.
      std::shared_future<HostGpus> pending_;

      void remember(const HostGpu &gpu) {
        const auto retry = gpu.codec_mask ? Clock::time_point::max() : Clock::now() + std::chrono::minutes(1);
        for (auto &r : ready_) {
          if (!same(r.gpu, gpu)) continue;
          if (gpu.codec_mask || !r.gpu.codec_mask) r = {gpu, retry};
          return;
        }
        ready_.push_back({gpu, retry});
      }

    public:
      void seed(HostGpu gpu, uint32_t mask, const Names &names) {
        verified(gpu, mask, names);
        if (!gpu.codec_mask || gpu.codec_mask != mask) return;
        std::lock_guard guard(lock_);
        remember(gpu);
      }

      template<class Probe>
      HostGpus resolve(HostGpus cards, bool warm, Probe probe) {
        using namespace std::chrono_literals;
        unsigned waits = 0;
        for (;;) {
          std::unique_lock guard(lock_);
          if (pending_.valid() && pending_.wait_for(0s) == std::future_status::ready) {
            auto done = std::exchange(pending_, {});
            for (const auto &gpu : done.get()) remember(gpu);
          }
          const auto now = Clock::now();
          std::erase_if(ready_, [&](const auto &item) {
            return now >= item.retry || std::none_of(cards.begin(), cards.end(),
              [&](const auto &gpu) { return same(item.gpu, gpu); });
          });
          HostGpus missing;
          for (auto &gpu : cards) {
            gpu.encoders.clear();
            gpu.codec_mask = 0;
            if (!gpu.luid || candidate(gpu.vendor_id).empty() || !find_gpu(cards, gpu.key)) continue;
            auto entry = std::find_if(ready_.begin(), ready_.end(),
              [&](const auto &item) { return same(gpu, item.gpu); });
            if (entry == ready_.end()) missing.push_back(gpu);
            else {
              gpu.codec_mask = entry->gpu.codec_mask;
              gpu.encoders = entry->gpu.encoders;
            }
          }
          // At most join the previous enumeration and one batch for the
          // current topology. Do not chase repeated hotplugs at startup.
          if (missing.empty() || waits >= 2) return cards;
          if (!pending_.valid()) {
            try {
              pending_ = std::async(std::launch::async, [batch = missing, probe]() mutable {
                try {
                  probe(batch);
                } catch (const std::exception &) {
                  // Keep the verified subset on a failed driver probe.
                }
                return std::move(batch);
              }).share();
            } catch (const std::system_error &) {
              for (const auto &gpu : missing) remember(gpu);
              return cards;
            }
          }
          if (!warm) return cards;
          auto job = pending_;
          guard.unlock();
          ++waits;
          job.wait();
        }
      }
    };

#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
    inline Cache &cache() {
      static Cache instance;
      return instance;
    }

    inline void probe_cards(HostGpus &cards) {
      const auto adapters = render_adapter::enumerate();
      for (auto &gpu : cards) {
        const auto adapter = std::find_if(adapters.begin(), adapters.end(),
          [&](const auto &a) { return a.id == gpu.luid; });
        if (adapter == adapters.end()) continue;
        DXGI_ADAPTER_DESC1 desc {};
        if (FAILED(adapter->adapter->GetDesc1(&desc)) || gpu_key(desc) != gpu.key) continue;
        HostEncoderSettings settings;
        settings.vendor = candidate(gpu.vendor_id);
        settings.adapter_luid = gpu.luid;
        settings.adapter_vendor = settings.vendor;
        Names names {};
        const auto caps = render_adapter::probe_device(*adapter, 7u, settings, &names);
        verified(gpu, caps.codecs, names);
      }
    }
#endif
  }

  inline void seed_verified_gpu(uint64_t luid, uint32_t mask, const gpu_capabilities::Names &names) {
#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
    if (!luid || !mask) return;
    for (const auto &gpu : host_gpus()) {
      if (gpu.luid == luid) {
        gpu_capabilities::cache().seed(gpu, mask, names);
        return;
      }
    }
#else
    (void)luid; (void)mask; (void)names;
#endif
  }

  // Only startup and an explicit selection may synchronously wait for a
  // cold probe. Hotplug invalidates that card without discarding its peers.
  inline HostGpus capable_host_gpus(bool warm = false) {
#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
    return gpu_capabilities::cache().resolve(host_gpus(warm), warm, gpu_capabilities::probe_cards);
#else
    (void)warm;
    return {};
#endif
  }
}
