#pragma once

#include "stage_ffmpeg_decoder.h"

#include <atomic>
#include <condition_variable>
#include <cstdint>
#include <deque>
#include <memory>
#include <mutex>
#include <optional>
#include <string>
#include <thread>
#include <vector>

namespace vibe::stage {

  enum class CaptureVideoCodec : uint8_t { H264 = 1, Hevc = 2, Av1 = 3 };

  struct CaptureNotice {
    enum class Kind { None, ScreenshotSaved, ScreenshotFailed, RecordingSaved, RecordingFailed, RecordingCancelled };
    Kind kind = Kind::None;
    std::string path;
  };

  // The caller owns the decoded surface only until the next frame. Copy its
  // planes here, but keep conversion, directory access and all I/O on the worker.
  class StageLocalCapture {
  public:
    static constexpr size_t kMaxScreenshotQueue = 2;
    static constexpr size_t kMaxRecordPacketQueue = 256;
    static constexpr size_t kMaxRecordQueueBytes = 32U * 1024U * 1024U;

    StageLocalCapture();
    ~StageLocalCapture();
    StageLocalCapture(const StageLocalCapture &) = delete;
    StageLocalCapture &operator=(const StageLocalCapture &) = delete;

    bool enqueue_screenshot(const DecodedVideoSurface &surface, const std::string &output_dir,
                            const std::string &explicit_path = {});

    // A true return only acknowledges the asynchronous request. Await an
    // independent refresh before displaying the recording indicator.
    [[nodiscard]] static bool recording_available() noexcept;
    bool start_recording(const std::string &output_dir, uint32_t width, uint32_t height,
                         uint32_t fps, CaptureVideoCodec codec, bool with_audio = false);
    void stop_recording(bool cancel_wait = false);
    [[nodiscard]] bool finalizing() const noexcept { return state_.load() == State::Closing; }
    [[nodiscard]] bool recording_requested() const noexcept;
    [[nodiscard]] bool is_recording() const noexcept;

    // Both taps use the same monotonic microsecond clock.
    bool enqueue_video_packet(const uint8_t *data, size_t size, uint64_t pts_us, bool keyframe);
    bool enqueue_audio_packet(const uint8_t *data, size_t size, uint64_t pts_us);
    void flush();

    [[nodiscard]] CaptureNotice take_notice();
    [[nodiscard]] std::string last_screenshot_path() const;
    [[nodiscard]] std::string last_recording_path() const;
    [[nodiscard]] uint64_t dropped_packets() const noexcept {
      return dropped_packets_.load(std::memory_order_relaxed);
    }

  private:
    struct ScreenshotJob {
      std::string output_dir, explicit_path;
      uint32_t width = 0, height = 0, logical_width = 0, logical_height = 0;
      DecodedSurfaceFormat format = DecodedSurfaceFormat::Yuv420p;
      bool bt709 = true, full_range = false;
      std::vector<uint8_t> y, u, v;
      uint32_t y_stride = 0, u_stride = 0, v_stride = 0;
    };

    struct MediaPacketJob {
      bool is_audio, keyframe;
      uint64_t pts_us;
      std::vector<uint8_t> payload;
    };

    struct RecordingRequest {
      std::string output_dir;
      uint32_t width, height, fps;
      CaptureVideoCodec codec;
      bool with_audio;
    };

    enum class State { Idle, Starting, Recording, Closing };
    struct RecorderSession;

    bool enqueue_packet(const uint8_t *data, size_t size, uint64_t pts_us, bool keyframe, bool is_audio);
    void worker_loop();
    void post_notice_locked(CaptureNotice::Kind kind, std::string path = {});
    void process_screenshot(const ScreenshotJob &job);
    void open_recorder(const RecordingRequest &request);
    void write_packet_to_recorder(const MediaPacketJob &pkt);
    void close_recorder(bool failed);

    mutable std::mutex mu_;
    std::condition_variable cv_, idle_cv_;
    bool stop_ = false, busy_ = false;
    std::deque<ScreenshotJob> screenshot_queue_;
    std::deque<MediaPacketJob> record_queue_;
    size_t record_queue_bytes_ = 0;
    std::optional<RecordingRequest> pending_rec_open_;
    bool with_audio_ = false, queue_overflow_ = false, cancelled_wait_ = false;
    std::atomic<State> state_ {State::Idle};
    std::atomic<uint64_t> dropped_packets_ {0};
    std::atomic<bool> has_notice_ {false};
    std::deque<CaptureNotice> notices_;
    std::string last_screenshot_path_, last_recording_path_;
    std::unique_ptr<RecorderSession> recorder_;
    std::thread worker_;
  };

}  // namespace vibe::stage
