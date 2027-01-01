#include "d3d11_encoder_input.h"
#include "desktop_sdr.h"
#include "host_session_display.h"

#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
#include <bit>
extern "C" {
  #include <libavcodec/avcodec.h>
  #include <libavutil/hwcontext.h>
  #include <libavutil/hwcontext_d3d11va.h>
}

namespace vibe::host_daemon {

  namespace {
    constexpr int direct_read = AV_HWFRAME_MAP_READ | AV_HWFRAME_MAP_DIRECT;
  }

  D3D11EncoderInput::~D3D11EncoderInput() {
    for (auto &slot : slots_) {
      av_frame_free(&slot.mapped);
      av_frame_free(&slot.texture);
    }
    av_buffer_unref(&d3d11_frames_);
  }

  bool D3D11EncoderInput::open(AVCodecContext &ctx, ID3D11Texture2D *src, bool fuse, bool spatial,
                               bool qsv, bool hdr10) {
    if (!src || device_ || ctx.hw_frames_ctx) return false;
    D3D11_TEXTURE2D_DESC desc {};
    src->GetDesc(&desc);
    format_ = desc.Format;
    if (format_ != DXGI_FORMAT_B8G8R8A8_UNORM && format_ != DXGI_FORMAT_R16G16B16A16_FLOAT) return false;
    width_ = desc.Width;
    height_ = desc.Height;
    src->GetDevice(&device_);
    Microsoft::WRL::ComPtr<IDXGIDevice> dxgi;
    Microsoft::WRL::ComPtr<IDXGIAdapter> owner;
    DXGI_ADAPTER_DESC adapter {};
    if (SUCCEEDED(device_.As(&dxgi)) && SUCCEEDED(dxgi->GetAdapter(&owner)) &&
        SUCCEEDED(owner->GetDesc(&adapter))) adapter_luid_ = std::bit_cast<uint64_t>(adapter.AdapterLuid);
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
    d3d11_frames_ = av_hwframe_ctx_alloc(device);
    av_buffer_unref(&device);
    if (!d3d11_frames_) return false;
    auto *frames = reinterpret_cast<AVHWFramesContext *>(d3d11_frames_->data);
    frames->format = AV_PIX_FMT_D3D11;
    frames->sw_format = hdr10_ ? AV_PIX_FMT_P010LE : AV_PIX_FMT_NV12;
    // Match the 16-pixel backing allocation used by FFmpeg's QSV child
    // device. Keep the visible crop in the codec and submitted frame.
    frames->width = qsv ? (ctx.width + 15) & ~15 : ctx.width;
    frames->height = qsv ? (ctx.height + 15) & ~15 : ctx.height;
    // Individual textures: some encoders cannot address array slices.
    frames->initial_pool_size = 0;
    auto *d3d = static_cast<AVD3D11VAFramesContext *>(frames->hwctx);
    d3d->BindFlags = D3D11_BIND_RENDER_TARGET;
    if (fused_.available()) d3d->BindFlags |= D3D11_BIND_UNORDERED_ACCESS;
    if (av_hwframe_ctx_init(d3d11_frames_) < 0) return false;
    if (qsv) {
      auto *qsv_device = video::derive_qsv_device(frames->device_ref);
      if (!qsv_device) return false;
      const int rc = av_hwframe_ctx_create_derived(&ctx.hw_frames_ctx, AV_PIX_FMT_QSV,
                                                  qsv_device, d3d11_frames_, direct_read);
      av_buffer_unref(&qsv_device);
      if (rc < 0) return false;
      ctx.pix_fmt = AV_PIX_FMT_QSV;
      // Some runtimes can derive the device but cannot map individual
      // textures. Reject those before replacing a working encoder.
      if (!prepare_slot(ctx, slots_.front())) return false;
    } else {
      ctx.hw_frames_ctx = av_buffer_ref(d3d11_frames_);
      if (!ctx.hw_frames_ctx) return false;
      ctx.pix_fmt = AV_PIX_FMT_D3D11;
    }
    if (hdr10_) set_desktop_hdr10(ctx);
    else set_desktop_sdr(ctx);
    return true;
  }

  AVFrame *D3D11EncoderInput::prepare_slot(AVCodecContext &ctx, Slot &slot) noexcept {
    if (!slot.texture) {
      slot.texture = av_frame_alloc();
      if (!slot.texture || av_hwframe_get_buffer(d3d11_frames_, slot.texture, 0) < 0) {
        av_frame_free(&slot.texture);
        return nullptr;
      }
      if (hdr10_) set_desktop_hdr10(*slot.texture);
      else set_desktop_sdr(*slot.texture);
    }
    if (ctx.pix_fmt != AV_PIX_FMT_QSV) return slot.texture;

    // The mapped frame retains the source. Map once per bounded slot and
    // track encoder references on the view actually sent to avcodec.
    if (!slot.mapped) {
      auto *view = av_frame_alloc();
      if (!view) return nullptr;
      view->format = AV_PIX_FMT_QSV;
      view->hw_frames_ctx = av_buffer_ref(ctx.hw_frames_ctx);
      if (!view->hw_frames_ctx || av_hwframe_map(view, slot.texture, direct_read) < 0 ||
          !view->data[3] || !av_frame_is_writable(view)) {
        av_frame_free(&view);
        return nullptr;
      }
      view->width = ctx.width;
      view->height = ctx.height;
      if (hdr10_) set_desktop_hdr10(*view);
      else set_desktop_sdr(*view);
      slot.mapped = view;
    }
    return slot.mapped;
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

  uint64_t D3D11EncoderInput::prepare_snapshot(AVCodecContext &ctx, ID3D11Texture2D *src,
                                                ID3D11Texture2D *snapshot) {
    pending_ = nullptr;
    if (!snapshot || !src || !fused_.available() || spatial_ || hdr10_ || !d3d11_frames_ ||
        format_ != DXGI_FORMAT_B8G8R8A8_UNORM || ctx.width != int(width_) || ctx.height != int(height_) ||
        !matches(src) || !matches(snapshot)) return 0;
    StreamViewport area {0, 0, int(width_), int(height_)};
    area.fit(ctx.width, ctx.height);
    for (auto &slot : slots_) {
      auto *frame = prepare_slot(ctx, slot);
      if (!frame) return 0;
      if (!av_frame_is_writable(frame)) continue;
      auto *dst = reinterpret_cast<ID3D11Texture2D *>(slot.texture->data[0]);
      if (!fused_.convert(src, dst, area, 1.f, snapshot)) return 0;
      prepared_snapshot_ = snapshot;
      pending_ = frame;
      if (++serial_ == 0) ++serial_;
      return serial_;
    }
    return 0;
  }

  AVFrame *D3D11EncoderInput::convert(AVCodecContext &ctx, ID3D11Texture2D *src, bool stretch, float white,
                                     uint32_t logical_width,uint32_t logical_height, uint64_t prepared) {
    auto *ready = pending_;
    pending_ = nullptr;
    if (prepared && ready && prepared == serial_ && src == prepared_snapshot_ &&
        logical_width == width_ && logical_height == height_ && av_frame_is_writable(ready)) {
      used_fusion_ = true;
      return ready;
    }
    used_fusion_ = false;
    if (!src || !d3d11_frames_) return nullptr;
    // Never overwrite a live reference or grow an unlimited surface queue.
    for (auto &slot : slots_) {
      auto *output = prepare_slot(ctx, slot);
      if (!output) return nullptr;
      if (!av_frame_is_writable(output)) continue;
      auto *texture = reinterpret_cast<ID3D11Texture2D *>(slot.texture->data[0]);
      StreamViewport area {0, 0, int(width_), int(height_)};
      area.fit(int(logical_width),int(logical_height),stretch);
      if (fused_.available() && fused_.convert(src, texture, area, white)) {
        used_fusion_ = true;
        return output;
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
      return output;
    }
    return nullptr;
  }

}  // namespace vibe::host_daemon
#endif
