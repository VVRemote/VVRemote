#include "stage_local_capture.h"
#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <ctime>
#include <filesystem>
#include <fstream>

#if defined(VIBE_HAS_AVFORMAT)
extern "C" {
  #include <libavformat/avformat.h>
  #include <libavcodec/avcodec.h>
}
#endif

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

    std::string resolve_capture_dir(const std::string &configured_dir) {
      std::error_code ec;
      if (!configured_dir.empty()) {
        std::filesystem::create_directories(configured_dir, ec);
        if (!ec) return configured_dir;
      }
      auto fallback = std::filesystem::temp_directory_path(ec) / "VVRemoteCaptures";
      std::filesystem::create_directories(fallback, ec);
      return fallback.string();
    }

    std::string timestamp_filename(const char *prefix, const char *ext) {
      const auto now = std::chrono::system_clock::now();
      const auto tt = std::chrono::system_clock::to_time_t(now);
      const auto ms = std::chrono::duration_cast<std::chrono::milliseconds>(
        now.time_since_epoch()).count() % 1000;
      std::tm tm_buf {};
#if defined(_WIN32)
      localtime_s(&tm_buf, &tt);
#else
      localtime_r(&tt, &tm_buf);
#endif
      char name[96] {};
      std::snprintf(name, sizeof(name), "%s_%04d%02d%02d_%02d%02d%02d_%03d.%s",
                    prefix,
                    tm_buf.tm_year + 1900, tm_buf.tm_mon + 1, tm_buf.tm_mday,
                    tm_buf.tm_hour, tm_buf.tm_min, tm_buf.tm_sec,
                    static_cast<int>(ms), ext);
      return name;
    }

    uint8_t clamp_u8(int v) noexcept {
      return static_cast<uint8_t>(std::clamp(v, 0, 255));
    }

    std::vector<uint8_t> yuv_to_rgba(
      uint32_t w, uint32_t h, DecodedSurfaceFormat fmt, bool bt709, bool full_range,
      const std::vector<uint8_t> &y_plane, int y_stride,
      const std::vector<uint8_t> &u_plane, int u_stride,
      const std::vector<uint8_t> &v_plane, int v_stride
    ) {
      std::vector<uint8_t> rgba(static_cast<size_t>(w) * h * 4u, 255u);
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
  }  // namespace

  bool write_rgba_png_file(const std::string &path, uint32_t width, uint32_t height,
                           const uint8_t *rgba, size_t rgba_size) {
    if (width == 0U || height == 0U || !rgba || rgba_size < static_cast<size_t>(width) * height * 4u) {
      return false;
    }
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

    std::ofstream out(path, std::ios::binary | std::ios::trunc);
    if (!out) return false;
    out.write(reinterpret_cast<const char *>(png.data()), static_cast<std::streamsize>(png.size()));
    return out.good();
  }

  struct StageLocalCapture::RecorderSession {
    std::string path;
    uint64_t base_pts_us = 0;
    bool has_base_pts = false;
    std::ofstream raw_file;
#if defined(VIBE_HAS_AVFORMAT)
    AVFormatContext *fmt_ctx = nullptr;
    AVStream *video_stream = nullptr;
    AVStream *audio_stream = nullptr;
    bool header_written = false;
#endif
  };

  StageLocalCapture::StageLocalCapture()
    : worker_([this] { worker_loop(); }) {}

  StageLocalCapture::~StageLocalCapture() {
    {
      std::lock_guard<std::mutex> lock(mu_);
      stop_ = true;
      if (recording_.exchange(false, std::memory_order_acq_rel)) {
        pending_rec_close_ = true;
      }
    }
    cv_.notify_all();
    if (worker_.joinable()) worker_.join();
  }

  bool StageLocalCapture::enqueue_screenshot(
    const DecodedVideoSurface &surface, const std::string &output_dir, const std::string &explicit_path
  ) {
    if (surface.width == 0U || surface.height == 0U || surface.y_plane.empty()) return false;
    std::lock_guard<std::mutex> lock(mu_);
    if (screenshot_queue_.size() >= kMaxScreenshotQueue) {
      dropped_packets_.fetch_add(1u, std::memory_order_relaxed);
      return false;
    }
    ScreenshotJob job;
    if (!explicit_path.empty()) {
      job.path = explicit_path;
    } else {
      const auto dir = resolve_capture_dir(output_dir);
      job.path = (std::filesystem::path(dir) / timestamp_filename("VVRemote_shot", "png")).string();
    }
    job.width = surface.width;
    job.height = surface.height;
    job.format = surface.format;
    job.bt709 = surface.bt709;
    job.full_range = surface.full_range;
    job.y = surface.y_plane;
    job.u = surface.u_plane;
    job.v = surface.v_plane;
    job.y_stride = surface.y_stride;
    job.u_stride = surface.u_stride;
    job.v_stride = surface.v_stride;
    screenshot_queue_.push_back(std::move(job));
    cv_.notify_one();
    return true;
  }

  bool StageLocalCapture::start_recording(
    const std::string &output_dir, uint32_t width, uint32_t height, uint32_t fps, CaptureVideoCodec codec
  ) {
    if (recording_.exchange(true, std::memory_order_acq_rel)) return true;
    const auto dir = resolve_capture_dir(output_dir);
#if defined(VIBE_HAS_AVFORMAT)
    const char *ext = "mkv";
#else
    const char *ext = codec == CaptureVideoCodec::Hevc ? "h265" : (codec == CaptureVideoCodec::Av1 ? "ivf" : "h264");
#endif
    const auto full_path = (std::filesystem::path(dir) / timestamp_filename("VVRemote_rec", ext)).string();
    {
      std::lock_guard<std::mutex> lock(mu_);
      pending_rec_path_ = full_path;
      pending_rec_w_ = width ? width : 1920U;
      pending_rec_h_ = height ? height : 1080U;
      pending_rec_fps_ = fps ? fps : 60U;
      pending_rec_codec_ = codec;
      pending_rec_open_ = true;
      pending_rec_close_ = false;
    }
    cv_.notify_one();
    return true;
  }

  void StageLocalCapture::stop_recording() {
    if (!recording_.exchange(false, std::memory_order_acq_rel)) return;
    {
      std::lock_guard<std::mutex> lock(mu_);
      pending_rec_close_ = true;
    }
    cv_.notify_one();
  }

  bool StageLocalCapture::enqueue_video_packet(const uint8_t *data, size_t size, uint64_t pts_us, bool keyframe) {
    if (!recording_.load(std::memory_order_acquire) || !data || size == 0u) return false;
    std::lock_guard<std::mutex> lock(mu_);
    if (record_queue_.size() >= kMaxRecordPacketQueue) {
      dropped_packets_.fetch_add(1u, std::memory_order_relaxed);
      return false;
    }
    MediaPacketJob pkt;
    pkt.is_audio = false;
    pkt.keyframe = keyframe;
    pkt.pts_us = pts_us;
    pkt.payload.assign(data, data + size);
    record_queue_.push_back(std::move(pkt));
    cv_.notify_one();
    return true;
  }

  bool StageLocalCapture::enqueue_audio_packet(const uint8_t *data, size_t size, uint64_t pts_us) {
    if (!recording_.load(std::memory_order_acquire) || !data || size == 0u) return false;
    std::lock_guard<std::mutex> lock(mu_);
    if (record_queue_.size() >= kMaxRecordPacketQueue) {
      dropped_packets_.fetch_add(1u, std::memory_order_relaxed);
      return false;
    }
    MediaPacketJob pkt;
    pkt.is_audio = true;
    pkt.pts_us = pts_us;
    pkt.payload.assign(data, data + size);
    record_queue_.push_back(std::move(pkt));
    cv_.notify_one();
    return true;
  }

  void StageLocalCapture::flush() {
    std::unique_lock<std::mutex> lock(mu_);
    idle_cv_.wait(lock, [&] {
      return !busy_ && screenshot_queue_.empty() && record_queue_.empty() &&
             !pending_rec_open_ && !pending_rec_close_;
    });
  }

  std::string StageLocalCapture::take_notice() {
    std::lock_guard<std::mutex> lock(mu_);
    std::string out = std::move(last_notice_);
    last_notice_.clear();
    return out;
  }

  std::string StageLocalCapture::last_screenshot_path() const {
    std::lock_guard<std::mutex> lock(mu_);
    return last_screenshot_path_;
  }

  std::string StageLocalCapture::last_recording_path() const {
    std::lock_guard<std::mutex> lock(mu_);
    return last_recording_path_;
  }

  void StageLocalCapture::process_screenshot(const ScreenshotJob &job) {
    const auto rgba = yuv_to_rgba(
      job.width, job.height, job.format, job.bt709, job.full_range,
      job.y, job.y_stride, job.u, job.u_stride, job.v, job.v_stride);
    const bool ok = write_rgba_png_file(job.path, job.width, job.height, rgba.data(), rgba.size());
    std::lock_guard<std::mutex> lock(mu_);
    if (ok) {
      last_screenshot_path_ = job.path;
      last_notice_ = "PNG saved: " + job.path;
    } else {
      last_notice_ = "Failed to save PNG screenshot";
    }
  }

  void StageLocalCapture::open_recorder_locked(
    const std::string &path, uint32_t width, uint32_t height, uint32_t fps, CaptureVideoCodec codec
  ) {
    close_recorder();
    auto *session = new RecorderSession();
    session->path = path;
#if defined(VIBE_HAS_AVFORMAT)
    if (avformat_alloc_output_context2(&session->fmt_ctx, nullptr, "matroska", path.c_str()) >= 0 && session->fmt_ctx) {
      session->video_stream = avformat_new_stream(session->fmt_ctx, nullptr);
      if (session->video_stream) {
        auto *par = session->video_stream->codecpar;
        par->codec_type = AVMEDIA_TYPE_VIDEO;
        par->codec_id = codec == CaptureVideoCodec::Hevc ? AV_CODEC_ID_HEVC
                      : (codec == CaptureVideoCodec::Av1 ? AV_CODEC_ID_AV1 : AV_CODEC_ID_H264);
        par->width = static_cast<int>(width);
        par->height = static_cast<int>(height);
        session->video_stream->time_base = AVRational {1, 1000000};
        session->video_stream->avg_frame_rate = AVRational {static_cast<int>(fps), 1};
      }
      session->audio_stream = avformat_new_stream(session->fmt_ctx, nullptr);
      if (session->audio_stream) {
        auto *apar = session->audio_stream->codecpar;
        apar->codec_type = AVMEDIA_TYPE_AUDIO;
        apar->codec_id = AV_CODEC_ID_OPUS;
        apar->sample_rate = 48000;
        session->audio_stream->time_base = AVRational {1, 1000000};
      }
      if (!(session->fmt_ctx->oformat->flags & AVFMT_NOFILE)) {
        if (avio_open(&session->fmt_ctx->pb, path.c_str(), AVIO_FLAG_WRITE) >= 0) {
          if (avformat_write_header(session->fmt_ctx, nullptr) >= 0) {
            session->header_written = true;
            recorder_ = session;
            return;
          }
          avio_closep(&session->fmt_ctx->pb);
        }
      }
      avformat_free_context(session->fmt_ctx);
      session->fmt_ctx = nullptr;
    }
#else
    (void)width; (void)height; (void)fps; (void)codec;
#endif
    session->raw_file.open(path, std::ios::binary | std::ios::trunc);
    recorder_ = session;
  }

  void StageLocalCapture::write_packet_to_recorder(const MediaPacketJob &pkt) {
    if (!recorder_ || pkt.payload.empty()) return;
    if (!recorder_->has_base_pts) {
      recorder_->base_pts_us = pkt.pts_us;
      recorder_->has_base_pts = true;
    }
    const int64_t rel_pts = pkt.pts_us >= recorder_->base_pts_us
      ? static_cast<int64_t>(pkt.pts_us - recorder_->base_pts_us)
      : 0;
#if defined(VIBE_HAS_AVFORMAT)
    if (recorder_->fmt_ctx && recorder_->header_written) {
      AVStream *stream = pkt.is_audio ? recorder_->audio_stream : recorder_->video_stream;
      if (!stream) return;
      AVPacket *avpkt = av_packet_alloc();
      if (!avpkt) return;
      if (av_new_packet(avpkt, static_cast<int>(pkt.payload.size())) == 0) {
        std::copy(pkt.payload.begin(), pkt.payload.end(), avpkt->data);
        avpkt->stream_index = stream->index;
        avpkt->pts = av_rescale_q(rel_pts, AVRational {1, 1000000}, stream->time_base);
        avpkt->dts = avpkt->pts;
        if (pkt.keyframe) avpkt->flags |= AV_PKT_FLAG_KEY;
        (void)av_interleaved_write_frame(recorder_->fmt_ctx, avpkt);
      }
      av_packet_free(&avpkt);
      return;
    }
#else
    (void)rel_pts;
#endif
    if (!pkt.is_audio && recorder_->raw_file.is_open()) {
      recorder_->raw_file.write(reinterpret_cast<const char *>(pkt.payload.data()),
                                static_cast<std::streamsize>(pkt.payload.size()));
    }
  }

  void StageLocalCapture::close_recorder() {
    if (!recorder_) return;
    const std::string saved_path = recorder_->path;
#if defined(VIBE_HAS_AVFORMAT)
    if (recorder_->fmt_ctx) {
      if (recorder_->header_written) {
        (void)av_write_trailer(recorder_->fmt_ctx);
      }
      if (!(recorder_->fmt_ctx->oformat->flags & AVFMT_NOFILE) && recorder_->fmt_ctx->pb) {
        avio_closep(&recorder_->fmt_ctx->pb);
      }
      avformat_free_context(recorder_->fmt_ctx);
      recorder_->fmt_ctx = nullptr;
    }
#endif
    if (recorder_->raw_file.is_open()) recorder_->raw_file.close();
    delete recorder_;
    recorder_ = nullptr;

    std::lock_guard<std::mutex> lock(mu_);
    last_recording_path_ = saved_path;
    last_notice_ = "Recording saved: " + saved_path;
  }

  void StageLocalCapture::worker_loop() {
    for (;;) {
      ScreenshotJob shot;
      bool has_shot = false;
      MediaPacketJob pkt;
      bool has_pkt = false;
      bool do_open = false;
      bool do_close = false;
      std::string open_path;
      uint32_t open_w = 0, open_h = 0, open_fps = 60;
      CaptureVideoCodec open_codec = CaptureVideoCodec::H264;

      {
        std::unique_lock<std::mutex> lock(mu_);
        cv_.wait(lock, [&] {
          return stop_ || !screenshot_queue_.empty() || !record_queue_.empty() ||
                 pending_rec_open_ || pending_rec_close_;
        });
        busy_ = true;
        if (pending_rec_open_) {
          do_open = true;
          open_path = pending_rec_path_;
          open_w = pending_rec_w_;
          open_h = pending_rec_h_;
          open_fps = pending_rec_fps_;
          open_codec = pending_rec_codec_;
          pending_rec_open_ = false;
        } else if (!screenshot_queue_.empty()) {
          shot = std::move(screenshot_queue_.front());
          screenshot_queue_.pop_front();
          has_shot = true;
        } else if (!record_queue_.empty()) {
          pkt = std::move(record_queue_.front());
          record_queue_.pop_front();
          has_pkt = true;
        } else if (pending_rec_close_) {
          do_close = true;
          pending_rec_close_ = false;
        } else if (stop_) {
          busy_ = false;
          idle_cv_.notify_all();
          break;
        }
      }

      if (do_open) open_recorder_locked(open_path, open_w, open_h, open_fps, open_codec);
      if (has_shot) process_screenshot(shot);
      if (has_pkt) write_packet_to_recorder(pkt);
      if (do_close) close_recorder();

      {
        std::lock_guard<std::mutex> lock(mu_);
        busy_ = false;
        if (screenshot_queue_.empty() && record_queue_.empty() && !pending_rec_open_ && !pending_rec_close_) {
          idle_cv_.notify_all();
        }
      }
    }
    close_recorder();
  }

}  // namespace vibe::stage
