#pragma once

#include <cstdint>
#include <functional>
#include <memory>
#include <span>

namespace vibe::audio {
  class HostUplinkMicSink;
}

namespace vibe::host_daemon {
  // A virtual microphone is a paired render/input route, never an ordinary
  // speaker, the default system output or the desktop loopback device.
  [[nodiscard]] bool host_uplink_mic_supported() noexcept;

  class VirtualMicEndpoint {
  public:
    virtual ~VirtualMicEndpoint() = default;
    virtual bool open() = 0;
    // 48 kHz mono s16 samples. Zero indicates backpressure, negative is device loss.
    virtual int writable() = 0;
    virtual bool write(std::span<const int16_t> samples) = 0;
  };

  class HostUplinkMic {
  public:
    using Grant = std::function<uint64_t()>;
    using Lost = std::function<void(uint64_t)>;
    using Factory = std::function<std::unique_ptr<VirtualMicEndpoint>()>;

    HostUplinkMic(audio::HostUplinkMicSink &sink, Grant grant, Lost lost, Factory factory = {});
    ~HostUplinkMic();
    HostUplinkMic(const HostUplinkMic &) = delete;
    HostUplinkMic &operator=(const HostUplinkMic &) = delete;

  private:
    struct Worker;
    std::unique_ptr<Worker> worker_;
  };
}  // namespace vibe::host_daemon
