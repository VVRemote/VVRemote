#include "d3d11_encoder_input.h"
#include "desktop_sdr.h"
#include "host_session_display.h"

#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
extern "C" {
  #include <libavcodec/avcodec.h>
  #include <libavutil/hwcontext.h>
  #include <libavutil/hwcontext_d3d11va.h>
}

namespace vibe::host_daemon {

  D3D11EncoderInput::~D3D11EncoderInput() {
    for (auto &frame : slots_) av_frame_free(&frame);
  }

  bool D3D11EncoderInput::open(AVCodecContext &ctx, ID3D11Texture2D *src, bool fuse, bool spatial,
                               bool hdr10) {
    D3D11_TEXTURE2D_DESC desc {};
    src->GetDesc(&desc);
    format_ = desc.Format;
    if (format_ != DXGI_FORMAT_B8G8R8A8_UNORM && format_ != DXGI_FORMAT_R16G16B16A16_FLOAT) return false;
    width_ = desc.Width;
    height_ = desc.Height;
    src->GetDevice(&device_);
    hdr10_ = hdr10;
    spatial_ = spatial && !hdr10;
    if (hdr10_) {
      if (fuse) (void) fused_.open(device_.Get(), false, true);
      const bool vp_ok = converter_.open(device_.Get(), width_, height_, ctx.width, ctx.height,
                                         format_, DXGI_FORMAT_P010, true, false, true, true);
      if (!fused_.available() && !vp_ok) return false;
    } else {
      if (!converter_.open(device_.Get(), spatial_ ? ctx.width : width_, spatial_ ? ctx.height : height_,
                           ctx.width, ctx.height,
                           DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12)) return false;
      if (fuse) (void) fused_.open(device_.Get(), spatial_, false);
    }

    AVBufferRef *device = video::share_device(device_.Get());
    if (!device) return false;
    ctx.hw_frames_ctx = av_hwframe_ctx_alloc(device);
    av_buffer_unref(&device);
    if (!ctx.hw_frames_ctx) return false;
    auto *frames = reinterpret_cast<AVHWFramesContext *>(ctx.hw_frames_ctx->data);
    frames->format = AV_PIX_FMT_D3D11;
    frames->sw_format = hdr10_ ? AV_PIX_FMT_P010LE : AV_PIX_FMT_NV12;
    frames->width = ctx.width;
    frames->height = ctx.height;
    // Individual textures: some encoders cannot address array slices.
    frames->initial_pool_size = 0;
    auto *d3d = static_cast<AVD3D11VAFramesContext *>(frames->hwctx);
    d3d->BindFlags = D3D11_BIND_RENDER_TARGET;
    if (fused_.available()) d3d->BindFlags |= D3D11_BIND_UNORDERED_ACCESS;
    if (av_hwframe_ctx_init(ctx.hw_frames_ctx) < 0) return false;
    ctx.pix_fmt = AV_PIX_FMT_D3D11;
    if (hdr10_) set_desktop_hdr10(ctx);
    else set_desktop_sdr(ctx);
    return true;
  }

  bool D3D11EncoderInput::matches(ID3D11Texture2D *src, bool hdr10) const noexcept {
    if (!src || hdr10_ != hdr10) return false;
    D3D11_TEXTURE2D_DESC desc {};
    src->GetDesc(&desc);
    Microsoft::WRL::ComPtr<ID3D11Device> device;
    src->GetDevice(&device);
    return device.Get() == device_.Get() && desc.Width == width_ && desc.Height == height_ &&
           desc.Format == format_;
  }

  AVFrame *D3D11EncoderInput::convert(AVCodecContext &ctx, ID3D11Texture2D *src, bool stretch, float white,
                                     uint32_t logical_width,uint32_t logical_height) {
    used_fusion_ = false;
    // The codec may retain frames. Never overwrite a live reference and
    // never grow an unlimited surface queue when a driver stalls.
    for (auto &slot : slots_) {
      if (!slot) {
        slot = av_frame_alloc();
        if (!slot || av_hwframe_get_buffer(ctx.hw_frames_ctx, slot, 0) < 0) {
          av_frame_free(&slot);
          return nullptr;
        }
        slot->colorspace = ctx.colorspace;
        slot->color_range = ctx.color_range;
        slot->color_primaries = ctx.color_primaries;
        slot->color_trc = ctx.color_trc;
      }
      if (!av_frame_is_writable(slot)) continue;
      auto *texture = reinterpret_cast<ID3D11Texture2D *>(slot->data[0]);
      StreamViewport area {0, 0, int(width_), int(height_)};
      area.fit(int(logical_width),int(logical_height),stretch);
      if (fused_.available() && fused_.convert(src, texture, area, white)) {
        used_fusion_ = true;
        return slot;
      }
      if (!hdr10_ && format_ == DXGI_FORMAT_R16G16B16A16_FLOAT) {
        Microsoft::WRL::ComPtr<ID3D11DeviceContext> context;
        device_->GetImmediateContext(&context);
        src = fallback_sdr_.convert(device_.Get(), context.Get(), src, white, {});
        if (!src) return nullptr;
      }
      if (spatial_) {
        if (!intermediate_.ensure(device_.Get(),ctx.width,ctx.height) ||
            !spatial_mapper_.draw(src,intermediate_.target(),
                {logical_width,width_,UINT(area.left),UINT(area.content_w)},
                {logical_height,height_,UINT(area.top),UINT(area.content_h)})) return nullptr;
        src=intermediate_.get();
        area.left=area.top=0;
        area.content_w=ctx.width;
        area.content_h=ctx.height;
      }
      const RECT dst {area.left, area.top, area.left + area.content_w, area.top + area.content_h};
      if (!converter_.blit(src, 0, texture, dst)) return nullptr;
      return slot;
    }
    return nullptr;
  }

}  // namespace vibe::host_daemon
#endif
