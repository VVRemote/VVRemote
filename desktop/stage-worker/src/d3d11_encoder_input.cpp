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
    av_frame_free(&mapped_);
    for (auto &frame : slots_) av_frame_free(&frame);
    av_buffer_unref(&d3d11_frames_);
  }

  bool D3D11EncoderInput::open(AVCodecContext &ctx, ID3D11Texture2D *src, bool fuse, bool spatial,
                               bool qsv) {
    if (!src) return false;
    av_frame_free(&mapped_);
    for (auto &frame : slots_) av_frame_free(&frame);
    av_buffer_unref(&d3d11_frames_);
    qsv_ = false;

    D3D11_TEXTURE2D_DESC desc {};
    src->GetDesc(&desc);
    format_ = desc.Format;
    if (format_ != DXGI_FORMAT_B8G8R8A8_UNORM && format_ != DXGI_FORMAT_R16G16B16A16_FLOAT) return false;
    width_ = desc.Width;
    height_ = desc.Height;
    src->GetDevice(&device_);
    spatial_ = spatial;
    if (!converter_.open(device_.Get(), spatial ? ctx.width : width_, spatial ? ctx.height : height_,
                         ctx.width, ctx.height,
                         DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12)) return false;
    if (fuse) (void) fused_.open(device_.Get(), spatial);

    AVBufferRef *d3d11_device = video::share_device(device_.Get());
    if (!d3d11_device) return false;
    AVBufferRef *d3d11_frames = av_hwframe_ctx_alloc(d3d11_device);
    if (!d3d11_frames) {
      av_buffer_unref(&d3d11_device);
      return false;
    }
    auto *frames = reinterpret_cast<AVHWFramesContext *>(d3d11_frames->data);
    frames->format = AV_PIX_FMT_D3D11;
    frames->sw_format = AV_PIX_FMT_NV12;
    frames->width = ctx.width;
    frames->height = ctx.height;
    // Individual textures: some encoders cannot address array slices.
    frames->initial_pool_size = 0;
    auto *d3d = static_cast<AVD3D11VAFramesContext *>(frames->hwctx);
    d3d->BindFlags = D3D11_BIND_RENDER_TARGET;
    if (fused_.available()) d3d->BindFlags |= D3D11_BIND_UNORDERED_ACCESS;
    if (av_hwframe_ctx_init(d3d11_frames) < 0) {
      av_buffer_unref(&d3d11_frames);
      av_buffer_unref(&d3d11_device);
      return false;
    }

    if (qsv) {
      AVBufferRef *qsv_device = video::derive_qsv_device(d3d11_device);
      av_buffer_unref(&d3d11_device);
      if (!qsv_device) {
        av_buffer_unref(&d3d11_frames);
        return false;
      }
      AVBufferRef *qsv_frames = nullptr;
      if (av_hwframe_ctx_create_derived(&qsv_frames, AV_PIX_FMT_QSV, qsv_device, d3d11_frames, 0) < 0) {
        av_buffer_unref(&qsv_frames);
        av_buffer_unref(&qsv_device);
        av_buffer_unref(&d3d11_frames);
        return false;
      }
      av_buffer_unref(&qsv_device);
      d3d11_frames_ = d3d11_frames;
      ctx.hw_frames_ctx = qsv_frames;
      ctx.pix_fmt = AV_PIX_FMT_QSV;
      qsv_ = true;
    } else {
      av_buffer_unref(&d3d11_device);
      ctx.hw_frames_ctx = d3d11_frames;
      ctx.pix_fmt = AV_PIX_FMT_D3D11;
    }
    set_desktop_sdr(ctx);
    return true;
  }

  AVFrame *D3D11EncoderInput::map_output_slot(AVCodecContext &ctx, AVFrame *slot) noexcept {
    if (!qsv_) return slot;
    if (!mapped_) {
      mapped_ = av_frame_alloc();
      if (!mapped_) return nullptr;
    }
    mapped_->format = AV_PIX_FMT_QSV;
    mapped_->hw_frames_ctx = av_buffer_ref(ctx.hw_frames_ctx);
    if (!mapped_->hw_frames_ctx || av_hwframe_map(mapped_, slot, AV_HWFRAME_MAP_READ) < 0) {
      av_frame_unref(mapped_);
      return nullptr;
    }
    mapped_->colorspace = ctx.colorspace;
    mapped_->color_range = ctx.color_range;
    mapped_->color_primaries = ctx.color_primaries;
    mapped_->color_trc = ctx.color_trc;
    return mapped_;
  }

  bool D3D11EncoderInput::matches(ID3D11Texture2D *src) const noexcept {
    if (!src) return false;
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
    // Release our previous mapped view before checking slot writability so only
    // in-flight encoder references keep a D3D11 slot busy.
    if (mapped_) av_frame_unref(mapped_);
    AVBufferRef *alloc_frames = qsv_ ? d3d11_frames_ : ctx.hw_frames_ctx;
    if (!alloc_frames) return nullptr;
    // The codec may retain frames. Never overwrite a live reference and
    // never grow an unlimited surface queue when a driver stalls.
    for (auto &slot : slots_) {
      if (!slot) {
        slot = av_frame_alloc();
        if (!slot || av_hwframe_get_buffer(alloc_frames, slot, 0) < 0) {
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
        return map_output_slot(ctx, slot);
      }
      if (format_ == DXGI_FORMAT_R16G16B16A16_FLOAT) {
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
      return map_output_slot(ctx, slot);
    }
    return nullptr;
  }

}  // namespace vibe::host_daemon
#endif
