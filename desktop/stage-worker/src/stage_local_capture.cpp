#include "stage_local_capture.h"
#include "stage_capture_file.h"
#include "stage_capture_projection.h"

#include <algorithm>
#include <cmath>
#include <new>
#include <utility>

namespace vibe::stage {

  namespace {
    uint32_t crc32_compute(const uint8_t *data, size_t len) noexcept {
      uint32_t crc = 0xFFFFFFFFu;
      for (size_t i = 0; i < len; ++i) {
        crc ^= data[i];
        for (int bit = 0; bit < 8; ++bit) {
          crc = (crc & 1u) ? ((crc >> 1) ^ 0xEDB88320u) : (crc >> 1);
        }
      }
      return ~crc;
    }

    uint32_t adler32_compute(const uint8_t *data, size_t len) noexcept {
      uint32_t s1 = 1u;
      uint32_t s2 = 0u;
      for (size_t i = 0; i < len; ++i) {
        s1 = (s1 + data[i]) % 65521u;
        s2 = (s2 + s1) % 65521u;
      }
      return (s2 << 16) | s1;
    }

    void append_be32(std::vector<uint8_t> &out, uint32_t v) {
      out.push_back(static_cast<uint8_t>((v >> 24) & 0xFFu));
      out.push_back(static_cast<uint8_t>((v >> 16) & 0xFFu));
      out.push_back(static_cast<uint8_t>((v >> 8) & 0xFFu));
      out.push_back(static_cast<uint8_t>(v & 0xFFu));
    }

    void append_png_chunk(std::vector<uint8_t> &out, const char type[4], const uint8_t *data, size_t len) {
      append_be32(out, static_cast<uint32_t>(len));
      const size_t type_offset = out.size();
      out.insert(out.end(), type, type + 4);
      if (len > 0 && data != nullptr) {
        out.insert(out.end(), data, data + len);
      }
      const uint32_t crc = crc32_compute(out.data() + type_offset, 4 + len);
      append_be32(out, crc);
    }

    uint8_t clamp_u8(int v) noexcept {
      return static_cast<uint8_t>(std::clamp(v, 0, 255));
    }

    std::vector<uint8_t> surface_to_rgba(
      uint32_t w, uint32_t h, DecodedSurfaceFormat fmt, bool bt709, bool full_range,
      const std::vector<uint8_t> &y_plane, uint32_t y_stride,
      const std::vector<uint8_t> &u_plane, uint32_t u_stride,
      const std::vector<uint8_t> &v_plane, uint32_t v_stride
    ) {
      std::vector<uint8_t> rgba(static_cast<size_t>(w) * h * 4u, 255u);
      if (fmt == DecodedSurfaceFormat::Bgra444) {
        // Reuse the exact SDR conversion displayed on screen. Strip the
        // scaler's pitch padding and swap B/R for the PNG channel order.
        for (uint32_t row = 0; row < h; ++row) {
          const auto *src = y_plane.data() + size_t(row) * y_stride;
          auto *dst = rgba.data() + size_t(row) * w * 4;
          for (uint32_t col = 0; col < w; ++col, src += 4, dst += 4) {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
          }
        }
        return rgba;
      }
      const bool nv12 = fmt == DecodedSurfaceFormat::Nv12;
      const double kr = bt709 ? 0.2126 : 0.299;
      const double kb = bt709 ? 0.0722 : 0.114;
      const double kg = 1.0 - kr - kb;

      for (uint32_t row = 0; row < h; ++row) {
        const size_t y_row = static_cast<size_t>(row) * static_cast<size_t>(y_stride);
        const size_t uv_row = static_cast<size_t>(row / 2u) * static_cast<size_t>(u_stride);
        const size_t v_row = static_cast<size_t>(row / 2u) * static_cast<size_t>(v_stride);
        for (uint32_t col = 0; col < w; ++col) {
          const size_t y_idx = y_row + col;
          const uint8_t yv = y_idx < y_plane.size() ? y_plane[y_idx] : 16u;
          uint8_t uv = 128u;
          uint8_t vv = 128u;
          if (nv12) {
            const size_t pair = uv_row + (col & ~1u);
            if (pair + 1u < u_plane.size()) {
              uv = u_plane[pair];
              vv = u_plane[pair + 1u];
            }
          } else {
            const size_t u_idx = uv_row + col / 2u;
            const size_t v_idx = v_row + col / 2u;
            if (u_idx < u_plane.size()) uv = u_plane[u_idx];
            if (v_idx < v_plane.size()) vv = v_plane[v_idx];
          }

          const double y_norm = full_range ? (yv / 255.0) : ((static_cast<double>(yv) - 16.0) / 219.0);
          const double cb = full_range ? ((static_cast<double>(uv) - 128.0) / 255.0)
                                       : ((static_cast<double>(uv) - 128.0) / 224.0);
          const double cr = full_range ? ((static_cast<double>(vv) - 128.0) / 255.0)
                                       : ((static_cast<double>(vv) - 128.0) / 224.0);

          const double r = y_norm + 2.0 * (1.0 - kr) * cr;
          const double b = y_norm + 2.0 * (1.0 - kb) * cb;
          const double g = y_norm - (2.0 * kb * (1.0 - kb) * cb + 2.0 * kr * (1.0 - kr) * cr) / kg;

          const size_t dst = (static_cast<size_t>(row) * w + col) * 4u;
          rgba[dst + 0] = clamp_u8(static_cast<int>(std::lround(r * 255.0)));
          rgba[dst + 1] = clamp_u8(static_cast<int>(std::lround(g * 255.0)));
          rgba[dst + 2] = clamp_u8(static_cast<int>(std::lround(b * 255.0)));
          rgba[dst + 3] = 255u;
        }
      }
      return rgba;
    }

    bool write_png(std::FILE *out, uint32_t width, uint32_t height, const uint8_t *rgba) {
      const size_t row_bytes = static_cast<size_t>(width) * 4u;
      std::vector<uint8_t> raw;
      raw.reserve(static_cast<size_t>(height) * (row_bytes + 1u));
      for (uint32_t y = 0; y < height; ++y) {
        raw.push_back(0u);  // Filter type 0 (None)
        const uint8_t *row_ptr = rgba + static_cast<size_t>(y) * row_bytes;
        raw.insert(raw.end(), row_ptr, row_ptr + row_bytes);
      }

      // Wrap raw scanlines in a valid zlib stream using uncompressed DEFLATE blocks.
      std::vector<uint8_t> zlib;
      zlib.reserve(raw.size() + (raw.size() / 65535u + 1u) * 5u + 6u);
      zlib.push_back(0x78u);
      zlib.push_back(0x01u);
      size_t offset = 0;
      while (offset < raw.size()) {
        const size_t remaining = raw.size() - offset;
        const uint16_t chunk = static_cast<uint16_t>(std::min<size_t>(remaining, 65535u));
        const bool final_block = (offset + chunk) >= raw.size();
        zlib.push_back(final_block ? 0x01u : 0x00u);
        zlib.push_back(static_cast<uint8_t>(chunk & 0xFFu));
        zlib.push_back(static_cast<uint8_t>((chunk >> 8) & 0xFFu));
        const uint16_t nlen = static_cast<uint16_t>(~chunk);
        zlib.push_back(static_cast<uint8_t>(nlen & 0xFFu));
        zlib.push_back(static_cast<uint8_t>((nlen >> 8) & 0xFFu));
        zlib.insert(zlib.end(), raw.begin() + static_cast<ptrdiff_t>(offset),
                    raw.begin() + static_cast<ptrdiff_t>(offset + chunk));
        offset += chunk;
      }
      append_be32(zlib, adler32_compute(raw.data(), raw.size()));

      std::vector<uint8_t> png;
      png.reserve(zlib.size() + 64u);
      static constexpr uint8_t kSig[8] = {137, 80, 78, 71, 13, 10, 26, 10};
      png.insert(png.end(), kSig, kSig + 8);

      std::vector<uint8_t> ihdr;
      append_be32(ihdr, width);
      append_be32(ihdr, height);
      ihdr.push_back(8u);  // 8-bit depth
      ihdr.push_back(6u);  // RGBA
      ihdr.push_back(0u);  // deflate
      ihdr.push_back(0u);  // standard filter
      ihdr.push_back(0u);  // no interlace
      append_png_chunk(png, "IHDR", ihdr.data(), ihdr.size());
      append_png_chunk(png, "IDAT", zlib.data(), zlib.size());
      append_png_chunk(png, "IEND", nullptr, 0u);

      return std::fwrite(png.data(), 1, png.size(), out) == png.size();
    }

    bool readable_surface(const DecodedVideoSurface &s) {
      if (!s.width || !s.height || s.width > 16384 || s.height > 16384 ||
          s.width * s.height > 8192 * 8192 || (s.logical_width == 0) != (s.logical_height == 0)) return false;
      const auto fits = [](const auto &bytes, uint32_t stride, unsigned w, unsigned h) {
        return stride >= w && uint64_t(stride) * (h - 1) + w <= bytes.size();
      };
      if (s.format == DecodedSurfaceFormat::Bgra444)
        return fits(s.y_plane, s.y_stride, s.width * 4, s.height);
      const auto cw = (s.width + 1) / 2, ch = (s.height + 1) / 2;
      if (!fits(s.y_plane, s.y_stride, s.width, s.height)) return false;
      if (s.format == DecodedSurfaceFormat::Nv12) return fits(s.u_plane, s.u_stride, cw * 2, ch);
      return s.format == DecodedSurfaceFormat::Yuv420p && fits(s.u_plane, s.u_stride, cw, ch) &&
             fits(s.v_plane, s.v_stride, cw, ch);
    }
  }  // namespace

  bool StageLocalCapture::enqueue_screenshot(
    const DecodedVideoSurface &surface, const std::string &output_dir, const std::string &explicit_path
  ) {
    if (!readable_surface(surface)) return false;
    std::lock_guard lock(mu_);
    if (stop_ || screenshot_queue_.size() >= kMaxScreenshotQueue) return false;
    try {
      screenshot_queue_.push_back({
        output_dir, explicit_path, surface.width, surface.height, surface.logical_width, surface.logical_height,
        surface.format, surface.bt709, surface.full_range, surface.y_plane, surface.u_plane, surface.v_plane,
        surface.y_stride, surface.u_stride, surface.v_stride
      });
    } catch (const std::bad_alloc &) {
      return false;
    }
    cv_.notify_one();
    return true;
  }

  void StageLocalCapture::process_screenshot(const ScreenshotJob &job) {
    std::string path;
    try {
      StageCaptureFile file;
      if (file.open(job.output_dir, false, job.explicit_path)) {
        auto rgba = surface_to_rgba(job.width, job.height, job.format, job.bt709, job.full_range,
                                    job.y, job.y_stride, job.u, job.u_stride, job.v, job.v_stride);
        const bool projected = job.logical_width && job.logical_height;
        if ((!projected || screenshot_unproject(rgba, job.width, job.height, job.logical_width, job.logical_height)) &&
            write_png(file.handle(), projected ? job.logical_width : job.width,
                      projected ? job.logical_height : job.height, rgba.data())) {
          path = file.commit();
        }
      }
    } catch (const std::exception &) {
      // Filesystem conversions or a large allocation can fail independently of streaming.
    }
    std::lock_guard lock(mu_);
    if (path.empty()) {
      post_notice_locked(CaptureNotice::Kind::ScreenshotFailed);
    } else {
      last_screenshot_path_ = path;
      post_notice_locked(CaptureNotice::Kind::ScreenshotSaved, std::move(path));
    }
  }

  bool StageLocalCapture::start_recording(
    const std::string &output_dir, uint32_t width, uint32_t height, uint32_t fps, CaptureVideoCodec codec,
    bool with_audio
  ) {
    if (!recording_available() || !width || !height || !fps || width > 16384 || height > 16384 || fps > 1000 ||
        codec < CaptureVideoCodec::H264 || codec > CaptureVideoCodec::Av1) return false;
    std::lock_guard lock(mu_);
    if (stop_ || state_ != State::Idle) return false;
    pending_rec_open_ = RecordingRequest {output_dir, width, height, fps, codec, with_audio};
    with_audio_ = with_audio;
    last_recording_path_.clear();
    state_ = State::Starting;
    cv_.notify_one();
    return true;
  }

  bool StageLocalCapture::recording_requested() const noexcept {
    const State state = state_.load(std::memory_order_acquire);
    return state == State::Starting || state == State::Recording;
  }

  bool StageLocalCapture::is_recording() const noexcept {
    return state_.load(std::memory_order_acquire) == State::Recording;
  }

  void StageLocalCapture::stop_recording(bool cancel_wait) {
    std::lock_guard lock(mu_);
    if (!recording_requested()) return;
    cancelled_wait_ = cancel_wait && state_ == State::Starting;
    state_ = State::Closing;
    cv_.notify_one();
  }

  bool StageLocalCapture::enqueue_video_packet(const uint8_t *data, size_t size, uint64_t pts_us, bool keyframe) {
    return enqueue_packet(data, size, pts_us, keyframe, false);
  }

  bool StageLocalCapture::enqueue_audio_packet(const uint8_t *data, size_t size, uint64_t pts_us) {
    return enqueue_packet(data, size, pts_us, false, true);
  }

  bool StageLocalCapture::enqueue_packet(const uint8_t *data, size_t size, uint64_t pts_us, bool key, bool audio) {
    if (!recording_requested() || !data || !size) return false;
    std::lock_guard lock(mu_);
    if (!recording_requested() || (audio && !with_audio_)) return false;
    if (record_queue_.size() < kMaxRecordPacketQueue && size <= kMaxRecordQueueBytes - record_queue_bytes_) {
      try {
        record_queue_.push_back({audio, key, pts_us, {data, data + size}});
        record_queue_bytes_ += size;
        cv_.notify_one();
        return true;
      } catch (const std::bad_alloc &) {
        // Treat a failed copy the same as exceeding the queue budget.
      }
    }
    // Losing a video reference can corrupt the rest of the GOP. Finish the
    // intact prefix and notify the controller that recording ended early.
    dropped_packets_.fetch_add(1u, std::memory_order_relaxed);
    queue_overflow_ = true;
    state_ = State::Closing;
    cv_.notify_one();
    return false;
  }

  void StageLocalCapture::flush() {
    std::unique_lock lock(mu_);
    idle_cv_.wait(lock, [&] {
      return !busy_ && screenshot_queue_.empty() && record_queue_.empty() &&
             !pending_rec_open_ && state_ != State::Closing;
    });
  }

  void StageLocalCapture::post_notice_locked(CaptureNotice::Kind kind, std::string path) {
    notices_.push_back({kind, std::move(path)});
    has_notice_.store(true, std::memory_order_release);
  }

  CaptureNotice StageLocalCapture::take_notice() {
    if (!has_notice_.load(std::memory_order_acquire)) return {};
    std::lock_guard lock(mu_);
    if (notices_.empty()) return {};
    auto notice = std::move(notices_.front());
    notices_.pop_front();
    has_notice_.store(!notices_.empty(), std::memory_order_release);
    return notice;
  }

  std::string StageLocalCapture::last_screenshot_path() const {
    std::lock_guard lock(mu_);
    return last_screenshot_path_;
  }

  std::string StageLocalCapture::last_recording_path() const {
    std::lock_guard lock(mu_);
    return last_recording_path_;
  }

  void StageLocalCapture::worker_loop() {
    for (;;) {
      std::optional<RecordingRequest> request;
      std::optional<ScreenshotJob> shot;
      std::optional<MediaPacketJob> pkt;
      {
        std::unique_lock lock(mu_);
        cv_.wait(lock, [&] {
          return stop_ || !screenshot_queue_.empty() || !record_queue_.empty() ||
                 pending_rec_open_ || state_ == State::Closing;
        });
        if (pending_rec_open_) {
          request = std::exchange(pending_rec_open_, std::nullopt);
        } else if (!record_queue_.empty()) {
          pkt = std::move(record_queue_.front());
          record_queue_bytes_ -= pkt->payload.size();
          record_queue_.pop_front();
        } else if (state_ == State::Closing) {
          // Drain every accepted packet before the trailer. A new recording
          // cannot be requested until this worker publishes Idle.
        } else if (!screenshot_queue_.empty()) {
          shot = std::move(screenshot_queue_.front());
          screenshot_queue_.pop_front();
        } else {
          break;
        }
        busy_ = true;
      }
      if (request) open_recorder(*request);
      else if (pkt) write_packet_to_recorder(*pkt);
      else if (shot) process_screenshot(*shot);
      else close_recorder(false);

      std::lock_guard lock(mu_);
      busy_ = false;
      if (screenshot_queue_.empty() && record_queue_.empty() && !pending_rec_open_ && state_ != State::Closing)
        idle_cv_.notify_all();
    }
  }

}  // namespace vibe::stage
