/**
 * @file src/vibe_telemetry/vibe_e2e_observability.h
 * @brief Zero-cost-when-off Host 4-Stage Capture/Queue/Encode/Pacer Timing Probe Gate for VSP/1 v1.2 (< 120 lines).
 *
 * `0x08` (`DGRAM_TIMING_PROBE`) 4-Stage End-to-End Correlation:
 *  - When `enabled == false` (default `kDefaultVspWireE2eTimestamps = false`), `should_probe_frame()`
 *    executes a single relaxed atomic load, emitting **0 wire bytes** and performing **0 clock syscalls**.
 *  - When enabled (`sample_interval_frames` in `[1..120]`), `stream.cpp` samples 4 contiguous host
 *    monotonic intervals right before `on_encoded_video_access_unit()` dispatches the access unit:
 *      1. `capture_dur_us`: `[capture_timestamp -> host_processing_timestamp]` (GPU capture & CSC)
 *      2. `encode_queue_us`: `[host_processing_timestamp -> encode_start_timestamp]` (encoder queue wait)
 *      3. `encode_dur_us`: `[encode_start_timestamp -> packet_enqueue_timestamp]` (HW ASIC encode time)
 *      4. `pacer_hold_us`: `[packet_enqueue_timestamp -> vsp_dispatch_tp]` (`host_pacer_hold_us` at offset 16
 *         of `VibeCE2eDiagnostic`, `48 B` C-ABI)
 *  - `vibe-quic-core` transmits these 4 stage durations in a detached `32 B` `0x08` datagram keyed by
 *    `(track_id, frame_id)` at end-of-frame so the client correlates host pipeline delay against QUIC
 *    one-way network delay, RS-FEC / TrackDecodeOrderGate reassembly hold, and SurfaceFlinger present time
 *    without inflating `24 B` per-shard video headers.
 */
#pragma once

#include <atomic>
#include <chrono>
#include <cstdint>

namespace vibe::telemetry {

  struct HostFrameStageTimings {
    uint32_t capture_dur_us = 0;
    uint32_t encode_queue_us = 0;
    uint32_t encode_dur_us = 0;
    uint32_t pacer_hold_us = 0;
    bool sampled = false;
  };

  class HostObservabilityGate {
  public:
    static HostObservabilityGate &instance() noexcept {
      static HostObservabilityGate g;
      return g;
    }

    void configure(bool enable_wire_timestamps, uint32_t sample_interval_frames = 1) noexcept {
      sample_interval_.store(sample_interval_frames > 0 ? sample_interval_frames : 1U, std::memory_order_relaxed);
      enabled_.store(enable_wire_timestamps, std::memory_order_release);
    }

    [[nodiscard]] bool is_enabled() const noexcept {
      return enabled_.load(std::memory_order_relaxed);
    }

    [[nodiscard]] uint32_t sample_interval() const noexcept {
      return sample_interval_.load(std::memory_order_relaxed);
    }

    [[nodiscard]] bool should_probe_frame(uint32_t frame_id) const noexcept {
      if (!enabled_.load(std::memory_order_relaxed)) {
        return false;
      }
      const uint32_t interval = sample_interval_.load(std::memory_order_relaxed);
      return interval <= 1U || (frame_id % interval) == 0U;
    }

    [[nodiscard]] static uint64_t now_steady_us_if(bool active) noexcept {
      if (!active) {
        return 0ULL;
      }
      const auto now = std::chrono::steady_clock::now().time_since_epoch();
      return static_cast<uint64_t>(std::chrono::duration_cast<std::chrono::microseconds>(now).count());
    }

    [[nodiscard]] static HostFrameStageTimings compute_timings(
      bool active,
      uint64_t capture_start_us,
      uint64_t capture_done_us,
      uint64_t encode_start_us,
      uint64_t encode_done_us,
      uint64_t pacer_send_us
    ) noexcept {
      if (!active) {
        return {};
      }
      HostFrameStageTimings out;
      out.sampled = true;
      out.capture_dur_us = static_cast<uint32_t>(
        capture_done_us > capture_start_us ? (capture_done_us - capture_start_us) : 0ULL
      );
      out.encode_queue_us = static_cast<uint32_t>(
        encode_start_us > capture_done_us ? (encode_start_us - capture_done_us) : 0ULL
      );
      out.encode_dur_us = static_cast<uint32_t>(
        encode_done_us > encode_start_us ? (encode_done_us - encode_start_us) : 0ULL
      );
      out.pacer_hold_us = static_cast<uint32_t>(
        pacer_send_us > encode_done_us ? (pacer_send_us - encode_done_us) : 0ULL
      );
      return out;
    }

  private:
    std::atomic<bool> enabled_ {false};
    std::atomic<uint32_t> sample_interval_ {1U};
  };

}  // namespace vibe::telemetry
