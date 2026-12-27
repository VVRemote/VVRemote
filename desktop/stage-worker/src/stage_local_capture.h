#pragma once

#include "stage_ffmpeg_decoder.h"
#include <atomic>
#include <condition_variable>
#include <cstdint>
#include <deque>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

namespace vibe::stage {

  enum class CaptureVideoCodec : uint8_t {
    H264 = 1,
    Hevc = 2,
    Av1 = 3,
  };

  // Pure helper exposed for unit testing: writes an RGBA buffer as a spec-compliant PNG file.
  bool write_rgba_png_file(const std::string &path, uint32_t width, uint32_t height,
                           const uint8_t *rgba, size_t rgba_size);

  // Off-thread local PNG screenshot exporter and bounded-queue video recorder.
  // Never blocks Thread-0 decode/present: drops excess items under backpressure.
  class StageLocalCapture {
  public:
    static constexpr size_t kMaxScreenshotQueue = 2;
    static constexpr size_t kMaxRecordPacketQueue = 256;

    StageLocalCapture();
    ~StageLocalCapture();

    StageLocalCapture(const StageLocalCapture &) = delete;
    StageLocalCapture &operator=(const StageLocalCapture &) = delete;

    // Enqueues a decoded surface for background PNG export. Returns false if dropped.
    bool enqueue_screenshot(const DecodedVideoSurface &surface, const std::string &output_dir,
                            const std::string &explicit_path = {});

    // Starts/stops off-thread local recording (MKV via libavformat when available, Annex-B fallback).
    bool start_recording(const std::string &output_dir, uint32_t width, uint32_t height,
                         uint32_t fps, CaptureVideoCodec codec);
    void stop_recording();
    [[nodiscard]] bool is_recording() const noexcept { return recording_.load(std::memory_order_acquire); }

    // Non-blocking packet taps from video/audio ingest paths.
    bool enqueue_video_packet(const uint8_t *data, size_t size, uint64_t pts_us, bool keyframe);
    bool enqueue_audio_packet(const uint8_t *data, size_t size, uint64_t pts_us);

    // Flushes pending queued jobs (used by shutdown and unit tests).
    void flush();

    [[nodiscard]] std::string take_notice();
    [[nodiscard]] std::string last_screenshot_path() const;
    [[nodiscard]] std::string last_recording_path() const;
    [[nodiscard]] uint64_t dropped_packets() const noexcept {
      return dropped_packets_.load(std::memory_order_relaxed);
    }

  private:
    struct ScreenshotJob {
      std::string path;
      uint32_t width = 0;
      uint32_t height = 0;
      DecodedSurfaceFormat format = DecodedSurfaceFormat::Yuv420p;
      bool bt709 = true;
      bool full_range = false;
      std::vector<uint8_t> y;
      std::vector<uint8_t> u;
      std::vector<uint8_t> v;
      int y_stride = 0;
      int u_stride = 0;
      int v_stride = 0;
    };

    struct MediaPacketJob {
      bool is_audio = false;
      bool keyframe = false;
      uint64_t pts_us = 0;
      std::vector<uint8_t> payload;
    };

    struct RecorderSession;

    void worker_loop();
    void process_screenshot(const ScreenshotJob &job);
    void open_recorder_locked(const std::string &path, uint32_t width, uint32_t height,
                              uint32_t fps, CaptureVideoCodec codec);
    void write_packet_to_recorder(const MediaPacketJob &pkt);
    void close_recorder();

    mutable std::mutex mu_;
    std::condition_variable cv_;
    std::condition_variable idle_cv_;
    bool stop_ = false;
    bool busy_ = false;

    std::deque<ScreenshotJob> screenshot_queue_;
    std::deque<MediaPacketJob> record_queue_;

    bool pending_rec_open_ = false;
    bool pending_rec_close_ = false;
    std::string pending_rec_path_;
    uint32_t pending_rec_w_ = 0;
    uint32_t pending_rec_h_ = 0;
    uint32_t pending_rec_fps_ = 60;
    CaptureVideoCodec pending_rec_codec_ = CaptureVideoCodec::H264;

    std::atomic<bool> recording_ {false};
    std::atomic<uint64_t> dropped_packets_ {0};
    std::string last_notice_;
    std::string last_screenshot_path_;
    std::string last_recording_path_;

    RecorderSession *recorder_ = nullptr;
    std::thread worker_;
  };

}  // namespace vibe::stage
