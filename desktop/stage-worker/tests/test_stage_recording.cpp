#include "stage_local_capture.h"
#include "stage_capture_file.h"

#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <memory>
#include <string>
#include <vector>

#if defined(VIBE_HAS_AVFORMAT)
extern "C" {
  #include <libavformat/avformat.h>
  #include <libavcodec/avcodec.h>
}
#if defined(__linux__)
  #include <csignal>
  #include <sys/resource.h>
#endif
#endif

#define CHECK(condition) do { if (!(condition)) { \
  std::fprintf(stderr, "FAIL %s:%d: %s\n", __FILE__, __LINE__, #condition); std::abort(); \
} } while (false)

namespace {
  using namespace vibe::stage;
  using Kind = CaptureNotice::Kind;
  namespace fs = std::filesystem;

  std::string utf8(const fs::path &path) {
    const auto name = path.u8string();
    return {reinterpret_cast<const char *>(name.data()), name.size()};
  }

#if defined(VIBE_HAS_AVFORMAT)
  // One black 320x240 access unit, generated with libx264 -tune zerolatency
  // -threads 1 -bsf:v filter_units=remove_types=6 (test_stage_metal_decode.mm).
  constexpr uint8_t black[] = {
    0x00, 0x00, 0x00, 0x01, 0x67, 0x64, 0x00, 0x15, 0xac, 0xb2, 0x02, 0x83,
    0xf6, 0x02, 0x20, 0x00, 0x00, 0x03, 0x00, 0x20, 0x00, 0x00, 0x0f, 0x11,
    0xe2, 0xc5, 0xc9, 0x00, 0x00, 0x00, 0x01, 0x68, 0xeb, 0xc3, 0xcb, 0x22,
    0xc0, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84, 0x04, 0xbf, 0xfe, 0xf7, 0xad,
    0xdf, 0x81, 0x4d, 0xc3, 0x2b, 0x35, 0x6b, 0xba, 0x57, 0x38, 0xb4, 0xcb,
    0xab, 0x94, 0x34, 0x3d, 0x51, 0xf6, 0x94, 0xa6, 0x78, 0xb6, 0x48, 0x00,
    0x64, 0x05, 0x8b, 0xd4, 0x41, 0x15, 0x48, 0x6f, 0x1c, 0xf2, 0xa0, 0x49,
    0xc0, 0x00, 0x02, 0xa0, 0x14, 0x9b, 0x2c, 0x04, 0x26, 0x53, 0x5e, 0x2c,
    0x24, 0x9c, 0xcf
  };
  // One 320x240 black yuv420p frame at 30 fps. libx265 Annex B without
  // the optional encoder-info SEI, and libaom AV1 in low-overhead OBU form.
  constexpr uint8_t black_hevc[] = {
    0x00, 0x00, 0x00, 0x01, 0x40, 0x01, 0x0c, 0x01, 0xff, 0xff, 0x01, 0x60,
    0x00, 0x00, 0x03, 0x00, 0x90, 0x00, 0x00, 0x03, 0x00, 0x00, 0x03, 0x00,
    0x3c, 0x95, 0x98, 0x09, 0x00, 0x00, 0x00, 0x01, 0x42, 0x01, 0x01, 0x01,
    0x60, 0x00, 0x00, 0x03, 0x00, 0x90, 0x00, 0x00, 0x03, 0x00, 0x00, 0x03,
    0x00, 0x3c, 0xa0, 0x0a, 0x08, 0x0f, 0x16, 0x59, 0x59, 0xa4, 0x93, 0x2b,
    0xc0, 0x5a, 0x02, 0x00, 0x00, 0x03, 0x00, 0x02, 0x00, 0x00, 0x03, 0x00,
    0x3c, 0x10, 0x00, 0x00, 0x00, 0x01, 0x44, 0x01, 0xc1, 0x72, 0xb4, 0x22,
    0x40, 0x00, 0x00, 0x01, 0x28, 0x01, 0xaf, 0x08, 0x60, 0xf9, 0x29, 0xe3,
    0xff, 0xec, 0xb5, 0x95, 0x7f, 0xd0, 0xd4, 0xd6, 0x11, 0x90, 0x2d, 0x85,
    0xd9, 0x98, 0x00, 0x00, 0x03, 0x00, 0x00, 0x03, 0x00, 0x00, 0x03, 0x00,
    0x00, 0x03, 0x00, 0x00, 0x03, 0x00, 0x7a, 0x40
  };
  constexpr uint8_t black_av1[] = {
    0x12, 0x00, 0x0a, 0x0b, 0x00, 0x00, 0x00, 0x04, 0x3c, 0xff, 0xbc, 0xda,
    0xf9, 0x80, 0x40, 0x32, 0x18, 0x10, 0x00, 0x90, 0x00, 0x00, 0x00, 0xa0,
    0x00, 0x00, 0x80, 0x01, 0xc5, 0x78, 0x50, 0x65, 0x85, 0x36, 0x91, 0xe9,
    0x29, 0xae, 0x12, 0x72, 0xd4
  };
  constexpr uint8_t silence[] = {0xf8, 0xff, 0xfe};  // 20 ms of Opus silence.

  void read_recording(const std::string &path, bool with_audio, AVCodecID expected = AV_CODEC_ID_H264) {
    CHECK(path.ends_with(".mkv"));
    AVFormatContext *input = nullptr;
    CHECK(avformat_open_input(&input, path.c_str(), nullptr, nullptr) == 0);
    CHECK(std::strstr(input->iformat->name, "matroska"));
    CHECK(avformat_find_stream_info(input, nullptr) >= 0);
    CHECK(input->nb_streams == (with_audio ? 2U : 1U));
    const auto *video = input->streams[0]->codecpar;
    CHECK(video->codec_id == expected && video->extradata_size > 0);
    CHECK(video->width == 320 && video->height == 240);
    if (with_audio) {
      const auto *audio = input->streams[1]->codecpar;
      CHECK(audio->codec_id == AV_CODEC_ID_OPUS && audio->sample_rate == 48000 && audio->ch_layout.nb_channels == 2);
      CHECK(audio->extradata_size >= 19 && std::memcmp(audio->extradata, "OpusHead", 8) == 0);
    }
    const auto *decoder = expected == AV_CODEC_ID_AV1 ? avcodec_find_decoder_by_name("libdav1d") : nullptr;
    if (!decoder) decoder = avcodec_find_decoder(video->codec_id);
    CHECK(decoder);
    AVCodecContext *context = avcodec_alloc_context3(decoder);
    CHECK(context && avcodec_parameters_to_context(context, video) >= 0);
    context->thread_count = 1;
    CHECK(avcodec_open2(context, decoder, nullptr) == 0);
    auto *frame = av_frame_alloc();
    auto *packet = av_packet_alloc();
    CHECK(frame && packet);
    std::vector<int64_t> video_ms, audio_ms;
    bool decoded = false;
    int rc = 0;
    while ((rc = av_read_frame(input, packet)) >= 0) {
      CHECK(packet->pts != AV_NOPTS_VALUE);
      const auto ms = av_rescale_q(packet->pts, input->streams[packet->stream_index]->time_base, {1, 1000});
      if (packet->stream_index == 0) {
        CHECK(packet->flags & AV_PKT_FLAG_KEY);
        video_ms.push_back(ms);
        if (!decoded) {
          CHECK(avcodec_send_packet(context, packet) >= 0);
          CHECK(avcodec_send_packet(context, nullptr) >= 0);
          CHECK(avcodec_receive_frame(context, frame) == 0);
          CHECK(frame->width == 320 && frame->height == 240 && frame->data[0][0] <= 18);
          decoded = true;
        }
      } else {
        CHECK(with_audio && packet->size == sizeof(silence) &&
              std::memcmp(packet->data, silence, sizeof(silence)) == 0);
        audio_ms.push_back(ms);
      }
      av_packet_unref(packet);
    }
    CHECK(rc == AVERROR_EOF && decoded);
    if (with_audio) {
      CHECK(video_ms == std::vector<int64_t>({0, 150}));
      CHECK(audio_ms == std::vector<int64_t>({0, 20, 120}));
    } else {
      CHECK(video_ms == std::vector<int64_t>({0}) && audio_ms.empty());
    }
    av_frame_free(&frame);
    av_packet_free(&packet);
    avcodec_free_context(&context);
    avformat_close_input(&input);
  }

  void verify_recording(const fs::path &folder) {
    const auto directory = utf8(folder);
    StageLocalCapture cap;
    CHECK(cap.recording_available());
    const auto start = [&](bool audio = false) {
      CHECK(cap.start_recording(directory, 320, 240, 30, CaptureVideoCodec::H264, audio));
    };
    const auto failed = [&] {
      cap.flush();
      CHECK(!cap.recording_requested() && !cap.is_recording() && !cap.finalizing());
      CHECK(cap.last_recording_path().empty());
      CHECK(cap.take_notice().kind == Kind::RecordingFailed);
      CHECK(cap.take_notice().kind == Kind::None);
    };

    // A regular file cannot be a recording directory. Do not silently switch
    // to the system temporary directory or overwrite the existing file.
    const auto occupied = folder / "mine.mkv";
    { std::ofstream(occupied, std::ios::binary) << "original"; }
    {
      StageCaptureFile destination;
      CHECK(!destination.open(directory, true, utf8(occupied)));
    }
    CHECK(cap.start_recording(utf8(occupied), 320, 240, 30, CaptureVideoCodec::H264));
    failed();
    CHECK(fs::file_size(occupied) == 8);
    CHECK(fs::remove(occupied) && fs::is_empty(folder));

    // No payload, audio only, or an IDR without parameter sets cannot create
    // a playable clip. An explicit cancellation has its own UI result.
    start();
    cap.stop_recording();
    failed();
    CHECK(fs::is_empty(folder));
    start(true);
    CHECK(cap.enqueue_audio_packet(silence, sizeof(silence), 5));
    CHECK(cap.enqueue_video_packet(black + 37, sizeof(black) - 37, 10, true));
    cap.flush();
    CHECK(cap.recording_requested() && !cap.is_recording());
    cap.stop_recording();
    failed();
    CHECK(fs::is_empty(folder));
    CHECK(cap.start_recording(directory, 320, 240, 30, CaptureVideoCodec::Av1));
    CHECK(cap.enqueue_video_packet(black, sizeof(black), 0, true));
    cap.stop_recording();
    failed();
    CHECK(fs::is_empty(folder));
    start();
    cap.stop_recording(true);
    cap.flush();
    CHECK(cap.take_notice().kind == Kind::RecordingCancelled && fs::is_empty(folder));

    start(true);
    CHECK(!cap.start_recording(directory, 320, 240, 30, CaptureVideoCodec::H264));
    CHECK(cap.enqueue_audio_packet(silence, sizeof(silence), 1));
    CHECK(cap.enqueue_video_packet(black, sizeof(black), 50, false));
    cap.flush();
    CHECK(!cap.is_recording() && cap.recording_requested());
    CHECK(cap.enqueue_video_packet(black, sizeof(black), 100000, true));
    cap.flush();
    CHECK(cap.is_recording() && cap.last_recording_path().empty());
    for (uint64_t pts : {100000, 100001, 220000})
      CHECK(cap.enqueue_audio_packet(silence, sizeof(silence), pts));
    CHECK(cap.enqueue_video_packet(black, sizeof(black), 250000, true));
    cap.stop_recording();
    CHECK(!cap.enqueue_video_packet(black, sizeof(black), 300000, true));
    cap.flush();
    const auto clip = cap.take_notice();
    CHECK(clip.kind == Kind::RecordingSaved && clip.path == cap.last_recording_path());
    read_recording(clip.path, true);

    // Stopping before the worker has opened the file must still drain the
    // accepted refresh. This session has no audio track.
    start();
    CHECK(!cap.enqueue_audio_packet(silence, sizeof(silence), 1));
    CHECK(cap.enqueue_video_packet(black, sizeof(black), 1, true));
    cap.stop_recording();
    cap.flush();
    const auto silent = cap.take_notice();
    CHECK(silent.kind == Kind::RecordingSaved && silent.path != clip.path);
    read_recording(silent.path, false);

    const auto check_codec = [&](CaptureVideoCodec codec, AVCodecID expected, const auto &refresh) {
      CHECK(cap.start_recording(directory, 320, 240, 30, codec, false));
      CHECK(cap.enqueue_video_packet(refresh, sizeof(refresh), 1, true));
      cap.stop_recording();
      cap.flush();
      const auto result = cap.take_notice();
      CHECK(result.kind == Kind::RecordingSaved);
      read_recording(result.path, false, expected);
      const auto *s = reinterpret_cast<const char8_t *>(result.path.data());
      const auto path = fs::path(std::u8string_view(s, result.path.size()));
      CHECK(path.parent_path() == folder && fs::remove(path));
    };
    check_codec(CaptureVideoCodec::Hevc, AV_CODEC_ID_HEVC, black_hevc);
    check_codec(CaptureVideoCodec::Av1, AV_CODEC_ID_AV1, black_av1);

    // Rejecting an oversized packet finalizes the intact prefix and still
    // surfaces the interruption. No invalid reference chain is appended.
    start();
    CHECK(cap.enqueue_video_packet(black, sizeof(black), 1, true));
    constexpr size_t limit = StageLocalCapture::kMaxRecordQueueBytes + 1;
    const auto large = std::make_unique_for_overwrite<uint8_t[]>(limit);
    CHECK(!cap.enqueue_video_packet(large.get(), limit, 10, false));
    cap.flush();
    const auto early = cap.take_notice();
    CHECK(early.kind == Kind::RecordingFailed && cap.dropped_packets() == 1);
    read_recording(early.path, false);

#if defined(__linux__)
    // Only the current test process is affected. A zero soft limit makes the
    // buffered cluster/trailer fail after the initial header had succeeded.
    start();
    CHECK(cap.enqueue_video_packet(black, sizeof(black), 1, true));
    cap.flush();
    CHECK(cap.is_recording());
    rlimit initial {};
    CHECK(getrlimit(RLIMIT_FSIZE, &initial) == 0);
    const auto previous = std::signal(SIGXFSZ, SIG_IGN);
    CHECK(previous != SIG_ERR);
    const rlimit blocked {0, initial.rlim_max};
    CHECK(setrlimit(RLIMIT_FSIZE, &blocked) == 0);
    cap.stop_recording();
    cap.flush();
    CHECK(setrlimit(RLIMIT_FSIZE, &initial) == 0);
    CHECK(std::signal(SIGXFSZ, previous) != SIG_ERR);
    failed();
#endif

    for (const auto &item : {clip, silent, early}) {
      const auto *s = reinterpret_cast<const char8_t *>(item.path.data());
      const auto path = fs::path(std::u8string_view(s, item.path.size()));
      CHECK(path.parent_path() == folder && fs::remove(path));
    }
    CHECK(fs::is_empty(folder));
  }
#endif
}

int main() {
  const auto name = "vv_stage_recording_" + std::to_string(std::chrono::steady_clock::now().time_since_epoch().count());
  const auto root = fs::temp_directory_path() / name;
  CHECK(fs::create_directory(root));
  const auto folder = root / u8"\u5f55\u5236";
  CHECK(fs::create_directory(folder));
#if defined(VIBE_HAS_AVFORMAT)
  verify_recording(folder);
#else
  StageLocalCapture cap;
  CHECK(!cap.recording_available());
  CHECK(!cap.start_recording(utf8(folder), 320, 240, 30, CaptureVideoCodec::H264));
  CHECK(!cap.start_recording(utf8(folder), 320, 240, 30, CaptureVideoCodec::Av1));
  CHECK(!cap.recording_requested() && cap.last_recording_path().empty());
#endif
  CHECK(fs::remove(folder) && fs::remove(root));
  return 0;
}
