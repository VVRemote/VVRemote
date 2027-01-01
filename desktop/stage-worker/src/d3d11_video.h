// D3D11 resources live on the same adapter as capture / presentation.
// The caller owns the immediate context thread and all borrowed frame views.
#pragma once

#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
#include <array>
#include <cstdint>
#include <d3d11_4.h>
#include <wrl/client.h>

struct AVBufferRef;

namespace vibe::video {

  // Returns a new FFmpeg reference to the supplied D3D11 device.
  AVBufferRef *share_device(ID3D11Device *device) noexcept;

  // Derives an FFmpeg QSV hardware device context from an existing D3D11VA device context.
  AVBufferRef *derive_qsv_device(AVBufferRef *d3d11_device) noexcept;

  // VideoProcessorBlt scales and converts BGRA <-> NV12 on the GPU. The
  // decoder can deliver a texture array, while the encoder uses a small pool
  // of separate textures. Cache their views, never an unbounded frame list.
  class VideoProcessor {
    template<class T> using ComPtr = Microsoft::WRL::ComPtr<T>;

    ComPtr<ID3D11VideoDevice> device_;
    ComPtr<ID3D11VideoContext> context_;
    ComPtr<ID3D11VideoProcessorEnumerator> enumerator_;
    ComPtr<ID3D11VideoProcessor> processor_;
    ComPtr<ID3D11Texture2D> input_;
    std::array<ComPtr<ID3D11VideoProcessorInputView>, 64> inputs_ {};
    struct Output {
      ComPtr<ID3D11Texture2D> texture;
      ComPtr<ID3D11VideoProcessorOutputView> view;
    };
    std::array<Output, 4> outputs_ {};
    unsigned next_output_ = 0;

  public:
    bool open(ID3D11Device *device, uint32_t src_w, uint32_t src_h, uint32_t dst_w, uint32_t dst_h,
              DXGI_FORMAT src_fmt, DXGI_FORMAT dst_fmt, bool bt709 = true, bool full_range = false,
              bool bt2020 = false, bool hdr_pq = false);
    bool blit(ID3D11Texture2D *src, unsigned index, ID3D11Texture2D *dst, const RECT &region);
    void release_inputs() noexcept;
    void release_outputs() noexcept;
  };

}  // namespace vibe::video
#endif
