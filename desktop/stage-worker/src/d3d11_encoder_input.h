#pragma once

#include "d3d11_video.h"
#include "d3d11_fused_color.h"
#include "d3d11_sdr.h"

#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
struct AVCodecContext;
struct AVFrame;

namespace vibe::host_daemon {

  class D3D11EncoderInput {
  public:
    D3D11EncoderInput() = default;
    ~D3D11EncoderInput();
    D3D11EncoderInput(const D3D11EncoderInput &) = delete;
    D3D11EncoderInput &operator=(const D3D11EncoderInput &) = delete;

    bool open(AVCodecContext &ctx, ID3D11Texture2D *src, bool fuse = false, bool spatial = false,
              bool qsv = false, bool hdr10 = false);
    bool matches(ID3D11Texture2D *src, bool hdr10 = false) const noexcept;
    AVFrame *convert(AVCodecContext &ctx, ID3D11Texture2D *src, bool stretch, float white,
                     uint32_t logical_width,uint32_t logical_height, uint64_t prepared = 0);
    // Record both the capture-owned snapshot and a writable encoder slot
    // while the producer still owns the source. A ticket is consumed once.
    uint64_t prepare_snapshot(AVCodecContext &ctx, ID3D11Texture2D *src, ID3D11Texture2D *snapshot);
    [[nodiscard]] bool used_fusion() const noexcept { return used_fusion_; }
    [[nodiscard]] uint64_t adapter_luid() const noexcept { return adapter_luid_; }

  private:
    struct Slot {
      AVFrame *texture = nullptr;
      AVFrame *mapped = nullptr;
    };
    AVFrame *prepare_slot(AVCodecContext &ctx, Slot &slot) noexcept;

    Microsoft::WRL::ComPtr<ID3D11Device> device_;
    uint64_t adapter_luid_ = 0;
    uint64_t serial_ = 0;
    AVFrame *pending_ = nullptr;
    ID3D11Texture2D *prepared_snapshot_ = nullptr;
    uint32_t width_ = 0;
    uint32_t height_ = 0;
    DXGI_FORMAT format_ = DXGI_FORMAT_UNKNOWN;
    bool used_fusion_ = false;
    bool spatial_ = false;
    bool hdr10_ = false;
    video::SpatialTexture intermediate_;
    video::SpatialFilter spatial_mapper_;
    ScRgbToSdr fallback_sdr_;
    FusedColor fused_;
    video::VideoProcessor converter_;
    AVBufferRef *d3d11_frames_ = nullptr;
    std::array<Slot, 4> slots_ {};
  };

}  // namespace vibe::host_daemon
#endif
