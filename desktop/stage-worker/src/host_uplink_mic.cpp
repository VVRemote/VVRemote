#include "host_uplink_mic.h"

#include "src/vibe_quic/vsp_uplink_mic_decoder.h"

#include <array>
#include <chrono>
#include <condition_variable>
#include <mutex>
#include <thread>
#include <utility>

#if defined(_WIN32)
  #include "host_uplink_mic_win.h"
#elif defined(__APPLE__)
  #include "host_uplink_mic_mac.h"
#elif defined(VIBE_HAS_PULSE)
  #include "host_uplink_mic_pulse.h"
#endif

namespace vibe::host_daemon {
  namespace {
    std::unique_ptr<VirtualMicEndpoint> endpoint() {
#if defined(_WIN32) || defined(__APPLE__) || defined(VIBE_HAS_PULSE)
      return std::make_unique<PlatformMicEndpoint>();
#else
      return {};
#endif
    }
  }  // namespace

  bool host_uplink_mic_supported() noexcept {
    try {
      auto device = endpoint();
      // Validate the dedicated route without starting playback or recording.
      return device && device->open();
    } catch (...) {
      return false;
    }
  }

  // Device APIs can block. The input pump signals only a session number.
  // PCM stays in the bounded decoder ring until the device is writable.
  struct HostUplinkMic::Worker {
    struct Signal {
      std::mutex mutex;
      std::condition_variable cv;
      uint64_t pending = 0;
      bool stop = false;
    };

    audio::HostUplinkMicSink &sink;
    Grant grant;
    Lost lost;
    Factory factory;
    std::shared_ptr<Signal> signal = std::make_shared<Signal>();
    std::thread thread;

    Worker(audio::HostUplinkMicSink &s, Grant g, Lost l, Factory f):
        sink(s),
        grant(std::move(g)),
        lost(std::move(l)),
        factory(f ? std::move(f) : Factory(endpoint)) {
      sink.set_frame_consumer([wake = signal](const audio::DecodedUplinkMicFrame &frame) {
        if (!frame.session_id || !frame.pcm_48k_count) {
          return;
        }
        std::lock_guard lock(wake->mutex);
        wake->pending = frame.session_id;
        wake->cv.notify_one();
      });
      thread = std::thread([this] {
        run();
      });
    }

    ~Worker() {
      sink.set_frame_consumer({});
      {
        std::lock_guard lock(signal->mutex);
        signal->stop = true;
        signal->cv.notify_one();
      }
      thread.join();
    }

    void run() {
      using namespace std::chrono_literals;
      using Clock = std::chrono::steady_clock;
      std::unique_ptr<VirtualMicEndpoint> device;
      uint64_t session = 0;
      auto last = Clock::now();
      std::array<int16_t, 480> pcm {};
      auto close = [&] {
        device.reset();
        if (session) {
          sink.discard_session(session);
        }
        session = 0;
      };
      for (;;) {
        uint64_t pending;
        {
          std::unique_lock lock(signal->mutex);
          auto ready = [&] {
            return signal->stop || signal->pending;
          };
          if (device) {
            signal->cv.wait_for(lock, 5ms, ready);
          } else {
            signal->cv.wait(lock, ready);
          }
          if (signal->stop) {
            break;
          }
          pending = std::exchange(signal->pending, 0);
        }
        if (pending && pending != session) {
          close();
        }
        if (pending) {
          session = pending;
          last = Clock::now();
        }
        if (!session || grant() != session || Clock::now() - last > 250ms) {
          close();
          continue;
        }
        const auto fail = [&] {
          if (lost && grant() == session) {
            lost(session);
          }
          close();
        };
        try {
          if (!device) {
            device = factory();
            if (!device || !device->open()) {
              fail();
              continue;
            }
          }
          const int space = device->writable();
          if (space < 0) {
            fail();
            continue;
          }
          const auto capacity = std::min<std::size_t>(space, pcm.size());
          const auto n = sink.pop_pcm_48khz(std::span(pcm).first(capacity), session);
          if (!n) {
            continue;
          }
          // Opening a device or polling its writable size may span a revoke.
          if (grant() != session) {
            close();
          } else if (!device->write(std::span(pcm).first(n))) {
            fail();
          }
        } catch (...) {
          fail();
        }
      }
      close();
    }
  };

  HostUplinkMic::HostUplinkMic(audio::HostUplinkMicSink &sink, Grant grant, Lost lost, Factory factory):
      worker_(std::make_unique<Worker>(sink, std::move(grant), std::move(lost), std::move(factory))) {}

  HostUplinkMic::~HostUplinkMic() = default;
}  // namespace vibe::host_daemon
