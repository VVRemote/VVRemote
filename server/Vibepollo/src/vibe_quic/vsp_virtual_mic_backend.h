/**
 * @file src/vibe_quic/vsp_virtual_mic_backend.h
 * @brief Cross-platform virtual microphone output interface and asynchronous playback drainer
 *        consuming decoded 48 kHz mono int16_t PCM frames from `HostUplinkMicSink`.
 */
#pragma once

#include <array>
#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstddef>
#include <cstdint>
#include <functional>
#include <memory>
#include <mutex>
#include <span>
#include <string>
#include <thread>

#include "vsp_uplink_mic_decoder.h"

namespace vibe::audio {

  inline constexpr const char *kLinuxVirtualMicSinkName = "vvremote_virtual_mic_sink";
  inline constexpr const char *kLinuxVirtualMicSourceName = "vvremote_virtual_mic";
  inline constexpr std::size_t kVirtualMicDrainChunkSamples = 480U;  // 10 ms @ 48 kHz mono

  struct VirtualMicConfig {
    std::string preferred_device_name;
    uint32_t sample_rate_hz = 48000U;
    uint16_t channels = 1U;
  };

  struct VirtualMicStatus {
    bool ready = false;
    std::string backend_name {"none"};
    std::string device_name;
    std::string device_id;
    std::string last_error;
  };

  class IVirtualMicBackend {
  public:
    virtual ~IVirtualMicBackend() = default;

    virtual bool open(const VirtualMicConfig &cfg) noexcept = 0;
    virtual void close() noexcept = 0;
    [[nodiscard]] virtual bool is_ready() const noexcept = 0;
    [[nodiscard]] virtual VirtualMicStatus status() const noexcept = 0;
    virtual bool write_pcm_48khz_mono(std::span<const int16_t> pcm) noexcept = 0;
    virtual void flush_silence() noexcept {}
  };

  /// Tracks the OS endpoint ID (or PulseAudio sink name / CoreAudio UID) currently owned by
  /// the virtual microphone backend so downlink host-audio capture excludes it (preventing
  /// audio feedback loops).
  namespace detail {
    inline std::mutex &active_virtual_mic_id_mutex() noexcept {
      static std::mutex mu;
      return mu;
    }
    inline std::string &active_virtual_mic_id_storage() noexcept {
      static std::string id;
      return id;
    }
  }  // namespace detail

  [[nodiscard]] inline std::string active_virtual_mic_device_id() noexcept {
    std::lock_guard<std::mutex> lk(detail::active_virtual_mic_id_mutex());
    return detail::active_virtual_mic_id_storage();
  }

  inline void set_active_virtual_mic_device_id(std::string device_id) noexcept {
    std::lock_guard<std::mutex> lk(detail::active_virtual_mic_id_mutex());
    detail::active_virtual_mic_id_storage() = std::move(device_id);
  }

  /// Creates the platform-native virtual microphone backend (Linux PulseAudio/PipeWire,
  /// Windows WASAPI render to a loopback endpoint, macOS CoreAudio HAL output to a loopback
  /// device). Returns a fail-closed backend when the platform or driver is unavailable.
  [[nodiscard]] std::shared_ptr<IVirtualMicBackend> create_platform_virtual_mic_backend();

  /// Dedicated asynchronous playback pump draining `HostUplinkMicSink::pop_pcm_48khz` into an
  /// `IVirtualMicBackend` off the QUIC transport/input thread.
  class VirtualMicPlaybackPump {
  public:
    VirtualMicPlaybackPump() = default;
    ~VirtualMicPlaybackPump() {
      stop();
    }

    VirtualMicPlaybackPump(const VirtualMicPlaybackPump &) = delete;
    VirtualMicPlaybackPump &operator=(const VirtualMicPlaybackPump &) = delete;

    bool start(
      HostUplinkMicSink *sink,
      std::shared_ptr<IVirtualMicBackend> backend,
      const VirtualMicConfig &cfg = {}
    ) noexcept {
      stop();
      if (sink == nullptr) {
        return false;
      }
      if (!backend) {
        backend = create_platform_virtual_mic_backend();
      }
      if (!backend) {
        return false;
      }
      if (!backend->open(cfg)) {
        std::lock_guard<std::mutex> lk(state_mutex_);
        last_status_ = backend->status();
        last_status_.ready = false;
        return false;
      }
      {
        std::lock_guard<std::mutex> lk(state_mutex_);
        sink_ = sink;
        backend_ = std::move(backend);
        last_status_ = backend_->status();
        ready_.store(backend_->is_ready(), std::memory_order_release);
        stop_requested_.store(false, std::memory_order_release);
        samples_written_.store(0U, std::memory_order_relaxed);
        write_errors_.store(0U, std::memory_order_relaxed);
        wake_seq_.store(0U, std::memory_order_relaxed);
        active_session_id_.store(0U, std::memory_order_release);
      }
      if (!ready_.load(std::memory_order_acquire)) {
        stop();
        return false;
      }
      worker_ = std::thread([this]() { run_loop(); });
      return true;
    }

    void stop() noexcept {
      stop_requested_.store(true, std::memory_order_release);
      ready_.store(false, std::memory_order_release);
      {
        std::lock_guard<std::mutex> lk(wake_mutex_);
        wake_seq_.fetch_add(1U, std::memory_order_acq_rel);
      }
      wake_cv_.notify_all();
      if (worker_.joinable()) {
        worker_.join();
      }
      std::shared_ptr<IVirtualMicBackend> to_close;
      {
        std::lock_guard<std::mutex> lk(state_mutex_);
        to_close = std::move(backend_);
        sink_ = nullptr;
        last_status_.ready = false;
      }
      if (to_close) {
        to_close->close();
      }
    }

    void notify_samples_ready(uint64_t session_id = 0U) noexcept {
      if (!ready_.load(std::memory_order_acquire)) {
        return;
      }
      active_session_id_.store(session_id, std::memory_order_release);
      {
        std::lock_guard<std::mutex> lk(wake_mutex_);
        wake_seq_.fetch_add(1U, std::memory_order_acq_rel);
      }
      wake_cv_.notify_one();
    }

    void on_client_disconnected() noexcept {
      active_session_id_.store(0U, std::memory_order_release);
      std::shared_ptr<IVirtualMicBackend> b;
      {
        std::lock_guard<std::mutex> lk(state_mutex_);
        b = backend_;
      }
      if (b) {
        b->flush_silence();
      }
    }

    [[nodiscard]] bool is_ready() const noexcept {
      return ready_.load(std::memory_order_acquire);
    }

    [[nodiscard]] VirtualMicStatus status() const noexcept {
      std::lock_guard<std::mutex> lk(state_mutex_);
      if (backend_) {
        VirtualMicStatus s = backend_->status();
        s.ready = ready_.load(std::memory_order_acquire) && s.ready;
        return s;
      }
      return last_status_;
    }

    [[nodiscard]] uint64_t samples_written() const noexcept {
      return samples_written_.load(std::memory_order_relaxed);
    }

    [[nodiscard]] uint64_t write_errors() const noexcept {
      return write_errors_.load(std::memory_order_relaxed);
    }

  private:
    void run_loop() noexcept {
      std::array<int16_t, kVirtualMicDrainChunkSamples> pcm_buf {};
      uint64_t observed_seq = 0U;

      while (!stop_requested_.load(std::memory_order_acquire)) {
        HostUplinkMicSink *sink = nullptr;
        std::shared_ptr<IVirtualMicBackend> backend;
        {
          std::lock_guard<std::mutex> lk(state_mutex_);
          sink = sink_;
          backend = backend_;
        }
        if (sink == nullptr || !backend || !backend->is_ready()) {
          ready_.store(false, std::memory_order_release);
          break;
        }

        bool drained_any = false;
        while (!stop_requested_.load(std::memory_order_acquire)) {
          const uint64_t sid = active_session_id_.load(std::memory_order_acquire);
          const std::size_t n = sink->pop_pcm_48khz(pcm_buf, sid);
          if (n == 0U) {
            break;
          }
          drained_any = true;
          if (backend->write_pcm_48khz_mono(std::span<const int16_t>(pcm_buf.data(), n))) {
            samples_written_.fetch_add(n, std::memory_order_relaxed);
          } else {
            write_errors_.fetch_add(1U, std::memory_order_relaxed);
            if (!backend->is_ready()) {
              ready_.store(false, std::memory_order_release);
              std::lock_guard<std::mutex> lk(state_mutex_);
              last_status_ = backend->status();
              last_status_.ready = false;
              return;
            }
          }
        }

        if (!drained_any && !stop_requested_.load(std::memory_order_acquire)) {
          std::unique_lock<std::mutex> lk(wake_mutex_);
          wake_cv_.wait_for(lk, std::chrono::milliseconds(10), [&]() {
            return stop_requested_.load(std::memory_order_acquire) ||
                   wake_seq_.load(std::memory_order_acquire) != observed_seq;
          });
          observed_seq = wake_seq_.load(std::memory_order_acquire);
        }
      }
    }

    mutable std::mutex state_mutex_;
    HostUplinkMicSink *sink_ = nullptr;
    std::shared_ptr<IVirtualMicBackend> backend_;
    VirtualMicStatus last_status_ {};

    std::mutex wake_mutex_;
    std::condition_variable wake_cv_;
    std::atomic<uint64_t> wake_seq_ {0U};
    std::atomic<uint64_t> active_session_id_ {0U};
    std::atomic<bool> stop_requested_ {true};
    std::atomic<bool> ready_ {false};
    std::atomic<uint64_t> samples_written_ {0U};
    std::atomic<uint64_t> write_errors_ {0U};
    std::thread worker_;
  };

}  // namespace vibe::audio
