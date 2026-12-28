#include "stage_video_output.h"
#include "stage_chroma.h"
#include "cursor_resample.h"
#include "stage_video_projection.h"
#include "stage_viewport.h"
#include <cmath>

#if defined(VIBE_HAS_SDL2)
#include <imgui.h>
#include <backends/imgui_impl_sdl2.h>
#include <backends/imgui_impl_sdlrenderer2.h>
#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
  #include <SDL_syswm.h>
  #include <backends/imgui_impl_dx11.h>
#endif

namespace vibe::stage {
  bool StageVideoOutput::native() const noexcept {
#if (defined(_WIN32) || defined(__APPLE__)) && defined(VIBE_HAS_FFMPEG)
    return native_ != nullptr;
#else
    return false;
#endif
  }

  bool StageVideoOutput::open_sdl() {
    renderer_ = SDL_CreateRenderer(window_, -1, SDL_RENDERER_ACCELERATED);
    if (!renderer_) renderer_ = SDL_CreateRenderer(window_, -1, SDL_RENDERER_SOFTWARE);
    if (!renderer_ || !ImGui_ImplSDL2_InitForSDLRenderer(window_, renderer_)) return false;
    if (!ImGui_ImplSDLRenderer2_Init(renderer_)) {
      ImGui_ImplSDL2_Shutdown();
      return false;
    }
    hud_ready_ = true;
    return true;
  }

  bool StageVideoOutput::open(SDL_Window *window, StageFfmpegVideoDecoder &decoder,
                              uint32_t video_width, uint32_t video_height, uint64_t plan, bool hdr10) {
    window_ = window;
    yuv444_ = plan_uses_yuv444(plan);
    hdr10_ = hdr10 && !yuv444_;
    if (yuv444_) {
#if defined(_WIN32)
      decoder.set_render_device(nullptr);
#elif defined(__APPLE__)
      decoder.set_metal_output(false);
#endif
      return open_sdl();
    }
#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
    SDL_SysWMinfo wm {};
    SDL_VERSION(&wm.version);
    if (SDL_GetWindowWMInfo(window, &wm) && wm.subsystem == SDL_SYSWM_WINDOWS) {
      native_ = std::make_unique<D3D11Presenter>();
      bool opened = native_->open(wm.info.win.window, hdr10);
      if (!opened && hdr10) {
        native_ = std::make_unique<D3D11Presenter>();
        opened = native_->open(wm.info.win.window, false);
      }
      if (opened && ImGui_ImplSDL2_InitForD3D(window)) {
        if (ImGui_ImplDX11_Init(native_->device(), native_->context())) {
          (void) native_->prepare_video(video_width, video_height);
          decoder.set_render_device(native_->device());
          hud_ready_ = true;
          return true;
        }
        ImGui_ImplSDL2_Shutdown();
      }
      native_.reset();
    }
#elif defined(__APPLE__) && defined(VIBE_HAS_FFMPEG)
    (void)video_width; (void)video_height; (void)hdr10;
    native_ = std::make_unique<MetalPresenter>();
    if (native_->open(window)) {
      decoder.set_metal_output(true);
      hud_ready_ = true;
      return true;
    }
    native_.reset();
    decoder.set_metal_output(false);
#else
    (void)decoder;
    (void)video_width;
    (void)video_height;
    (void)hdr10;
#endif
    return open_sdl();
  }

  bool StageVideoOutput::restart_stream(StageFfmpegVideoDecoder &decoder, uint64_t plan) {
    // A new connection can change chroma without changing codec or size.
    // Preserve the window, and restore native presentation on return to 420.
    decoder.restart_stream();
    if (plan_uses_yuv444(plan) == yuv444_) return true;
    close();
    return open(window_, decoder, 0, 0, plan, hdr10_);
  }

  void StageVideoOutput::close() {
#if defined(__APPLE__) && defined(VIBE_HAS_FFMPEG)
    // The native presenter owns both ImGui backends on macOS.
    if (native_) {
      native_.reset();
      hud_ready_ = false;
    }
#endif
    if (hud_ready_) {
#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
      if (native_) ImGui_ImplDX11_Shutdown();
      else
#endif
      ImGui_ImplSDLRenderer2_Shutdown();
      ImGui_ImplSDL2_Shutdown();
      hud_ready_ = false;
    }
#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
    native_.reset();
#endif
    clear_patch();
    for (auto &slot : patches_) {
      if (slot.texture) SDL_DestroyTexture(slot.texture);
      slot = {};
    }
    if (cursor_.texture) SDL_DestroyTexture(cursor_.texture);
    cursor_ = {};
    cursor_dirty_ = !cursor_source_.empty();
    if (texture_) SDL_DestroyTexture(texture_);
    if (renderer_) SDL_DestroyRenderer(renderer_);
    texture_ = nullptr;
    renderer_ = nullptr;
  }

  void StageVideoOutput::invalidate_hud_fonts() {
#if defined(_WIN32)
    if (!hud_ready_) return;
#if defined(VIBE_HAS_FFMPEG)
    if (native_) {
      ImGui_ImplDX11_InvalidateDeviceObjects();
      return;
    }
#endif
    ImGui_ImplSDLRenderer2_DestroyFontsTexture();
#endif
  }

  void StageVideoOutput::new_hud_frame() {
#if defined(__APPLE__) && defined(VIBE_HAS_FFMPEG)
    if (native_) return native_->new_hud_frame();
#endif
#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
    if (native_) ImGui_ImplDX11_NewFrame();
    else
#endif
    ImGui_ImplSDLRenderer2_NewFrame();
    ImGui_ImplSDL2_NewFrame();
  }

  void StageVideoOutput::draw_hud() {
#if defined(__APPLE__) && defined(VIBE_HAS_FFMPEG)
    if (native_) return native_->draw_hud();
#endif
#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
    if (native_) ImGui_ImplDX11_RenderDrawData(ImGui::GetDrawData());
    else
#endif
    ImGui_ImplSDLRenderer2_RenderDrawData(ImGui::GetDrawData(), renderer_);
  }

  bool StageVideoOutput::poll_patch(uint64_t handle, uint32_t base) {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
    if (patch_data_.empty()) patch_data_.resize(video::patch_header_bytes + video::max_move_bytes);
    uint32_t serial = 0;
    const auto n = vibe_client_pop_desktop_patch(handle, base, patch_data_.data(), patch_data_.size(), &serial);
    if (!n || n > patch_data_.size()) return false;
    video::DesktopUpdate update;
    if (!update.parse({patch_data_.data(),n})) return false;
    const auto *pixels = update.pixels.data();
    clear_patch();
    for (unsigned i = 0; i < update.count; ++i) {
      const auto &r = update.rectangles[i];
      if (!upload_patch(patches_[i], r, pixels)) return false;
      pixels += size_t(r[0])*r[1]*4;
    }
    patch_handle_ = handle;
    patch_base_ = base;
    patch_serial_ = serial;
    patch_count_ = update.count;
    moves_ = update.moves;
    move_count_ = update.move_count;
    patch_visible_ = true;
    return true;
#else
    (void)handle; (void)base;
    return false;
#endif
  }

  bool StageVideoOutput::upload_patch(PatchTexture &slot, const video::PatchRect &rect, const uint8_t *pixels) {
    const int w = rect[0], h = rect[1];
    const bool resized = w != slot.geometry[0] || h != slot.geometry[1];
    slot.geometry = rect;
#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
    if (native_) {
      if (!slot.srv || resized) {
        slot.srv.Reset();
        slot.gpu.Reset();
        D3D11_TEXTURE2D_DESC d {};
        d.Width = w;
        d.Height = h;
        d.MipLevels = d.ArraySize = d.SampleDesc.Count = 1;
        d.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
        d.BindFlags = D3D11_BIND_SHADER_RESOURCE;
        if (FAILED(native_->device()->CreateTexture2D(&d, nullptr, &slot.gpu)) ||
            FAILED(native_->device()->CreateShaderResourceView(slot.gpu.Get(), nullptr, &slot.srv))) return false;
      }
      native_->context()->UpdateSubresource(slot.gpu.Get(), 0, nullptr, pixels, w*4U, 0);
      return true;
    }
#elif defined(__APPLE__) && defined(VIBE_HAS_FFMPEG)
    if (native_) return native_->upload_overlay(slot.metal, pixels, w, h);
#endif
    if (!slot.texture || resized) {
      if (slot.texture) SDL_DestroyTexture(slot.texture);
      slot.texture = SDL_CreateTexture(renderer_, SDL_PIXELFORMAT_ARGB8888, SDL_TEXTUREACCESS_STREAMING, w, h);
      if (slot.texture) SDL_SetTextureScaleMode(slot.texture, SDL_ScaleModeLinear);
    }
    return slot.texture && SDL_UpdateTexture(slot.texture, nullptr, pixels, w * 4) == 0;
  }

  bool StageVideoOutput::upload_cursor(int w, int h, const uint8_t *rgba) {
    if (w < 1 || h < 1 || w > cursor::max_side || h > cursor::max_side || !rgba) return false;
    cursor_source_.assign(rgba,rgba+w*h*4);
    for (int i = 0; i < w*h*4; i += 4) std::swap(cursor_source_[i], cursor_source_[i+2]);
    cursor_w_ = w;
    cursor_h_ = h;
    cursor_dirty_ = true;
    return true;
  }

  bool StageVideoOutput::draw_cursor(float x, float y, float scale) {
    if (cursor_source_.empty() || !(scale > 0.f) || !std::isfinite(scale)) return false;
    const auto fb = ImGui::GetIO().DisplayFramebufferScale;
    const float sx = fb.x > 0 ? fb.x : 1.f, sy = fb.y > 0 ? fb.y : 1.f;
    const float width = std::max(1.f, std::round(cursor_w_*scale*sx));
    const float height = std::max(1.f, std::round(cursor_h_*scale*sy));
    const int w = std::clamp(int(width), 1, cursor::max_side);
    const int h = std::clamp(int(height), 1, cursor::max_side);
    // Resample in premultiplied alpha directly to physical output pixels so
    // GPU magnification never interpolates straight-alpha transparent borders.
    if (cursor_dirty_ || cursor_.geometry[0] != w || cursor_.geometry[1] != h) {
      cursor_dirty_ = true;
      auto *pixels = cursor_source_.data();
      if (cursor_w_ != w || cursor_h_ != h) {
        if (!cursor::resize(cursor_source_,cursor_w_,cursor_h_,w,h,cursor_filtered_)) return false;
        pixels = cursor_filtered_.data();
      }
      video::PatchRect rect {};
      rect[0] = uint16_t(w);
      rect[1] = uint16_t(h);
      if (!upload_patch(cursor_, rect, pixels)) return false;
      if (cursor_.texture) {
        SDL_SetTextureBlendMode(cursor_.texture, SDL_BLENDMODE_BLEND);
        SDL_SetTextureScaleMode(cursor_.texture, SDL_ScaleModeLinear);
      }
      cursor_dirty_ = false;
    }
    auto id = reinterpret_cast<uintptr_t>(cursor_.texture);
#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
    if (native_) id = reinterpret_cast<uintptr_t>(cursor_.srv.Get());
#elif defined(__APPLE__) && defined(VIBE_HAS_FFMPEG)
    if (native_) id = reinterpret_cast<uintptr_t>(cursor_.metal.get());
#endif
    if (!id) return false;
    x = std::round(x*sx)/sx;
    y = std::round(y*sy)/sy;
    ImGui::GetBackgroundDrawList()->AddImage(ImTextureID(id), ImVec2(x, y), ImVec2(x+width/sx, y+height/sy));
    return true;
  }

  void StageVideoOutput::draw_patch(const SDL_Rect &dst) const {
    if (!patch_visible_) return;
    for (unsigned i=0; i<patch_count_; ++i) {
      const auto &slot = patches_[i];
      auto id = reinterpret_cast<uintptr_t>(slot.texture);
#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
      if (native_) id = reinterpret_cast<uintptr_t>(slot.srv.Get());
#elif defined(__APPLE__) && defined(VIBE_HAS_FFMPEG)
      if (native_) id = reinterpret_cast<uintptr_t>(slot.metal.get());
#endif
      if (!id) continue;
      const auto pos = [&](size_t idx) {
        return ImVec2(dst.x + (slot.geometry[idx] / 65535.f) * dst.w,
                      dst.y + (slot.geometry[idx+1] / 65535.f) * dst.h);
      };
      ImGui::GetBackgroundDrawList()->AddImage(ImTextureID(id), pos(2), pos(4));
    }
  }

  bool StageVideoOutput::upload(const DecodedVideoSurface &s) {
    const bool nv12 = s.format == DecodedSurfaceFormat::Nv12;
    const bool bgra = s.format == DecodedSurfaceFormat::Bgra444;
    if (!bgra && !nv12 && s.format != DecodedSurfaceFormat::Yuv420p) return false;
    const auto matrix = s.full_range ? SDL_YUV_CONVERSION_JPEG :
                        s.bt709 ? SDL_YUV_CONVERSION_BT709 : SDL_YUV_CONVERSION_BT601;
    if (!texture_ || s.width != width_ || s.height != height_ || s.format != format_ ||
        (!bgra && SDL_GetYUVConversionMode() != matrix)) {
      if (!bgra) SDL_SetYUVConversionMode(matrix);
      if (texture_) SDL_DestroyTexture(texture_);
      width_ = s.width;
      height_ = s.height;
      format_ = s.format;
      const auto pixels = bgra ? SDL_PIXELFORMAT_BGRA32 : nv12 ? SDL_PIXELFORMAT_NV12 : SDL_PIXELFORMAT_IYUV;
      texture_ = SDL_CreateTexture(renderer_, pixels,
        SDL_TEXTUREACCESS_STREAMING, static_cast<int>(width_), static_cast<int>(height_));
      if (!texture_) return false;
      if (bgra) SDL_SetTextureBlendMode(texture_, SDL_BLENDMODE_NONE);
      SDL_SetTextureScaleMode(texture_, SDL_ScaleModeLinear);
    }
    if (bgra) return SDL_UpdateTexture(texture_, nullptr, s.y_plane.data(), s.y_stride) == 0;
    if (nv12) {
      return SDL_UpdateNVTexture(texture_, nullptr, s.y_plane.data(), s.y_stride,
                                 s.u_plane.data(), s.u_stride) == 0;
    }
    return SDL_UpdateYUVTexture(texture_, nullptr, s.y_plane.data(), s.y_stride,
      s.u_plane.data(), s.u_stride, s.v_plane.data(), s.v_stride) == 0;
  }

  bool StageVideoOutput::draw_inverse(const DecodedVideoSurface &s,const SDL_Rect &dst) {
    // The SDL fallback uses a cached, piecewise-linear inverse. The full
    // central rectangle is one cell, with uniform 1:1 texture coordinates.
    if (mesh_w_ != s.logical_width || mesh_h_ != s.logical_height || !SDL_RectEquals(&mesh_dst_,&dst)) {
      build_inverse_grid(s.logical_width,s.logical_height,mesh_,indices_,[&](InversePoint x, InversePoint y) {
        return SDL_Vertex{{dst.x + dst.w*x.position, dst.y + dst.h*y.position},
                          {255,255,255,255},{x.texel,y.texel}};
      });
      mesh_w_=s.logical_width;
      mesh_h_=s.logical_height;
      mesh_dst_=dst;
    }
    return SDL_RenderGeometry(renderer_,texture_,mesh_.data(),int(mesh_.size()),indices_.data(),int(indices_.size()))==0;
  }

  StageVideoOutput::Result StageVideoOutput::draw(StageFfmpegVideoDecoder &decoder,
      const DecodedVideoSurface *surface, bool fresh, const SDL_Rect &dst) {
#if (defined(_WIN32) || defined(__APPLE__)) && defined(VIBE_HAS_FFMPEG)
    if (native_) {
#if defined(__APPLE__)
      const auto result = native_->draw(surface,dst,{moves_.data(),move_count_});
#else
      const RECT viewport {dst.x, dst.y, dst.x + dst.w, dst.y + dst.h};
      const auto result = native_->draw(surface,{moves_.data(),move_count_}, &viewport);
#endif
      if (result == decltype(result)::Ready) return Result::Ready;
      if (result == decltype(result)::Busy) return Result::Busy;
      // A software decoder, unsupported output format or driver reset may
      // require CPU surfaces. Unbind the first swap chain before SDL takes over.
      close();
      if (!decoder.fallback_to_cpu_surfaces() || !open_sdl()) return Result::Failed;
      fresh = surface != nullptr;
    }
#else
    (void)decoder;
#endif
#if defined(__APPLE__)
    // SDL video and ImGui geometry both use points, even when the software
    // fallback renderer backs them with twice as many pixels.
    int w=0, h=0, pw=0, ph=0;
    SDL_GetWindowSize(window_, &w, &h);
    if (w<=0 || h<=0 || SDL_GetRendererOutputSize(renderer_,&pw,&ph) != 0 || pw<=0 || ph<=0)
      return Result::Busy;
    SDL_RenderSetScale(renderer_,float(pw)/w,float(ph)/h);
#endif
    if (surface && fresh && !upload(*surface)) return Result::Failed;
    SDL_SetRenderDrawColor(renderer_, 11, 14, 19, 255);
    if (SDL_RenderClear(renderer_) < 0) return Result::Failed;
    if (surface && texture_ && surface->logical_width && surface->logical_height)
      return draw_inverse(*surface,dst) ? Result::Ready : Result::Failed;
    if (surface && texture_) {
      int out_w = 0, out_h = 0;
      SDL_GetWindowSize(window_, &out_w, &out_h);
      ViewportRect c_src {}, c_dst {};
      if (out_w > 0 && out_h > 0 && (dst.x < 0 || dst.y < 0 || dst.x + dst.w > out_w || dst.y + dst.h > out_h)) {
        if (clip_video_rects(out_w, out_h, width_, height_, from_sdl_rect(dst), c_src, c_dst)) {
          const SDL_Rect s_rect = to_sdl_rect(c_src);
          const SDL_Rect d_rect = to_sdl_rect(c_dst);
          if (SDL_RenderCopy(renderer_, texture_, &s_rect, &d_rect) < 0) return Result::Failed;
        }
      } else if (SDL_RenderCopy(renderer_, texture_, nullptr, &dst) < 0) {
        return Result::Failed;
      }
    }
    if (surface && texture_ && move_count_) {
      const auto box = [](const video::PatchMove &m, unsigned p, SDL_Rect canvas) {
        const auto scale = [](uint16_t v, int n) { return int((uint64_t(v)*n + 32767)/65535); };
        const int x=scale(m[p],canvas.w), y=scale(m[p+1],canvas.h);
        return SDL_Rect {canvas.x+x,canvas.y+y,scale(m[p+2],canvas.w)-x,scale(m[p+3],canvas.h)-y};
      };
      for (unsigned i=0; i<move_count_; ++i) {
        const auto src=box(moves_[i],0,{0,0,int(width_),int(height_)});
        const auto to=box(moves_[i],4,dst);
        if (src.w && src.h && to.w && to.h &&
            SDL_RenderCopy(renderer_,texture_,&src,&to)<0) return Result::Failed;
      }
    }
    return Result::Ready;
  }

  void StageVideoOutput::confirm_patch() noexcept {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
    if (patch_visible_ && patch_serial_) {
      (void)vibe_client_patch_presented(patch_handle_,patch_base_,patch_serial_);
      patch_serial_ = 0;
    }
#endif
  }

  StageVideoOutput::Result StageVideoOutput::present(
    const video::FrameDeadline *deadline, video::FrameDeadline::Time &admission
  ) {
#if (defined(_WIN32) || defined(__APPLE__)) && defined(VIBE_HAS_FFMPEG)
    if (native_) {
      const auto result = native_->present(deadline, admission);
      switch (result) {
        case decltype(result)::Ready: confirm_patch(); return Result::Ready;
        case decltype(result)::Failed: return Result::Failed;
        default: return Result::Busy;
      }
    }
#endif
    admission = video::FrameDeadline::Clock::now();
    if (deadline && !deadline->admits(admission)) return Result::Busy;
    SDL_RenderPresent(renderer_);
    confirm_patch();
    return Result::Ready;
  }

}  // namespace vibe::stage
#endif
