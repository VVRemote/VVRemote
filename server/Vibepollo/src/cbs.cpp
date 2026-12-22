/**
 * @file src/cbs.cpp
 * @brief FFmpeg Coded Bitstream (CBS) H.264 & HEVC SPS VUI zero-reorder validation and injection.
 *
 * Ensures hardware encoders (NVENC / AMF / QSV / VAAPI) never trigger 4–8 frame (`33..66 ms`)
 * MediaCodec / VideoToolbox reorder buffering when they emit color-only VUI without
 * `bitstream_restriction_flag = 1` or leave `sps_max_num_reorder_pics > 0`.
 */
extern "C" {
#include <libavcodec/avcodec.h>
#include <libavcodec/cbs_h264.h>
#include <libavcodec/cbs_h265.h>
#include <libavcodec/h264_levels.h>
#include <libavutil/pixdesc.h>
}

#include "cbs.h"
#include "cbs_sps_policy.h"
#include "logging.h"
#include "utility.h"

using namespace std::literals;

namespace cbs {
  namespace {
    [[nodiscard]] bool has_explicit_avctx_color(const AVCodecContext *avctx) noexcept {
      if (avctx == nullptr) {
        return false;
      }
      return avctx->color_primaries != AVCOL_PRI_UNSPECIFIED ||
             avctx->color_trc != AVCOL_TRC_UNSPECIFIED ||
             avctx->colorspace != AVCOL_SPC_UNSPECIFIED;
    }
  }  // namespace

  void close(CodedBitstreamContext *c) {
    ff_cbs_close(&c);
  }

  using ctx_t = util::safe_ptr<CodedBitstreamContext, close>;

  class frag_t: public CodedBitstreamFragment {
  public:
    frag_t(frag_t &&o) {
      std::copy((std::uint8_t *) &o, (std::uint8_t *) (&o + 1), (std::uint8_t *) this);

      o.data = nullptr;
      o.units = nullptr;
    }

    frag_t() {
      std::fill_n((std::uint8_t *) this, sizeof(*this), 0);
    }

    frag_t &operator=(frag_t &&o) {
      std::copy((std::uint8_t *) &o, (std::uint8_t *) (&o + 1), (std::uint8_t *) this);

      o.data = nullptr;
      o.units = nullptr;

      return *this;
    }

    ~frag_t() {
      if (data || units) {
        ff_cbs_fragment_free(this);
      }
    }
  };

  util::buffer_t<std::uint8_t> write(cbs::ctx_t &cbs_ctx, std::uint8_t nal, void *uh, AVCodecID codec_id) {
    cbs::frag_t frag;
    auto err = ff_cbs_insert_unit_content(&frag, -1, nal, uh, nullptr);
    if (err < 0) {
      char err_str[AV_ERROR_MAX_STRING_SIZE] {0};
      BOOST_LOG(error) << "Could not insert NAL unit SPS: "sv << av_make_error_string(err_str, AV_ERROR_MAX_STRING_SIZE, err);

      return {};
    }

    err = ff_cbs_write_fragment_data(cbs_ctx.get(), &frag);
    if (err < 0) {
      char err_str[AV_ERROR_MAX_STRING_SIZE] {0};
      BOOST_LOG(error) << "Could not write fragment data: "sv << av_make_error_string(err_str, AV_ERROR_MAX_STRING_SIZE, err);

      return {};
    }

    util::buffer_t<std::uint8_t> data {frag.data_size};
    std::copy_n(frag.data, frag.data_size, std::begin(data));

    return data;
  }

  util::buffer_t<std::uint8_t> write(std::uint8_t nal, void *uh, AVCodecID codec_id) {
    cbs::ctx_t cbs_ctx;
    ff_cbs_init(&cbs_ctx, codec_id, nullptr);

    return write(cbs_ctx, nal, uh, codec_id);
  }

  h264_t make_sps_h264(const AVCodecContext *avctx, const AVPacket *packet) {
    if (avctx == nullptr || packet == nullptr) {
      return {};
    }
    cbs::ctx_t ctx;
    if (ff_cbs_init(&ctx, AV_CODEC_ID_H264, nullptr)) {
      return {};
    }

    cbs::frag_t frag;
    int err = ff_cbs_read_packet(ctx.get(), &frag, packet);
    if (err < 0) {
      char err_str[AV_ERROR_MAX_STRING_SIZE] {0};
      BOOST_LOG(error) << "Couldn't read packet: "sv << av_make_error_string(err_str, AV_ERROR_MAX_STRING_SIZE, err);

      return {};
    }

    auto *h264_priv = static_cast<CodedBitstreamH264Context *>(ctx->priv_data);
    auto *sps_p = h264_priv ? h264_priv->active_sps : nullptr;
    if (sps_p == nullptr) {
      return {};
    }

    // H264RawSPS is too large for safe stack allocation across worker threads.
    auto sps = std::make_unique<H264RawSPS>(*sps_p);
    policy::enforce_h264_zero_reorder_vui(
      *sps,
      avctx->refs,
      has_explicit_avctx_color(avctx),
      avctx->color_range == AVCOL_RANGE_JPEG,
      static_cast<uint8_t>(avctx->color_primaries),
      static_cast<uint8_t>(avctx->color_trc),
      static_cast<uint8_t>(avctx->colorspace)
    );

    cbs::ctx_t write_ctx;
    ff_cbs_init(&write_ctx, AV_CODEC_ID_H264, nullptr);

    return h264_t {
      write(write_ctx, sps->nal_unit_header.nal_unit_type, (void *) &sps->nal_unit_header, AV_CODEC_ID_H264),
      write(ctx, sps_p->nal_unit_header.nal_unit_type, (void *) &sps_p->nal_unit_header, AV_CODEC_ID_H264)
    };
  }

  hevc_t make_sps_hevc(const AVCodecContext *avctx, const AVPacket *packet) {
    if (avctx == nullptr || packet == nullptr) {
      return {};
    }
    cbs::ctx_t ctx;
    if (ff_cbs_init(&ctx, AV_CODEC_ID_H265, nullptr)) {
      return {};
    }

    cbs::frag_t frag;
    int err = ff_cbs_read_packet(ctx.get(), &frag, packet);
    if (err < 0) {
      char err_str[AV_ERROR_MAX_STRING_SIZE] {0};
      BOOST_LOG(error) << "Couldn't read packet: "sv << av_make_error_string(err_str, AV_ERROR_MAX_STRING_SIZE, err);

      return {};
    }

    auto *hevc_priv = static_cast<CodedBitstreamH265Context *>(ctx->priv_data);
    auto *vps_p = hevc_priv ? hevc_priv->active_vps : nullptr;
    auto *sps_p = hevc_priv ? hevc_priv->active_sps : nullptr;
    if (vps_p == nullptr || sps_p == nullptr) {
      return {};
    }

    // H265RawSPS and H265RawVPS are too large for safe stack allocation across worker threads.
    auto sps = std::make_unique<H265RawSPS>(*sps_p);
    auto vps = std::make_unique<H265RawVPS>(*vps_p);

    policy::enforce_hevc_zero_reorder_sps_and_vui(
      *sps,
      *vps,
      avctx->refs,
      has_explicit_avctx_color(avctx),
      avctx->color_range == AVCOL_RANGE_JPEG,
      static_cast<uint8_t>(avctx->color_primaries),
      static_cast<uint8_t>(avctx->color_trc),
      static_cast<uint8_t>(avctx->colorspace)
    );

    cbs::ctx_t write_ctx;
    ff_cbs_init(&write_ctx, AV_CODEC_ID_H265, nullptr);

    return hevc_t {
      nal_t {
        write(write_ctx, vps->nal_unit_header.nal_unit_type, (void *) &vps->nal_unit_header, AV_CODEC_ID_H265),
        write(ctx, vps_p->nal_unit_header.nal_unit_type, (void *) &vps_p->nal_unit_header, AV_CODEC_ID_H265),
      },
      nal_t {
        write(write_ctx, sps->nal_unit_header.nal_unit_type, (void *) &sps->nal_unit_header, AV_CODEC_ID_H265),
        write(ctx, sps_p->nal_unit_header.nal_unit_type, (void *) &sps_p->nal_unit_header, AV_CODEC_ID_H265),
      },
    };
  }

  bool validate_sps(const AVPacket *packet, int codec_id) {
    if (packet == nullptr || (codec_id != AV_CODEC_ID_H264 && codec_id != AV_CODEC_ID_H265)) {
      return false;
    }
    cbs::ctx_t ctx;
    if (ff_cbs_init(&ctx, static_cast<AVCodecID>(codec_id), nullptr)) {
      return false;
    }

    cbs::frag_t frag;
    int err = ff_cbs_read_packet(ctx.get(), &frag, packet);
    if (err < 0) {
      char err_str[AV_ERROR_MAX_STRING_SIZE] {0};
      BOOST_LOG(error) << "Couldn't read packet: "sv << av_make_error_string(err_str, AV_ERROR_MAX_STRING_SIZE, err);

      return false;
    }

    if (codec_id == AV_CODEC_ID_H264) {
      const auto *h264 = static_cast<const CodedBitstreamH264Context *>(ctx->priv_data);
      return h264 != nullptr && policy::validate_h264_zero_reorder_sps(h264->active_sps);
    }

    const auto *hevc = static_cast<const CodedBitstreamH265Context *>(ctx->priv_data);
    return hevc != nullptr && policy::validate_hevc_zero_reorder_sps(hevc->active_sps);
  }

}  // namespace cbs
