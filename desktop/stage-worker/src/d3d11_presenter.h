#pragma once

#include "d3d11_video.h"
#include "desktop_update.h"
#include "d3d11_spatial.h"
#include "frame_budget.h"
#include "stage_ffmpeg_decoder.h"

#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
#include <dxgi1_6.h>

namespace vibe::stage {
  // SDL owns the HWND. Video and ImGui share this single flip-model swap chain.
  class D3D11Presenter {
    template<class T> using ComPtr = Microsoft::WRL::ComPtr<T>;
    HWND hwnd_ = nullptr;
    ComPtr<ID3D11Device> device_;
    ComPtr<ID3D11DeviceContext> context_;
    ComPtr<IDXGIDevice2> dxgi_;
    ComPtr<IDXGISwapChain1> chain_;
    ComPtr<ID3D11Texture2D> back_, move_scratch_;
    ComPtr<ID3D11RenderTargetView> rtv_;
    video::VideoProcessor processor_;
    video::SpatialTexture coded_, expanded_;
    video::SpatialFilter inverse_, zoom_;
    bool spatial_ = false;
    HANDLE completed_ = nullptr;
    bool pending_ = false;
    UINT flags_ = 0;
    UINT width_ = 0, height_ = 0, src_w_ = 0, src_h_ = 0;
    DXGI_FORMAT src_format_ = DXGI_FORMAT_UNKNOWN;
    DXGI_FORMAT swapchain_format_ = DXGI_FORMAT_B8G8R8A8_UNORM;
    bool hdr10_ = false;
    bool bt709_ = false, full_range_ = false, bt2020_ = false, hdr_pq_ = false;

    bool resize(UINT width, UINT height);
    bool apply_moves(std::span<const video::PatchMove> moves, RECT dst, ID3D11Texture2D *image);
  public:
    D3D11Presenter() = default;
    D3D11Presenter(const D3D11Presenter &) = delete;
    D3D11Presenter &operator=(const D3D11Presenter &) = delete;
    ~D3D11Presenter();

    bool open(HWND window, bool hdr10 = false);
    // Optional setup on a private black NV12 surface. Never presents a frame.
    bool prepare_video(uint32_t width, uint32_t height);
    [[nodiscard]] ID3D11Device *device() const noexcept { return device_.Get(); }
    [[nodiscard]] ID3D11DeviceContext *context() const noexcept { return context_.Get(); }
    [[nodiscard]] bool hdr10_active() const noexcept { return hdr10_; }
    [[nodiscard]] DXGI_FORMAT swapchain_format() const noexcept { return swapchain_format_; }
    enum class Result { Ready, Busy, Failed };
    Result draw(const DecodedVideoSurface *surface, std::span<const video::PatchMove> moves = {},
                const RECT *viewport = nullptr);
    // Bound the wait for the GPU, then check the deadline at Present admission.
    Result present(const video::FrameDeadline *deadline, video::FrameDeadline::Time &admission);
  };

}  // namespace vibe::stage
#endif
