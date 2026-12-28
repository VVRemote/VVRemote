#include "d3d11_video.h"

#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
#include <d3d10.h>
extern "C" {
  #include <libavutil/hwcontext.h>
  #include <libavutil/hwcontext_d3d11va.h>
}

namespace vibe::video {

  AVBufferRef *share_device(ID3D11Device *device) noexcept {
    if (!device) return nullptr;
    AVBufferRef *ref = av_hwdevice_ctx_alloc(AV_HWDEVICE_TYPE_D3D11VA);
    if (!ref) return nullptr;
    auto *hw = reinterpret_cast<AVHWDeviceContext *>(ref->data);
    auto *d3d = static_cast<AVD3D11VADeviceContext *>(hw->hwctx);
    device->AddRef();
    d3d->device = device;
    Microsoft::WRL::ComPtr<ID3D10Multithread> guard;
    if (SUCCEEDED(device->QueryInterface(IID_PPV_ARGS(&guard)))) {
      guard->SetMultithreadProtected(TRUE);
    }
    if (av_hwdevice_ctx_init(ref) < 0) av_buffer_unref(&ref);
    return ref;
  }

  AVBufferRef *derive_qsv_device(AVBufferRef *d3d11_device) noexcept {
    if (!d3d11_device) return nullptr;
    AVBufferRef *qsv = nullptr;
    if (av_hwdevice_ctx_create_derived(&qsv, AV_HWDEVICE_TYPE_QSV, d3d11_device, 0) < 0) {
      av_buffer_unref(&qsv);
      return nullptr;
    }
    return qsv;
  }

  bool VideoProcessor::open(ID3D11Device *device, uint32_t src_w, uint32_t src_h,
                            uint32_t dst_w, uint32_t dst_h, DXGI_FORMAT src_fmt,
                            DXGI_FORMAT dst_fmt, bool bt709, bool full_range) {
    *this = VideoProcessor {};
    ComPtr<ID3D11DeviceContext> immediate;
    if (!device || FAILED(device->QueryInterface(IID_PPV_ARGS(&device_)))) return false;
    device->GetImmediateContext(&immediate);
    if (!immediate || FAILED(immediate.As(&context_))) return false;

    D3D11_VIDEO_PROCESSOR_CONTENT_DESC desc {};
    desc.InputFrameFormat = D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE;
    desc.InputFrameRate = desc.OutputFrameRate = {60, 1};
    desc.InputWidth = src_w;
    desc.InputHeight = src_h;
    desc.OutputWidth = dst_w;
    desc.OutputHeight = dst_h;
    desc.Usage = D3D11_VIDEO_USAGE_OPTIMAL_SPEED;
    UINT in_flags = 0, out_flags = 0;
    if (FAILED(device_->CreateVideoProcessorEnumerator(&desc, &enumerator_)) ||
        FAILED(enumerator_->CheckVideoProcessorFormat(src_fmt, &in_flags)) ||
        !(in_flags & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT) ||
        FAILED(enumerator_->CheckVideoProcessorFormat(dst_fmt, &out_flags)) ||
        !(out_flags & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT) ||
        FAILED(device_->CreateVideoProcessor(enumerator_.Get(), 0, &processor_))) {
      return false;
    }

    const RECT src {0, 0, static_cast<LONG>(src_w), static_cast<LONG>(src_h)};
    auto *vp = processor_.Get();
    context_->VideoProcessorSetStreamFrameFormat(vp, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
    context_->VideoProcessorSetStreamSourceRect(vp, 0, TRUE, &src);
    context_->VideoProcessorSetStreamAutoProcessingMode(vp, 0, FALSE);
    const D3D11_VIDEO_COLOR black {{0.0f, 0.0f, 0.0f, 1.0f}};
    context_->VideoProcessorSetOutputBackgroundColor(vp, FALSE, &black);

    D3D11_VIDEO_PROCESSOR_COLOR_SPACE rgb {}, yuv {};
    rgb.YCbCr_Matrix = yuv.YCbCr_Matrix = bt709 ? 1 : 0;
    rgb.Nominal_Range = D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_0_255;
    yuv.Nominal_Range = full_range ? D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_0_255
                                   : D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_16_235;
    const bool encoding = dst_fmt == DXGI_FORMAT_NV12;
    context_->VideoProcessorSetStreamColorSpace(vp, 0, encoding ? &rgb : &yuv);
    context_->VideoProcessorSetOutputColorSpace(vp, encoding ? &yuv : &rgb);
    return true;
  }

  void VideoProcessor::release_inputs() noexcept {
    inputs_ = {};
    input_.Reset();
  }

  void VideoProcessor::release_outputs() noexcept {
    outputs_ = {};
  }

  bool VideoProcessor::blit(ID3D11Texture2D *src, unsigned index, ID3D11Texture2D *dst, const RECT &region) {
    if (!processor_ || !src || !dst || index >= inputs_.size()) return false;
    if (input_.Get() != src) {
      release_inputs();
      input_ = src;
    }
    auto &view = inputs_[index];
    if (!view) {
      D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC desc {};
      desc.ViewDimension = D3D11_VPIV_DIMENSION_TEXTURE2D;
      desc.Texture2D.ArraySlice = index;
      if (FAILED(device_->CreateVideoProcessorInputView(src, enumerator_.Get(), &desc, &view))) return false;
    }
    ID3D11VideoProcessorOutputView *output = nullptr;
    for (const auto &slot : outputs_) {
      if (slot.texture.Get() == dst) {
        output = slot.view.Get();
        break;
      }
    }
    if (!output) {
      D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC desc {};
      desc.ViewDimension = D3D11_VPOV_DIMENSION_TEXTURE2D;
      auto &slot = outputs_[next_output_++ % outputs_.size()];
      slot = {};
      if (FAILED(device_->CreateVideoProcessorOutputView(dst, enumerator_.Get(), &desc, &slot.view))) return false;
      slot.texture = dst;
      output = slot.view.Get();
    }

    context_->VideoProcessorSetStreamDestRect(processor_.Get(), 0, TRUE, &region);
    D3D11_VIDEO_PROCESSOR_STREAM stream {};
    stream.Enable = TRUE;
    stream.pInputSurface = view.Get();
    return SUCCEEDED(context_->VideoProcessorBlt(processor_.Get(), output, 0, 1, &stream));
  }

}  // namespace vibe::video
#endif
