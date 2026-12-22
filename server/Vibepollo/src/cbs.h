/**
 * @file src/cbs.h
 * @brief Declarations for FFmpeg Coded Bitstream (CBS) H.264/HEVC zero-reorder SPS VUI rewriting.
 */
#pragma once

#include "utility.h"

struct AVPacket;
struct AVCodecContext;

namespace cbs {

  struct nal_t {
    util::buffer_t<std::uint8_t> _new;
    util::buffer_t<std::uint8_t> old;
  };

  struct hevc_t {
    nal_t vps;
    nal_t sps;
  };

  struct h264_t {
    nal_t sps;
  };

  hevc_t make_sps_hevc(const AVCodecContext *ctx, const AVPacket *packet);
  h264_t make_sps_h264(const AVCodecContext *ctx, const AVPacket *packet);

  /**
   * @brief Validates that the active H.264 or HEVC SPS in `packet` explicitly signals
   *        `vui_parameters_present_flag == 1`, `bitstream_restriction_flag == 1`, and
   *        zero reorder pictures (`max_num_reorder_frames == 0` / `sps_max_num_reorder_pics == 0`).
   * @param packet   IDR packet containing parameter sets to inspect.
   * @param codec_id `AV_CODEC_ID_H264` or `AV_CODEC_ID_H265`.
   * @return `true` only if zero-reorder VUI restrictions are already compliant; `false` when
   *         Vibepollo must rewrite the SPS via `make_sps_h264()` / `make_sps_hevc()`.
   */
  bool validate_sps(const AVPacket *packet, int codec_id);

}  // namespace cbs
