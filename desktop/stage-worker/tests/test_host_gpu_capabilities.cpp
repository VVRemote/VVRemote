#include "host_gpu_capabilities.h"
#include "host_gpu_upload.h"
#include <atomic>
#include <iostream>

using namespace vibe::host_daemon;
using namespace std::chrono_literals;

#define CHECK(condition) do { if (!(condition)) { std::cerr << "failed: " #condition " at " << __LINE__ << '\n'; return 1; } } while (false)

int main() {
  namespace caps = gpu_capabilities;
  constexpr uint64_t first = 0x100000051ULL, second = 0x200000051ULL;
  HostGpu a {"slot-1", "Twin", first, 0, 0x10de, 42};
  HostGpu b {"slot-2", "Twin", second, 0, 0x10de, 42};
  HostGpu c {"slot-3", "Twin", 53, 0, 0x8086, 42};
  HostGpu d {"slot-4", "Twin", 54, 0, 0x1002, 42};
  HostGpu unsupported {"slot-5", "Twin", 55, 0, 0x1234, 42};
  const caps::Names nvenc {"h264_nvenc", "hevc_nvenc", "av1_nvenc"};
  caps::verified(a, 7, {"libx264", "hevc_amf", "h264_nvenc"});
  CHECK(a.encoders.empty() && !a.codec_mask);
  caps::verified(a, 7, {"h264_nvenc", "hevc_qsv", "av1_mf"});
  CHECK(a.encoders == std::vector<std::string>{"nvenc"} && a.codec_mask == 1);
  caps::verified(c, 3, {"h264_qsv", "hevc_qsv", "av1_qsv"});
  CHECK(c.encoders == std::vector<std::string>{"qsv"} && c.codec_mask == 3);
  caps::verified(d, 7, {"h264_amf", "hevc_amf", "av1_amf"});
  CHECK(d.encoders == std::vector<std::string>{"amd"} && d.codec_mask == 7);

  caps::Cache cache;
  std::atomic_uint probes = 0;
  const auto probe = [&](HostGpus &batch) {
    for (auto &card : batch) {
      ++probes;
      caps::verified(card, card.luid == second ? 3u : 7u, nvenc);
    }
  };
  // The first card was already tested at startup. The failed seed on the
  // second card must not allow it to claim its twin's AV1 capability.
  cache.seed(a, 7, nvenc);
  cache.seed(b, 7, {"h264_nvenc", "hevc_qsv", "av1_nvenc"});
  auto cards = cache.resolve({a,b,unsupported}, true, probe);
  CHECK(probes == 1 && cards[0].codec_mask == 7 && cards[1].codec_mask == 3);
  CHECK(cards[2].encoders.empty() && !cards[2].codec_mask);
  for (int i=0;i<100;++i) {
    cards = cache.resolve({b,a}, false, probe);
    CHECK(cards[0].codec_mask == 3 && cards[1].codec_mask == 7);
  }
  CHECK(probes == 1);
  const auto ambiguous = cache.resolve({a,a}, true, probe);
  CHECK(ambiguous[0].encoders.empty() && ambiguous[1].encoders.empty());

  // Block a cold probe. Concurrent polls must still return the working card
  // and must not queue a second job. Replace the cold card before completion.
  std::promise<void> started, release;
  auto wake = release.get_future().share();
  const auto slow = [&](HostGpus &batch) {
    started.set_value();
    wake.wait_for(2s);
    probe(batch);
  };
  cards = cache.resolve({b,a}, false, slow);
  CHECK(!cards[0].codec_mask && cards[1].codec_mask == 7);
  CHECK(started.get_future().wait_for(2s) == std::future_status::ready);
  b.luid = 73;
  for (int i=0;i<100;++i) {
    cards = cache.resolve({b,a}, false, probe);
    CHECK(!cards[0].codec_mask && cards[1].codec_mask == 7);
  }
  CHECK(probes == 1);
  release.set_value();
  cards = cache.resolve({b,a}, true, probe);
  CHECK(probes == 3 && cards[0].codec_mask == 7 && cards[1].codec_mask == 7);

  // A driver error is not a successful capability check. Repeated settings
  // refreshes must not repeatedly try an unavailable driver either.
  const auto broken = [&](HostGpus &) { ++probes; throw std::runtime_error("probe"); };
  cards = cache.resolve({c}, true, broken);
  CHECK(probes == 4 && cards[0].encoders.empty());
  cards = cache.resolve({c}, false, probe);
  CHECK(probes == 4 && cards[0].encoders.empty());
  CHECK(cache.resolve({}, true, probe).empty());
#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
  // Exercise real encoders on private CPU pixels. Even a single-GPU host
  // must reject a different requested LUID without trying a default backend.
  for (const auto &card : capable_host_gpus(true)) {
    if (!card.supports("auto")) continue;
    HostEncoderSettings settings;
    settings.adapter_luid = card.luid;
    settings.adapter_vendor = card.encoders.front();
    const auto offer = HostVideoEncoder::probe_support(settings);
    CHECK(offer.codecs == card.codec_mask && !offer.software_codecs && !offer.cpu_input_codecs);
    HostGpuUpload upload;
    CapturedDesktopFrame pattern {};
    pattern.width = 1280;
    pattern.height = 720;
    pattern.stride_bytes = pattern.width * 4;
    pattern.bgra_pixels.resize(pattern.stride_bytes * pattern.height, 127);
    auto input = upload.input(pattern, card.luid);
    CHECK(input && input->gpu_bgra && !pattern.gpu_bgra);
    for (unsigned codec : {1U,2U,3U}) {
      if (!(offer.codecs & (1u << (codec-1)))) continue;
      HostVideoEncoder encoder;
      EncodedAccessUnit au;
      auto wrong = settings;
      wrong.adapter_luid ^= 1ull << 32;
      if (!wrong.adapter_luid) ++wrong.adapter_luid;
      CHECK(!encoder.configure(1280,720,60,10000,false,input,codec,wrong));
      CHECK(!encoder.configure(1280,720,60,10000,false,&pattern,codec,settings));
      CHECK(encoder.configure(1280,720,60,10000,false,input,codec,settings));
      CHECK(encoder.uses_gpu_input() && encoder.adapter_luid() == card.luid);
      CHECK(encoder.encode_bgra_frame(*input,au) && au.is_keyframe);
      CHECK(!encoder.configure(1280,720,60,10000,false,input,codec,wrong));
      CHECK(encoder.adapter_luid() == card.luid);
      std::cout << "Verified pinned " << encoder.active_encoder_name() << " on " << card.name << '\n';
    }
  }
#endif
  std::cout << "Per-adapter capability verification, cache reuse and hotplug passed\n";
}
