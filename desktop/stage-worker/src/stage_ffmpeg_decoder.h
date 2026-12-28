/**
 * @file desktop/stage-worker/src/stage_ffmpeg_decoder.h
 * @brief Low-latency FFmpeg hardware/software video decoder (D3D11VA, DXVA2, VAAPI, VideoToolbox)
 *        and 48 kHz Opus downlink audio decoder for `vv-stage-worker`.
 */
#pragma once

#include <cstdint>
#include <functional>
#include <memory>
#include <string>
#include <utility>
#include <vector>

#include "vsp_stream_transport.h"

#if defined(_WIN32)
struct ID3D11Device;
struct ID3D11Texture2D;
#endif

namespace vibe::stage {

  enum class DecodedSurfaceFormat : uint8_t {
    None = 0,
    Yuv420p = 1,
    Nv12 = 2,
    D3d11 = 3,
    VideoToolbox = 4,
    Bgra444 = 5,  // Packed SDR pixels converted directly from YUV444P.
  };

  struct DecodedVideoSurface {
    DecodedSurfaceFormat format = DecodedSurfaceFormat::None;
#if defined(_WIN32)
    // Retained by the decoder until the next decoded frame. Never CPU-map it.
    ID3D11Texture2D *texture = nullptr;
    uint32_t slice_index = 0;
#elif defined(__APPLE__)
    // Borrowed CVPixelBufferRef, backed by a retained AVFrame. The Metal
    // presenter takes a separate reference for each submitted GPU command.
    void *pixel_buffer = nullptr;
#endif
    bool bt2020 = false;
    bool hdr_pq = false;
    bool bt709 = true;
    bool full_range = false;
    uint32_t frame_id = 0;
    uint32_t decode_us = 0;
    int64_t queue_us = -1;
    uint8_t track_id = 0;
    uint32_t width = 0;
    uint32_t height = 0;
    // Nonzero only for a negotiated spatial projection.
    uint32_t logical_width = 0, logical_height = 0;
    uint32_t y_stride = 0;
    uint32_t u_stride = 0;
    uint32_t v_stride = 0;
    std::vector<uint8_t> y_plane;  // Packed BGRA with byte pitch y_stride for Bgra444.
    std::vector<uint8_t> u_plane;  // UV interleaved plane when `format == Nv12`
    std::vector<uint8_t> v_plane;
  };

  class StageFfmpegVideoDecoder {
  public:
    StageFfmpegVideoDecoder();
    ~StageFfmpegVideoDecoder();

    StageFfmpegVideoDecoder(const StageFfmpegVideoDecoder &) = delete;
    StageFfmpegVideoDecoder &operator=(const StageFfmpegVideoDecoder &) = delete;

#if defined(_WIN32)
    // Set once, before submitting the first packet. The decoder retains a reference.
    void set_render_device(ID3D11Device *device);
#elif defined(__APPLE__)
    void set_metal_output(bool enabled) noexcept;
#endif
#if defined(_WIN32) || defined(__APPLE__)
    bool fallback_to_cpu_surfaces();
#endif

    using PacketTap = std::function<void(const uint8_t *, size_t, uint64_t, bool)>;
    void set_packet_tap(PacketTap tap) { packet_tap_ = std::move(tap); }
    [[nodiscard]] uint8_t active_codec_code() const noexcept;
    [[nodiscard]] bool active_yuv444() const noexcept;
    /// Borrow an existing software frame, or read back just the current GPU
    /// frame into scratch. Does not change the decoder or the live surface.
    [[nodiscard]] const DecodedVideoSurface *screenshot_surface(DecodedVideoSurface &scratch);
    /// 0 for matching output, 1 when pending, -1 for a damaged reference
    /// chain (resume at a keyframe), VIBE_ERR_EINVAL for invalid setup.
    int decode_annex_b_slice(const VibeCSliceView &slice);
    void restart_stream();

    [[nodiscard]] bool has_new_frame() const noexcept;
    [[nodiscard]] const DecodedVideoSurface &consume_latest_surface() noexcept;
    [[nodiscard]] uint32_t last_decode_dur_us() const noexcept;
    [[nodiscard]] uint64_t frames_decoded() const noexcept;
    [[nodiscard]] std::string active_decoder_label() const;

  private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
    PacketTap packet_tap_;
  };

  class StageFfmpegAudioDecoder {
  public:
    StageFfmpegAudioDecoder();
    ~StageFfmpegAudioDecoder();

    StageFfmpegAudioDecoder(const StageFfmpegAudioDecoder &) = delete;
    StageFfmpegAudioDecoder &operator=(const StageFfmpegAudioDecoder &) = delete;

    /// Decodes an Opus (2.0 stereo or 5.1/7.1 multistream) audio packet into interleaved
    /// 48 kHz `float` PCM samples matching `channels_mask` (`0x0003U`, `0x003FU`, `0x063FU`).
    bool decode_opus_packet(
      const uint8_t *opus_data,
      std::size_t opus_len,
      std::vector<float> &out_interleaved_f32,
      uint16_t channels_mask = 0x0003U
    );
    [[nodiscard]] uint32_t active_channels() const noexcept;
    [[nodiscard]] uint16_t active_channels_mask() const noexcept;
    void reset() noexcept;

  private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
  };

}  // namespace vibe::stage
