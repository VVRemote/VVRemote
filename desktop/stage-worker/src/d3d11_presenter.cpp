#include "d3d11_presenter.h"

#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
namespace vibe::stage {

  D3D11Presenter::~D3D11Presenter() {
    processor_ = {};
    rtv_.Reset();
    back_.Reset();
    if (context_) context_->ClearState();
    chain_.Reset();
    if (context_) context_->Flush();
    if (completed_) CloseHandle(completed_);
  }

  bool D3D11Presenter::open(HWND window, bool hdr10) {
    hwnd_ = window;
    if (!window || FAILED(D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr,
          D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT, nullptr, 0,
          D3D11_SDK_VERSION, &device_, nullptr, &context_)) || FAILED(device_.As(&dxgi_))) return false;
    ComPtr<IDXGIAdapter> adapter;
    ComPtr<IDXGIFactory2> factory;
    if (FAILED(dxgi_->GetAdapter(&adapter)) || FAILED(adapter->GetParent(IID_PPV_ARGS(&factory)))) return false;
    ComPtr<IDXGIFactory5> f5;
    BOOL tearing = FALSE;
    if (SUCCEEDED(factory.As(&f5)) &&
        SUCCEEDED(f5->CheckFeatureSupport(DXGI_FEATURE_PRESENT_ALLOW_TEARING, &tearing, sizeof(tearing))) &&
        tearing) {
      flags_ = DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING;
    }

    swapchain_format_ = hdr10 ? DXGI_FORMAT_R10G10B10A2_UNORM : DXGI_FORMAT_B8G8R8A8_UNORM;
    DXGI_SWAP_CHAIN_DESC1 desc {};
    desc.BufferCount = 2;
    desc.Format = swapchain_format_;
    desc.SampleDesc.Count = 1;
    desc.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
    desc.SwapEffect = DXGI_SWAP_EFFECT_FLIP_DISCARD;
    desc.Flags = flags_;
    if (FAILED(factory->CreateSwapChainForHwnd(device_.Get(), hwnd_, &desc, nullptr, nullptr, &chain_))) return false;
    if (hdr10) {
      ComPtr<IDXGISwapChain3> sc3;
      UINT support = 0;
      if (FAILED(chain_.As(&sc3)) ||
          FAILED(sc3->CheckColorSpaceSupport(DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, &support)) ||
          !(support & DXGI_SWAP_CHAIN_COLOR_SPACE_SUPPORT_FLAG_PRESENT) ||
          FAILED(sc3->SetColorSpace1(DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020))) {
        return false;
      }
      ComPtr<IDXGISwapChain4> sc4;
      if (SUCCEEDED(chain_.As(&sc4))) {
        DXGI_HDR_METADATA_HDR10 meta {};
        meta.RedPrimary[0] = 35400;
        meta.RedPrimary[1] = 14600;
        meta.GreenPrimary[0] = 8500;
        meta.GreenPrimary[1] = 39850;
        meta.BluePrimary[0] = 6550;
        meta.BluePrimary[1] = 2300;
        meta.WhitePoint[0] = 15635;
        meta.WhitePoint[1] = 16450;
        meta.MaxMasteringLuminance = 1000;
        meta.MinMasteringLuminance = 50;
        meta.MaxContentLightLevel = 1000;
        meta.MaxFrameAverageLightLevel = 400;
        (void) sc4->SetHDRMetaData(DXGI_HDR_METADATA_TYPE_HDR10, sizeof(meta), &meta);
      }
      hdr10_ = true;
    } else {
      hdr10_ = false;
    }
    (void) factory->MakeWindowAssociation(hwnd_, DXGI_MWA_NO_ALT_ENTER);
    (void) dxgi_->SetMaximumFrameLatency(1);
    completed_ = CreateEventW(nullptr, FALSE, FALSE, nullptr);
    return completed_ != nullptr;
  }

  bool D3D11Presenter::prepare_video(uint32_t w, uint32_t h) {
    // Some drivers compile the exact input/output scaler on first blit. A
    // tiny texture doesn't warm that path. Do this once during window setup,
    // before taking any video input. Unsupported formats keep lazy setup.
    if (!device_ || !w || !h || (w & 1) || (h & 1) || w > 4096 || h > 4096 ||
        uint64_t(w) * h > 4096U * 2160U) return false;
    D3D11_TEXTURE2D_DESC desc {};
    desc.Width = w;
    desc.Height = h;
    desc.MipLevels = desc.ArraySize = desc.SampleDesc.Count = 1;
    desc.Format = DXGI_FORMAT_NV12;
    desc.BindFlags = D3D11_BIND_RENDER_TARGET;
    ComPtr<ID3D11Texture2D> blank;
    if (FAILED(device_->CreateTexture2D(&desc, nullptr, &blank))) return false;
    for (auto plane : {DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM}) {
      D3D11_RENDER_TARGET_VIEW_DESC view {};
      view.Format = plane;
      view.ViewDimension = D3D11_RTV_DIMENSION_TEXTURE2D;
      ComPtr<ID3D11RenderTargetView> rtv;
      if (FAILED(device_->CreateRenderTargetView(blank.Get(), &view, &rtv))) return false;
      const float code = plane == DXGI_FORMAT_R8_UNORM ? 16.0f / 255 : 128.0f / 255;
      const float color[4] {code, code, 0, 1};
      context_->ClearRenderTargetView(rtv.Get(), color);
    }
    DecodedVideoSurface sample {};
    sample.width = w;
    sample.height = h;
    sample.format = DecodedSurfaceFormat::D3d11;
    sample.texture = blank.Get();
    const auto result = draw(&sample);
    processor_.release_inputs();
    if (result != Result::Ready) {
      src_format_ = DXGI_FORMAT_UNKNOWN;
      return false;
    }
    context_->Flush();
    return true;
  }

  bool D3D11Presenter::resize(UINT w, UINT h) {
    context_->OMSetRenderTargets(0, nullptr, nullptr);
    processor_.release_outputs();
    rtv_.Reset();
    back_.Reset();
    move_scratch_.Reset();
    src_format_ = DXGI_FORMAT_UNKNOWN;
    if (width_ != 0 && FAILED(chain_->ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, flags_))) return false;
    if (FAILED(chain_->GetBuffer(0, IID_PPV_ARGS(&back_))) ||
        FAILED(device_->CreateRenderTargetView(back_.Get(), nullptr, &rtv_))) return false;
    D3D11_TEXTURE2D_DESC desc {};
    back_->GetDesc(&desc);
    width_ = desc.Width;
    height_ = desc.Height;
    return true;
  }

  bool D3D11Presenter::apply_moves(std::span<const video::PatchMove> moves, RECT dst, ID3D11Texture2D *image) {
    D3D11_TEXTURE2D_DESC desc {}, existing {};
    image->GetDesc(&desc);
    if (move_scratch_) move_scratch_->GetDesc(&existing);
    if (desc.Width != existing.Width || desc.Height != existing.Height || desc.Format != existing.Format) {
      move_scratch_.Reset();
      desc.BindFlags = desc.CPUAccessFlags = desc.MiscFlags = 0;
      desc.Usage = D3D11_USAGE_DEFAULT;
      if (FAILED(device_->CreateTexture2D(&desc,nullptr,&move_scratch_))) return false;
    }
    const auto x = [&](uint16_t u) { return UINT(dst.left + MulDiv(u,dst.right-dst.left,65535)); };
    const auto y = [&](uint16_t v) { return UINT(dst.top + MulDiv(v,dst.bottom-dst.top,65535)); };
    // Stage only the source regions before modifying any destination. A
    // self-overlapping scroll or two rectangles trading places is legal.
    std::array<D3D11_BOX,video::max_patch_moves> boxes {};
    if (moves.size()>boxes.size()) return false;
    for (size_t i=0; i<moves.size(); ++i) {
      const auto &m = moves[i];
      const auto w = x(m[6])-x(m[4]), h = y(m[7])-y(m[5]);
      if (!w || !h) continue;
      const auto sx = std::min(x(m[0]), UINT(dst.right)-w);
      const auto sy = std::min(y(m[1]), UINT(dst.bottom)-h);
      boxes[i] = {sx,sy,0,sx+w,sy+h,1};
      context_->CopySubresourceRegion(move_scratch_.Get(),0,sx,sy,0,image,0,&boxes[i]);
    }
    for (size_t i=0; i<moves.size(); ++i) {
      const auto &m = moves[i];
      if (boxes[i].back) context_->CopySubresourceRegion(image,0,x(m[4]),y(m[5]),0,
                                                        move_scratch_.Get(),0,&boxes[i]);
    }
    return true;
  }

  D3D11Presenter::Result D3D11Presenter::draw(const DecodedVideoSurface *surface,
                                               std::span<const video::PatchMove> moves, const RECT *viewport) {
    if (pending_) {
      if (WaitForSingleObject(completed_, 0) != WAIT_OBJECT_0) return Result::Busy;
      pending_ = false;
    }
    RECT area {};
    if (!GetClientRect(hwnd_, &area)) return Result::Failed;
    if (area.right <= 0 || area.bottom <= 0 || IsIconic(hwnd_)) return Result::Busy;
    const UINT w = static_cast<UINT>(area.right), h = static_cast<UINT>(area.bottom);
    if ((width_ != w || height_ != h) && !resize(w, h)) return Result::Failed;
    if (!surface) {
      const auto dark = hdr10_ ? std::array<float, 4>{0.0f, 0.0f, 0.0f, 1.0f}
                               : std::array<float, 4>{0.043f, 0.055f, 0.075f, 1.0f};
      context_->ClearRenderTargetView(rtv_.Get(), dark.data());
    } else {
      if (surface->format != DecodedSurfaceFormat::D3d11 || !surface->texture ||
          !surface->width || !surface->height) return Result::Failed;
      D3D11_TEXTURE2D_DESC desc {};
      surface->texture->GetDesc(&desc);
      const bool center = surface->logical_width && surface->logical_height;
      const bool mapped = viewport && viewport->right > viewport->left && viewport->bottom > viewport->top;
      const bool crop = mapped && (viewport->left < 0 || viewport->top < 0 ||
                                   viewport->right > LONG(width_) || viewport->bottom > LONG(height_));
      const bool intermediate = center || crop;
      if (spatial_ != intermediate || src_w_ != surface->width || src_h_ != surface->height || src_format_ != desc.Format ||
          bt709_ != surface->bt709 || full_range_ != surface->full_range ||
          bt2020_ != surface->bt2020 || hdr_pq_ != surface->hdr_pq) {
        src_w_ = surface->width;
        src_h_ = surface->height;
        bt709_ = surface->bt709;
        full_range_ = surface->full_range;
        bt2020_ = surface->bt2020;
        hdr_pq_ = surface->hdr_pq;
        src_format_ = desc.Format;
        spatial_ = intermediate;
        move_scratch_.Reset();
        if (!processor_.open(device_.Get(), src_w_, src_h_, intermediate ? src_w_ : width_,
                             intermediate ? src_h_ : height_, src_format_,
                             intermediate ? DXGI_FORMAT_B8G8R8A8_UNORM : swapchain_format_,
                             bt709_, full_range_, bt2020_, hdr_pq_)) return Result::Failed;
      }
      const auto lw = center ? surface->logical_width : src_w_;
      const auto lh = center ? surface->logical_height : src_h_;
      // The video, pointer and patches must share the same viewport, including
      // stretch-to-fit. Independent aspect fitting here displaced overlays.
      const LONG rw = mapped ? viewport->right - viewport->left :
        LONG(std::min<uint64_t>(width_, uint64_t(height_) * lw / lh));
      const LONG rh = mapped ? viewport->bottom - viewport->top :
        LONG(std::min<uint64_t>(height_, uint64_t(width_) * lh / lw));
      const LONG x = mapped ? viewport->left : (static_cast<LONG>(width_) - rw) / 2;
      const LONG y = mapped ? viewport->top : (static_cast<LONG>(height_) - rh) / 2;
      const RECT dst {x, y, x + rw, y + rh};
      context_->OMSetRenderTargets(0, nullptr, nullptr);
      if (intermediate) {
        const RECT full {0,0,LONG(src_w_),LONG(src_h_)};
        if (!coded_.ensure(device_.Get(),src_w_,src_h_) ||
            !processor_.blit(surface->texture,surface->slice_index,coded_.get(),full)) return Result::Failed;
        // Moves may copy a source outside the visible area into the window.
        // Apply them to the complete image, never to a negative back-buffer rect.
        auto *image = coded_.get();
        bool linear = !center;
        if (crop && !moves.empty()) {
          if (center) {
            if (!expanded_.ensure(device_.Get(),lw,lh) ||
                !inverse_.draw(image,expanded_.target(),{lw,lw,0,lw,true},{lh,lh,0,lh,true})) return Result::Failed;
            image = expanded_.get();
            linear = true;
          }
          if (!apply_moves(moves,{0,0,LONG(lw),LONG(lh)},image)) return Result::Failed;
        }
        const auto axis = [linear](UINT logical, UINT extent, LONG origin, LONG length) {
          return video::SpatialAxis{logical,extent,UINT(std::max(0L,origin)),UINT(length),
                                    true,UINT(std::max(0L,-origin)),linear};
        };
        auto &filter = linear ? zoom_ : inverse_;
        if (!filter.draw(image,rtv_.Get(),axis(lw,width_,x,rw),axis(lh,height_,y,rh))) return Result::Failed;
      } else if (!processor_.blit(surface->texture, surface->slice_index, back_.Get(), dst)) return Result::Failed;
      if (!crop && !moves.empty() && !apply_moves(moves,dst,back_.Get())) return Result::Failed;
    }
    context_->OMSetRenderTargets(1, rtv_.GetAddressOf(), nullptr);
    return Result::Ready;
  }

  D3D11Presenter::Result D3D11Presenter::present(
    const video::FrameDeadline *deadline, video::FrameDeadline::Time &admission
  ) {
    using Clock = video::FrameDeadline::Clock;
    if (deadline) {
      // A returned decode call only tells us that commands have been submitted.
      // Queue one completion event; on timeout do not pile up more GPU work.
      if (FAILED(dxgi_->EnqueueSetEvent(completed_))) return Result::Failed;
      pending_ = true;
      // Win32 can report a timeout at a clock tick before the requested
      // interval. Recheck the same monotonic deadline before dropping it.
      for (;;) {
        admission = Clock::now();
        const auto left = deadline->expires() - admission;
        const auto ms = std::chrono::ceil<std::chrono::milliseconds>(left).count();
        if (ms <= 0) return Result::Busy;
        const auto rc = WaitForSingleObject(completed_, static_cast<DWORD>(ms));
        if (rc == WAIT_OBJECT_0) break;
        if (rc != WAIT_TIMEOUT) return Result::Failed;
      }
      pending_ = false;
    }
    const UINT flags = DXGI_PRESENT_DO_NOT_WAIT | (flags_ ? DXGI_PRESENT_ALLOW_TEARING : 0U);
    admission = Clock::now();
    if (deadline && !deadline->admits(admission)) return Result::Busy;
    const auto hr = chain_->Present(0, flags);
    if (hr == DXGI_ERROR_WAS_STILL_DRAWING || hr == DXGI_STATUS_OCCLUDED) return Result::Busy;
    return FAILED(hr) ? Result::Failed : Result::Ready;
  }

}  // namespace vibe::stage
#endif
