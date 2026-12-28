#include "stage_local_capture.h"
#include "stage_capture_file.h"
#include "host_encoder_catalog.h"

#include <algorithm>
#include <cstring>
#include <limits>
#include <span>

#if defined(VIBE_HAS_AVFORMAT)
extern "C" {
  #include <libavcodec/avcodec.h>
  #include <libavcodec/bsf.h>
  #include <libavformat/avformat.h>
  #include <libavutil/channel_layout.h>
}
#endif

namespace vibe::stage {

#if defined(VIBE_HAS_AVFORMAT)
  namespace {
    constexpr AVRational micros {1, 1000000};

    // Write to the same exclusively created handle throughout. Reopening its
    // pathname with avio_open would truncate an existing file on collision.
    template<class Byte>
    int write_bytes(void *opaque, Byte *data, int count) {
      const auto size = static_cast<size_t>(count);
      return std::fwrite(data, 1, size, static_cast<std::FILE *>(opaque)) == size ? count : AVERROR(EIO);
    }

    int64_t seek_bytes(void *opaque, int64_t position, int whence) {
      auto *file = static_cast<std::FILE *>(opaque);
      if (whence & AVSEEK_SIZE) return AVERROR(ENOSYS);
      whence &= ~AVSEEK_FORCE;
#if defined(_WIN32)
      if (_fseeki64(file, position, whence)) return AVERROR(EIO);
      return _ftelli64(file);
#else
      if (::fseeko(file, position, whence)) return AVERROR(EIO);
      return ::ftello(file);
#endif
    }

    bool set_config(AVCodecParameters *par, const uint8_t *data, size_t size) {
      if (!data || !size || size > std::numeric_limits<int>::max() - AV_INPUT_BUFFER_PADDING_SIZE) return false;
      par->extradata = static_cast<uint8_t *>(av_mallocz(size + AV_INPUT_BUFFER_PADDING_SIZE));
      if (!par->extradata) return false;
      std::memcpy(par->extradata, data, size);
      par->extradata_size = static_cast<int>(size);
      return true;
    }

    // The VSP refresh contains Annex B parameter sets or an AV1 sequence
    // header. Let FFmpeg extract them and build the appropriate CodecPrivate.
    bool extract_config(AVStream *stream, AVPacket *packet) {
      AVBSFContext *filter = nullptr;
      const auto *bsf = av_bsf_get_by_name("extract_extradata");
      if (!bsf || av_bsf_alloc(bsf, &filter) < 0) return false;
      filter->time_base_in = stream->time_base;
      const bool ok = avcodec_parameters_copy(filter->par_in, stream->codecpar) >= 0 &&
                      av_bsf_init(filter) >= 0 && av_bsf_send_packet(filter, packet) >= 0 &&
                      av_bsf_receive_packet(filter, packet) >= 0;
      av_bsf_free(&filter);
      if (!ok) return false;
      size_t size = 0;
      const auto *data = av_packet_get_side_data(packet, AV_PKT_DATA_NEW_EXTRADATA, &size);
      const bool copied = set_config(stream->codecpar, data, size);
      av_packet_free_side_data(packet);
      return copied;
    }

    // RFC 6716 §3.1 and §3.2. Bursts may contain several packets dequeued
    // within one millisecond. Keep their actual sample spacing and any silence.
    int64_t opus_duration_us(std::span<const uint8_t> data) {
      const auto toc = data.front();
      const auto config = toc >> 3;
      const auto frames = (toc & 3) == 0 ? 1 : (toc & 3) != 3 ? 2 : data.size() < 2 ? 0 : data[1] & 63;
      const int us = config >= 16 ? 2500 << (config & 3) :
                     config >= 12 ? 10000 << (config & 1) :
                     (config & 3) == 3 ? 60000 : 10000 << (config & 3);
      return frames * us <= 120000 ? frames * us : 0;
    }
  }  // namespace
#endif

  struct StageLocalCapture::RecorderSession {
    bool started = false;
#if defined(VIBE_HAS_AVFORMAT)
    StageCaptureFile file;
    AVFormatContext *format = nullptr;
    AVIOContext *io = nullptr;
    AVPacket *packet = nullptr;
    AVStream *video = nullptr, *audio = nullptr;
    uint32_t codec = 0;
    uint64_t origin_us = 0;
    int64_t last_video_pts = -1, next_audio_us = 0;

    ~RecorderSession() {
      av_packet_free(&packet);
      avformat_free_context(format);
      if (io) av_freep(&io->buffer);
      avio_context_free(&io);
    }

    bool open(const RecordingRequest &request) {
      if (!file.open(request.output_dir, true) ||
          avformat_alloc_output_context2(&format, nullptr, "matroska", nullptr) < 0 || !format) return false;
      constexpr int buffer_size = 64 * 1024;
      auto *buffer = static_cast<uint8_t *>(av_malloc(buffer_size));
      if (!buffer) return false;
      io = avio_alloc_context(buffer, buffer_size, 1, file.handle(), nullptr, write_bytes, seek_bytes);
      if (!io) {
        av_free(buffer);
        return false;
      }
      format->pb = io;
      format->flags |= AVFMT_FLAG_CUSTOM_IO;
      // The host sends no audio during silence. Bound interleaving latency.
      format->max_interleave_delta = 250000;
      packet = av_packet_alloc();
      video = avformat_new_stream(format, nullptr);
      if (!packet || !video) return false;
      codec = static_cast<uint32_t>(request.codec);
      auto *par = video->codecpar;
      par->codec_type = AVMEDIA_TYPE_VIDEO;
      par->codec_id = request.codec == CaptureVideoCodec::Hevc ? AV_CODEC_ID_HEVC :
                      request.codec == CaptureVideoCodec::Av1 ? AV_CODEC_ID_AV1 : AV_CODEC_ID_H264;
      par->width = static_cast<int>(request.width);
      par->height = static_cast<int>(request.height);
      video->time_base = micros;
      video->avg_frame_rate = {static_cast<int>(request.fps), 1};
      if (!request.with_audio) return true;

      audio = avformat_new_stream(format, nullptr);
      if (!audio) return false;
      audio->time_base = {1, 48000};
      par = audio->codecpar;
      par->codec_type = AVMEDIA_TYPE_AUDIO;
      par->codec_id = AV_CODEC_ID_OPUS;
      par->sample_rate = 48000;
      av_channel_layout_default(&par->ch_layout, 2);
      // OpusHead v1, stereo, no initial pre-skip partway into a live stream,
      // original rate 48 kHz, unity output gain, channel mapping family 0.
      constexpr uint8_t head[] = {
        'O','p','u','s','H','e','a','d', 1, 2, 0, 0, 0x80, 0xbb, 0, 0, 0, 0, 0
      };
      return set_config(par, head, sizeof(head));
    }

    bool flush_io() {
      avio_flush(io);
      return io->error >= 0 && !std::fflush(file.handle()) && !std::ferror(file.handle());
    }

    bool write(const MediaPacketJob &job) {
      if (!started && (job.is_audio || !job.keyframe ||
          !host_daemon::independent_refresh(job.payload, codec))) return true;
      if (job.is_audio && (!audio || job.pts_us < origin_us)) return true;
      if (av_new_packet(packet, static_cast<int>(job.payload.size())) < 0) return false;
      std::memcpy(packet->data, job.payload.data(), job.payload.size());
      if (job.keyframe || job.is_audio) packet->flags |= AV_PKT_FLAG_KEY;

      if (!started) {
        if (!extract_config(video, packet) || avformat_write_header(format, nullptr) < 0 || !flush_io()) return false;
        origin_us = job.pts_us;
      }
      const auto elapsed = job.pts_us > origin_us ? job.pts_us - origin_us : 0;
      if (elapsed > uint64_t(INT64_MAX - 120000)) return false;
      const auto us = static_cast<int64_t>(elapsed);
      auto *stream = job.is_audio ? audio : video;
      packet->stream_index = stream->index;
      if (job.is_audio) {
        const auto duration = opus_duration_us(job.payload);
        if (!duration) return false;
        const auto start = std::max(us, next_audio_us);
        next_audio_us = start + duration;
        packet->pts = av_rescale_q(start, micros, stream->time_base);
        packet->duration = av_rescale_q(duration, micros, stream->time_base);
      } else {
        packet->pts = std::max(last_video_pts + 1, av_rescale_q(us, micros, stream->time_base));
        last_video_pts = packet->pts;
        packet->duration = av_rescale_q(1, av_inv_q(video->avg_frame_rate), stream->time_base);
      }
      packet->dts = packet->pts;
      if (av_interleaved_write_frame(format, packet) < 0 || io->error < 0 || (!started && !flush_io())) return false;
      started = true;
      return true;
    }

    std::string finish() {
      if (!started || av_write_trailer(format) < 0 || !flush_io()) return {};
      return file.commit();
    }
#endif
  };

  StageLocalCapture::StageLocalCapture() : worker_([this] { worker_loop(); }) {}

  StageLocalCapture::~StageLocalCapture() {
    {
      std::lock_guard lock(mu_);
      stop_ = true;
      if (recording_requested()) state_ = State::Closing;
    }
    cv_.notify_one();
    worker_.join();
  }

  bool StageLocalCapture::recording_available() noexcept {
#if defined(VIBE_HAS_AVFORMAT)
    return av_guess_format("matroska", nullptr, nullptr) && av_bsf_get_by_name("extract_extradata");
#else
    return false;
#endif
  }

  void StageLocalCapture::open_recorder(const RecordingRequest &request) {
#if defined(VIBE_HAS_AVFORMAT)
    try {
      recorder_ = std::make_unique<RecorderSession>();
      if (recorder_->open(request)) return;
    } catch (const std::exception &) {
      // A failed path conversion or allocation is local to this recording.
    }
#else
    (void) request;
#endif
    close_recorder(true);
  }

  void StageLocalCapture::write_packet_to_recorder(const MediaPacketJob &pkt) {
#if defined(VIBE_HAS_AVFORMAT)
    if (recorder_ && recorder_->write(pkt)) {
      if (recorder_->started && state_ == State::Starting) {
        auto expected = State::Starting;
        state_.compare_exchange_strong(expected, State::Recording);
      }
      return;
    }
#else
    (void) pkt;
#endif
    close_recorder(true);
  }

  void StageLocalCapture::close_recorder(bool failed) {
    state_ = State::Closing;
    std::string saved;
#if defined(VIBE_HAS_AVFORMAT)
    if (!failed && recorder_) saved = recorder_->finish();
#endif
    const bool cancelled = !failed && recorder_ && !recorder_->started;
    recorder_.reset();
    std::lock_guard lock(mu_);
    record_queue_.clear();
    record_queue_bytes_ = 0;
    last_recording_path_ = saved;
    using Kind = CaptureNotice::Kind;
    if (cancelled_wait_ && cancelled) post_notice_locked(Kind::RecordingCancelled);
    else if (queue_overflow_ || saved.empty()) post_notice_locked(Kind::RecordingFailed, std::move(saved));
    else post_notice_locked(Kind::RecordingSaved, std::move(saved));
    cancelled_wait_ = queue_overflow_ = false;
    state_ = State::Idle;
  }

}  // namespace vibe::stage
