#include "host_uplink_mic.h"
#include "src/vibe_quic/vsp_uplink_mic_decoder.h"

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <mutex>
#include <thread>
#include <vector>

namespace {
  using namespace std::chrono_literals;
  using namespace vibe::host_daemon;
  using namespace vibe::audio;

  void require(bool value, const char *why) {
    if (!value) {
      std::fprintf(stderr, "FAIL: %s\\n", why);
      std::exit(1);
    }
  }

  template<class F> void eventually(F predicate, const char *why) {
    const auto until = std::chrono::steady_clock::now() + 2s;
    while (!predicate()) {
      require(std::chrono::steady_clock::now() < until, why);
      std::this_thread::sleep_for(2ms);
    }
  }

  vibe::quic::UplinkMicPacket voice(uint64_t session, uint16_t sequence, int16_t value) {
    vibe::quic::UplinkMicPacket packet;
    packet.session_id = session;
    packet.info.flags = VSP_MIC_FLAG_CODEC_G711_VM;
    packet.info.mic_seq = sequence;
    packet.opus_payload.assign(kVmEnvelopeBytes, linear16_to_mulaw(value));
    packet.opus_payload[0] = 'V';
    packet.opus_payload[1] = 'M';
    packet.opus_payload[2] = 0xE0;
    packet.opus_payload[3] = 1;
    return packet;
  }

  struct Trace {
    std::atomic<uint64_t> grant {0}, lost {0};
    std::atomic<int> open {0}, closed {0}, space {120};
    std::atomic<bool> revoke_on_open {false};
    std::mutex mutex;
    std::vector<int16_t> received;

    std::vector<int16_t> samples() {
      std::lock_guard lock(mutex);
      return received;
    }
  };

  // No enumeration, native audio device, capture API or speaker in this test.
  struct MockCable final : VirtualMicEndpoint {
    Trace &trace;
    explicit MockCable(Trace &t): trace(t) {}
    ~MockCable() override { ++trace.closed; }
    bool open() override {
      ++trace.open;
      if (trace.revoke_on_open) trace.grant = 0;
      return true;
    }
    int writable() override { return trace.space.load(); }
    bool write(std::span<const int16_t> pcm) override {
      std::lock_guard lock(trace.mutex);
      trace.received.insert(trace.received.end(), pcm.begin(), pcm.end());
      return true;
    }
  };
}

int main() {
  Trace trace;
  HostUplinkMicSink sink;
  {
    HostUplinkMic mic(sink, [&] { return trace.grant.load(); },
      [&](uint64_t session) { trace.lost = session; trace.grant = 0; },
      [&] { return std::make_unique<MockCable>(trace); });
    require(sink.ingest_packet(voice(1, 1, 6000)), "decode synthetic VM");
    eventually([&] { return sink.buffered_samples_48khz() == 0; }, "ungranted PCM discarded");
    require(trace.open == 0 && trace.samples().empty(), "ungranted device kept closed");

    trace.grant = 2;
    auto invalid = voice(2, 1, 1000);
    invalid.opus_payload.pop_back();
    require(!sink.ingest_packet(invalid) && trace.open == 0, "malformed envelope cannot start audio");
    require(sink.ingest_packet(voice(2, 1, 6000)), "granted synthetic VM");
    eventually([&] { return trace.samples().size() == 480; }, "short writes drain all mono PCM");
    auto samples = trace.samples();
    const auto decoded = mulaw_to_linear16(linear16_to_mulaw(6000));
    require(std::all_of(samples.begin(), samples.end(), [&](auto v) { return v == decoded; }),
            "endpoint received exact 48 kHz mono waveform");

    trace.space = 0;
    require(sink.ingest_packet(voice(2, 2, 9000)), "pending old session");
    trace.grant = 3;
    require(sink.ingest_packet(voice(3, 3, -6000)), "new session");
    trace.space = 480;
    eventually([&] { return trace.samples().size() == 960; }, "new session delivered");
    samples = trace.samples();
    require(std::all_of(samples.begin() + 480, samples.end(), [&](auto v) { return v == -decoded; }),
            "no stale PCM or interpolation from previous session");
    trace.grant = 0;
    eventually([&] { return trace.closed == trace.open; }, "revoke closes device without another packet");

    trace.revoke_on_open = true;
    trace.grant = 4;
    require(sink.ingest_packet(voice(4, 1, 6000)), "queued before revoke");
    eventually([&] { return !trace.grant && trace.closed == trace.open; }, "device closed after late revoke");
    require(trace.samples().size() == 960, "no audio during permission change");

    trace.revoke_on_open = false;
    trace.grant = 5;
    trace.space = -1;
    require(sink.ingest_packet(voice(5, 1, 6000)), "device failure packet");
    eventually([&] { return trace.lost == 5 && trace.closed == trace.open; }, "withdraw unavailable route");
    require(trace.samples().size() == 960, "no fallback after device loss");
  }
  require(trace.closed == trace.open, "all devices closed");

  HostUplinkMicSink slow;
  for (uint16_t i = 0; i < 10; ++i) require(slow.ingest_packet(voice(7, i, 1000)), "backlog");
  std::array<int16_t, 480> pcm {};
  require(slow.pop_pcm_48khz(pcm, 8) == 0, "old audio inaccessible to another grant");
  require(slow.pop_pcm_48khz(pcm, 7) == 480 && slow.buffered_samples_48khz() == 2400,
          "never replay a backlog older than 60 ms");
  return 0;
}
