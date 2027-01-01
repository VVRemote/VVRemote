// End-to-end GPU surface test. Only the synthetic colour bars below are
// captured. The hidden swap chain need not be connected to a monitor.
#include "d3d11_presenter.h"
#include "d3d11_damage.h"
#include "d3d11_sdr.h"
#include "desktop_patch.h"
#include "d3d11_fused_color.h"
#include "capture_snapshot.h"
#include "performance_features.h"
#include <string_view>
#include <DirectXPackedVector.h>
#include "host_video_encoder.h"
#include "host_encoder_catalog.h"

#include <array>
#include <cmath>
#include <cstring>
#include <iostream>
#include <vector>
extern "C" {
  #include <libavcodec/avcodec.h>
}

using Microsoft::WRL::ComPtr;
using namespace vibe;

namespace {
  constexpr std::array<uint32_t, 6> bars {
    0xff101010, 0xffd03030, 0xff00b597, 0xff3030d0, 0xff808080, 0xffeeeeee
  };

  bool check_pixels(stage::D3D11Presenter &presenter) {
    ComPtr<ID3D11RenderTargetView> view;
    auto *ctx = presenter.context();
    ctx->OMGetRenderTargets(1, &view, nullptr);
    if (!view) return false;
    ComPtr<ID3D11Resource> resource;
    view->GetResource(&resource);
    ComPtr<ID3D11Texture2D> back, staging;
    if (FAILED(resource.As(&back))) return false;
    D3D11_TEXTURE2D_DESC desc {};
    back->GetDesc(&desc);
    desc.Usage = D3D11_USAGE_STAGING;
    desc.BindFlags = desc.MiscFlags = 0;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    if (FAILED(presenter.device()->CreateTexture2D(&desc, nullptr, &staging))) return false;
    ctx->CopyResource(staging.Get(), back.Get());
    D3D11_MAPPED_SUBRESOURCE mapped {};
    if (FAILED(ctx->Map(staging.Get(), 0, D3D11_MAP_READ, 0, &mapped))) return false;
    const auto *line = static_cast<const uint8_t *>(mapped.pData) + (desc.Height / 2) * mapped.RowPitch;
    int worst = 0;
    for (unsigned b = 0; b < bars.size(); ++b) {
      const auto x = (2 * b + 1) * desc.Width / (2 * bars.size());
      for (unsigned c = 0; c < 3; ++c) {
        const int expected = (bars[b] >> (8 * c)) & 255;
        worst = std::max(worst, std::abs(int(line[4 * x + c]) - expected));
      }
    }
    ctx->Unmap(staging.Get(), 0);
    std::cout << "maximum test bar RGB error = " << worst << "/255\n";
    return worst <= 18;
  }

  // Non-multiple of the compute group, alternating colours and one-pixel
  // edges. Check both NV12 planes, including the last chroma sample.
  bool check_native_sdr(ID3D11Device *device, ID3D11DeviceContext *ctx) {
    host_daemon::FusedColor converter;
    if (!converter.open(device)) return true; // unsupported drivers use VideoProcessor
    constexpr unsigned w = 66, h = 34;
    std::array<uint32_t, w*h> pixels {};
    for (unsigned y=0; y<h; ++y) for (unsigned x=0; x<w; ++x)
      pixels[y*w+x] = x+1==w ? 0xffffffff : y+1==h ? 0xff000000 : bars[(x+3*y)%bars.size()];
    D3D11_TEXTURE2D_DESC desc {};
    desc.Width=w; desc.Height=h;
    desc.MipLevels=desc.ArraySize=desc.SampleDesc.Count=1;
    desc.Format=DXGI_FORMAT_B8G8R8A8_UNORM;
    desc.BindFlags=D3D11_BIND_SHADER_RESOURCE;
    const D3D11_SUBRESOURCE_DATA input {pixels.data(),w*4,0};
    ComPtr<ID3D11Texture2D> source,nv12,readback;
    if (FAILED(device->CreateTexture2D(&desc,&input,&source))) return false;
    desc.Format=DXGI_FORMAT_NV12;
    desc.BindFlags=D3D11_BIND_UNORDERED_ACCESS | D3D11_BIND_RENDER_TARGET;
    if (FAILED(device->CreateTexture2D(&desc,nullptr,&nv12))) return false;
    desc.Usage=D3D11_USAGE_STAGING;
    desc.BindFlags=0;
    desc.CPUAccessFlags=D3D11_CPU_ACCESS_READ;
    if (FAILED(device->CreateTexture2D(&desc,nullptr,&readback))) return false;
    host_daemon::StreamViewport viewport {0,0,w,h};
    viewport.fit(w,h);
    if (!converter.convert(source.Get(),nv12.Get(),viewport,1.f)) return false;
    ctx->CopyResource(readback.Get(),nv12.Get());
    D3D11_MAPPED_SUBRESOURCE m {};
    if (FAILED(ctx->Map(readback.Get(),0,D3D11_MAP_READ,0,&m))) return false;
    const auto *p=static_cast<const uint8_t*>(m.pData);
    int error=0;
    const auto check=[&](unsigned x,unsigned y,double code){
      error=std::max(error,std::abs(int(p[y*m.RowPitch+x])-int(std::lround(code))));
    };
    for (unsigned y=0; y<h; y+=2) for (unsigned x=0; x<w; x+=2) {
      double u=0, v=0;
      for (unsigned i=0; i<4; ++i) {
        const uint32_t rgb=pixels[(y+i/2)*w+x+i%2];
        const double r=(rgb>>16)&255, g=(rgb>>8)&255, b=rgb&255;
        const double luma=0.2126*r+0.7152*g+0.0722*b;
        check(x+i%2,y+i/2,16+219*luma/255);
        u+=b-luma;
        v+=r-luma;
      }
      check(x,h+y/2,128+224*u/(4*255*1.8556));
      check(x+1,h+y/2,128+224*v/(4*255*1.5748));
    }
    ctx->Unmap(readback.Get(),0);
    std::cout << "Native NV12 maximum Y/UV error = " << error << "\n";
    return error <= 1;
  }

  // Exercise the capture snapshot itself without opening a desktop. The
  // producer may reuse its texture immediately after update_snapshot.
  bool check_snapshot(ID3D11Device *device, ID3D11DeviceContext *ctx) {
    using namespace host_daemon;
    constexpr UINT w=1280, h=720;
    D3D11_TEXTURE2D_DESC desc {};
    desc.Width=w; desc.Height=h;
    desc.MipLevels=desc.ArraySize=desc.SampleDesc.Count=1;
    desc.Format=DXGI_FORMAT_B8G8R8A8_UNORM;
    desc.BindFlags=D3D11_BIND_SHADER_RESOURCE;
    ComPtr<ID3D11Texture2D> source, cache, readback;
    if (FAILED(device->CreateTexture2D(&desc,nullptr,&source)) ||
        !create_snapshot(device,desc,cache.GetAddressOf())) return false;
    desc.Usage=D3D11_USAGE_STAGING;
    desc.BindFlags=0;
    desc.CPUAccessFlags=D3D11_CPU_ACCESS_READ;
    if (FAILED(device->CreateTexture2D(&desc,nullptr,&readback))) return false;
    CapturedDesktopFrame f {};
    f.width=w; f.height=h; f.gpu_bgra=cache.Get();
    f.experiments=video::experiment::frame_reuse | video::experiment::fused_color;
    FrameReuse reuse;
    StreamCaptureOptions options {};
    options.experiments=f.experiments;
    options.sustained_motion=true;
    HostVideoEncoder encoder;
    EncodedAccessUnit unit;
    if (!encoder.configure(w,h,144,50000,false,&f,1) || !encoder.uses_gpu_input()) return true;
    std::vector<uint32_t> source_bytes(w*h), cleared(w*h,0);
    uint64_t combined=0;
    for (unsigned i=0; i<9; ++i) {
      const bool single=i==5;
      if (single) source_bytes.back()^=0x00ffffff;
      else for (unsigned j=0; j<w*h; ++j) source_bytes[j]=0x43210000u + 31*i + j*137u;
      ctx->UpdateSubresource(source.Get(),0,nullptr,source_bytes.data(),4*w,0);
      f.changed_bounds=single?DesktopRect{w-1,h-1,w,h}:DesktopRect{0,0,w,h};
      f.regions.clear();
      f.damage_time.conservative=!single;
      f.avoided_copy_bytes=0;
      update_snapshot(device,ctx,source.Get(),cache.Get(),f,w,h,false,i!=0,
                      DesktopState::Ordinary,options,reuse,i==6 ? nullptr : &encoder);
      if ((!i || single || i==6) && f.prepared_input) return false;
      if (f.prepared_input && f.avoided_copy_bytes != uint64_t(w)*h*4) return false;
      combined+=f.prepared_input!=0;
      ctx->UpdateSubresource(source.Get(),0,nullptr,cleared.data(),4*w,0);
      ctx->CopyResource(readback.Get(),cache.Get());
      D3D11_MAPPED_SUBRESOURCE mapped {};
      if (FAILED(ctx->Map(readback.Get(),0,D3D11_MAP_READ,0,&mapped))) return false;
      bool same=true;
      for (unsigned y=0; y<h; ++y)
        if (std::memcmp(static_cast<const uint8_t*>(mapped.pData)+y*mapped.RowPitch,
                        source_bytes.data()+y*w,4*w)!=0) same=false;
      ctx->Unmap(readback.Get(),0);
      if (!same) return false;
      if (i==4) continue; // no admission, next change is only the final pixel
      if (!encoder.encode_bgra_frame(f,unit) || unit.annex_b_bytes.empty()) return false;
      reuse.committed();
    }
    f.prepared_input=0;
    encoder.request_idr();
    std::cout<<"combined GPU snapshots = "<<combined<<" (including one deferred frame)\n";
    return encoder.encode_bgra_frame(f,unit) && unit.is_keyframe;
  }

  bool check_hdr(ID3D11Device *device, ID3D11DeviceContext *ctx) {
    constexpr float white = 3.0f; // 240 nit SDR white on the source
    using DirectX::PackedVector::XMHALF4;
    auto linear = [](float s) {
      return s <= 0.04045f ? s/12.92f : std::pow((s + 0.055f) / 1.055f, 2.4f);
    };
    std::vector<XMHALF4> pixels(64*32);
    for (auto &px : pixels) px = XMHALF4(0.f, white*linear(181/255.f), white*linear(151/255.f), 1.f);
    D3D11_TEXTURE2D_DESC desc {};
    desc.Width = 64;
    desc.Height = 32;
    desc.MipLevels = desc.ArraySize = desc.SampleDesc.Count = 1;
    desc.Format = DXGI_FORMAT_R16G16B16A16_FLOAT;
    desc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
    ComPtr<ID3D11Texture2D> src;
    const D3D11_SUBRESOURCE_DATA data {pixels.data(), 64U * sizeof(XMHALF4), 0};
    if (FAILED(device->CreateTexture2D(&desc, &data, &src))) return false;
    host_daemon::FusedColor fused;
    if (fused.open(device)) {
      D3D11_TEXTURE2D_DESC out=desc;
      out.Width=out.Height=128;
      out.Format=DXGI_FORMAT_NV12;
      out.BindFlags=D3D11_BIND_UNORDERED_ACCESS | D3D11_BIND_RENDER_TARGET;
      ComPtr<ID3D11Texture2D> nv12,readback;
      if (FAILED(device->CreateTexture2D(&out,nullptr,&nv12))) return false;
      host_daemon::StreamViewport dest {0,0,64,32};
      dest.fit(128,128);
      if (!fused.convert(src.Get(),nv12.Get(),dest,white)) return false;
      out.BindFlags=0;
      out.Usage=D3D11_USAGE_STAGING;
      out.CPUAccessFlags=D3D11_CPU_ACCESS_READ;
      if (FAILED(device->CreateTexture2D(&out,nullptr,&readback))) return false;
      ctx->CopyResource(readback.Get(),nv12.Get());
      D3D11_MAPPED_SUBRESOURCE sample {};
      if (FAILED(ctx->Map(readback.Get(),0,D3D11_MAP_READ,0,&sample))) return false;
      auto p=static_cast<const uint8_t*>(sample.pData);
      int y=p[64*sample.RowPitch+64],u=p[160*sample.RowPitch+64],v=p[160*sample.RowPitch+65];
      const bool bars_ok=p[0]==16 && p[128*sample.RowPitch]==128 && p[128*sample.RowPitch+1]==128;
      ctx->Unmap(readback.Get(),0);
      std::cout << "Fused FP16 BT.709 YUV = " << y << "," << u << "," << v << " bars=" << bars_ok << "\n";
      if(!bars_ok || std::abs(y-137)>1 || std::abs(u-133)>1 || std::abs(v-50)>1) return false;
    }
    host_daemon::ScRgbToSdr tonemap;
    host_daemon::CapturedDesktopFrame frame {};
    frame.width = 64;
    frame.height = 32;
    frame.changed_bounds = {0,0,64,32};
    frame.gpu_bgra = tonemap.convert(device, ctx, src.Get(), white, frame.changed_bounds);
    if (!frame.gpu_bgra) return false;
    host_daemon::StreamViewport test_area {0,0,64,32};
    test_area.fit(128,128);
    host_daemon::DesktopPatch color_patch;
    color_patch.commit_base(13);
    auto raw = frame;
    raw.gpu_bgra = src.Get();
    raw.sdr_white = white;
    color_patch.observe(raw);
    if (!color_patch.prepare(raw,test_area) || color_patch.bgra()[2] > 2 ||
        std::abs(int(color_patch.bgra()[1])-181) > 1 || std::abs(int(color_patch.bgra()[0])-151) > 1) return false;
    // Change the source to white but update only its center. Old RGB outside
    // the dirty rectangle must survive a partial render without seams.
    for (auto &px : pixels) px = XMHALF4(white, white, white, 1.f);
    ctx->UpdateSubresource(src.Get(), 0, nullptr, pixels.data(), data.SysMemPitch, 0);
    if (!tonemap.convert(device, ctx, src.Get(), white, {12, 4, 32, 28})) return false;
    host_daemon::StreamViewport viewport {0,0,64,32};
    viewport.fit(128,128);
    host_daemon::DesktopPatch patch;
    patch.commit_base(7);
    patch.observe(frame);
    if (!patch.prepare(frame, viewport)) return false;
    const auto &bytes = patch.bgra();
    const auto &rect = patch.geometry();
    if (rect[2] != 0 || rect[3] != 16384 || rect[4] != 65535 || rect[5] != 49151) return false;
    const auto *inside = &bytes[(12*64+16)*4];
    std::cout << "scRGB -> SDR sample " << int(bytes[2]) << "," << int(bytes[1]) << "," << int(bytes[0])
              << ", white " << int(inside[0]) << "\n";
    return bytes[2] < 2 && std::abs(int(bytes[1])-181) < 2 && std::abs(int(bytes[0])-151) < 2 &&
           inside[0] >= 252 && inside[1] >= 252 && inside[2] >= 252;
  }

  int run(HWND hwnd, bool fused, bool require_qsv) {
    using Result = stage::D3D11Presenter::Result;
    using Clock = video::FrameDeadline::Clock;
    stage::D3D11Presenter presenter;
    if (!presenter.open(hwnd)) return 77;
    if (presenter.prepare_video(0, 720) || presenter.prepare_video(3840, 2159) ||
        presenter.prepare_video(4096, 4096)) return 22;
    const bool prewarmed = presenter.prepare_video(1280, 720);
    std::cout << "D3D11 NV12 initialization = " << (prewarmed ? "prepared" : "lazy") << "\n";
    if (fused && !check_native_sdr(presenter.device(), presenter.context())) return 18;
    if (fused && !check_snapshot(presenter.device(), presenter.context())) return 24;
    if (!check_hdr(presenter.device(), presenter.context())) return 17;
    host_daemon::HostVideoEncoder enc;
    stage::StageFfmpegVideoDecoder dec;
    dec.set_render_device(presenter.device());
    constexpr unsigned w = 1920, h = 1080;
    std::vector<uint32_t> pixels(w * h);
    for (unsigned y = 0; y < h; ++y) {
      for (unsigned x = 0; x < w; ++x) pixels[y * w + x] = bars[x * bars.size() / w];
    }
    D3D11_TEXTURE2D_DESC desc {};
    desc.Width = w;
    desc.Height = h;
    desc.MipLevels = desc.ArraySize = desc.SampleDesc.Count = 1;
    desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
    desc.BindFlags = D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET;
    const D3D11_SUBRESOURCE_DATA data {pixels.data(), w * 4U, 0};
    ComPtr<ID3D11Texture2D> tex;
    if (FAILED(presenter.device()->CreateTexture2D(&desc, &data, &tex))) return 1;
    ComPtr<ID3D11Texture2D> second;
    auto *dev = presenter.device();
    auto *ctx = presenter.context();
    if (FAILED(dev->CreateTexture2D(&desc, &data, &second))) return 12;
    host_daemon::D3D11Damage diff;
    if (diff.classify(dev, ctx, tex.Get(), second.Get(), 1000) != 0) return 13;
    const uint32_t dot = 0xff123456U;
    const D3D11_BOX box {w - 1, h - 1, 0, w, h, 1};
    ctx->UpdateSubresource(second.Get(), 0, &box, &dot, 4, 0);
    host_daemon::DesktopRect dirty {};
    if (diff.classify(dev, ctx, tex.Get(), second.Get(), 1000, &dirty) != 1 ||
        dirty.right != w || dirty.bottom != h || dirty.width() != 8 || dirty.height() != 8) return 14;
    // The pixel at the lower-right must not leak into adjacent dirty
    // rectangles. Check unaligned origins, clipped 8x8 tiles and alpha.
    dirty = {w - 10, h - 10, w - 1, h};
    if (diff.classify(dev, ctx, tex.Get(), second.Get(), 1, &dirty) != 0 || !dirty.empty()) return 18;
    dirty = {w - 9, h - 9, w, h};
    if (diff.classify(dev, ctx, tex.Get(), second.Get(), 1, &dirty) != 1 ||
        dirty.left != w - 1 || dirty.top != h - 1 || dirty.right != w || dirty.bottom != h) return 19;
    const uint32_t transparent = pixels.back() & 0xffffffU;
    ctx->UpdateSubresource(second.Get(), 0, &box, &transparent, 4, 0);
    if (diff.classify(dev, ctx, tex.Get(), second.Get(), 1, &dirty) != 0 || !dirty.empty()) return 20;
    ComPtr<ID3D11RenderTargetView> target;
    if (FAILED(dev->CreateRenderTargetView(second.Get(), nullptr, &target))) return 15;
    constexpr float black[4] {};
    ctx->ClearRenderTargetView(target.Get(), black);
    if (diff.classify(dev, ctx, tex.Get(), second.Get(), 1000) != 1000) return 16;
    ctx->CopyResource(second.Get(), tex.Get());
    dirty = {119, 24, 227, 91};
    if (diff.classify(dev, ctx, tex.Get(), second.Get(), 4, &dirty) != 0 || !dirty.empty()) return 21;
    host_daemon::CapturedDesktopFrame frame {};
    frame.width = w;
    frame.height = h;
    frame.gpu_bgra = tex.Get();
    if (fused) frame.experiments |= video::experiment::fused_color;
    const host_daemon::HostEncoderSettings settings {require_qsv ? "qsv" : "auto"};
    if (!enc.configure(1280, 720, 60, 12000, false, &frame, 1, settings)) return 77;
    if (!enc.uses_gpu_input()) return 2;
    if (require_qsv && enc.active_encoder_name() != "h264_qsv") return 24;

    int shown = 0;
    host_daemon::EncodedAccessUnit au;
    for (unsigned i = 0; i < 32U; ++i) {
      if (i == 16) {
        enc.request_idr();
        SetWindowPos(hwnd, nullptr, 0, 0, 960, 540, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
      }
      if (!enc.encode_bgra_frame(frame, au)) {
        if (i == 0 || i == 16) return 25;
        continue;
      }
      if (fused != bool(au.experiments_used & video::experiment::fused_color)) {
        if (!fused) return 23;
        std::cout << "NV12 UAV unsupported, verified video processor fallback\n";
        return 77;
      }
      if ((i == 0 || i == 16) &&
          (!au.is_keyframe || !host_daemon::independent_refresh(au.annex_b_bytes, 1))) return 3;
      auto &bytes = au.annex_b_bytes;
      const auto len = bytes.size();
      bytes.resize(len + AV_INPUT_BUFFER_PADDING_SIZE, 0);
      stage::VibeCSliceView slice {};
      slice.data = bytes.data();
      slice.len = len;
      slice.frame_id = i + 1;
      slice.frame_flags = au.is_keyframe ? VSP_VIDEO_FLAG_KEYFRAME : 0;
      const auto started = Clock::now();
      if (dec.decode_annex_b_slice(slice) < 0) return 4;
      if (!dec.has_new_frame()) continue;
      const auto &s = dec.consume_latest_surface();
      if (s.format != stage::DecodedSurfaceFormat::D3d11 || !s.texture || s.width != 1280 ||
          s.height != 720 || !s.y_plane.empty() || !frame.bgra_pixels.empty()) return 5;
      const auto draw = presenter.draw(&s);
      if (draw == Result::Failed) return 6;
      if (draw != Result::Ready) continue;
      if ((i == 0 || i == 16) && !check_pixels(presenter)) return 7;
      const video::FrameDeadline limit {started, 60};
      auto at = Clock::now();
      const auto present = presenter.present(&limit, at);
      if (present == Result::Failed) return 8;
      if (present == Result::Ready) {
        if (!limit.admits(at)) return 9;
        ++shown;
      }
    }
    std::cout << enc.active_encoder_name() << ", " << dec.active_decoder_label()
              << ", decoded " << dec.frames_decoded() << ", presented " << shown << "\n";
    if (dec.frames_decoded() < 28 || shown == 0) return 10;
    const host_daemon::HostEncoderSettings tuned {settings.vendor, "3", "faster", "balanced", 24};
    if (!enc.configure(1280, 720, 60, 12000, false, &frame, 1, tuned) || !enc.uses_gpu_input() ||
        !enc.encode_bgra_frame(frame, au) || !au.is_keyframe ||
        !host_daemon::independent_refresh(au.annex_b_bytes, 1)) return 26;
    if (require_qsv && enc.active_encoder_name() != "h264_qsv") return 27;
    // Snapshot only on demand, outside the steady-state presentation deadline.
    const auto &live = dec.consume_latest_surface();
    const auto *texture = live.texture;
    stage::DecodedVideoSurface scratch;
    const auto *snapshot = dec.screenshot_surface(scratch);
    if (snapshot != &scratch || snapshot->width != 1280 || snapshot->height != 720 ||
        snapshot->frame_id != live.frame_id || snapshot->y_plane.empty() ||
        live.texture != texture || !texture || !live.y_plane.empty() ||
        live.format != stage::DecodedSurfaceFormat::D3d11) return 28;
    if (!dec.fallback_to_cpu_surfaces() || dec.consume_latest_surface().y_plane.empty()) return 11;
    return 0;
  }
  int run_hdr10(HWND hwnd) {
    using DirectX::PackedVector::XMHALF4;
    using Result = stage::D3D11Presenter::Result;
    stage::D3D11Presenter presenter;
    if (!presenter.open(hwnd, true)) return 77;
    if (!presenter.hdr10_active() || presenter.swapchain_format() != DXGI_FORMAT_R10G10B10A2_UNORM)
      return 31;
    auto *dev = presenter.device();
    auto *ctx = presenter.context();
    std::vector<XMHALF4> fp16(64 * 32, XMHALF4(12.5f, 12.5f, 12.5f, 1.f)); // 1000 nits white
    D3D11_TEXTURE2D_DESC sd {};
    sd.Width = 64;
    sd.Height = 32;
    sd.MipLevels = sd.ArraySize = sd.SampleDesc.Count = 1;
    sd.Format = DXGI_FORMAT_R16G16B16A16_FLOAT;
    sd.BindFlags = D3D11_BIND_SHADER_RESOURCE;
    const D3D11_SUBRESOURCE_DATA init {fp16.data(), 64U * sizeof(XMHALF4), 0};
    ComPtr<ID3D11Texture2D> src;
    if (FAILED(dev->CreateTexture2D(&sd, &init, &src))) return 32;
    host_daemon::FusedColor fused;
    if (!fused.open(dev, false, true)) return 77;
    D3D11_TEXTURE2D_DESC pd = sd;
    pd.Width = pd.Height = 128;
    pd.Format = DXGI_FORMAT_P010;
    pd.BindFlags = D3D11_BIND_UNORDERED_ACCESS | D3D11_BIND_RENDER_TARGET;
    ComPtr<ID3D11Texture2D> p010, staging;
    if (FAILED(dev->CreateTexture2D(&pd, nullptr, &p010))) return 33;
    host_daemon::StreamViewport area {0, 0, 64, 32};
    area.fit(128, 128);
    if (!fused.convert(src.Get(), p010.Get(), area, 1.f)) return 34;
    pd.BindFlags = 0;
    pd.Usage = D3D11_USAGE_STAGING;
    pd.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    if (FAILED(dev->CreateTexture2D(&pd, nullptr, &staging))) return 35;
    ctx->CopyResource(staging.Get(), p010.Get());
    D3D11_MAPPED_SUBRESOURCE mapped {};
    if (FAILED(ctx->Map(staging.Get(), 0, D3D11_MAP_READ, 0, &mapped))) return 36;
    const auto *bytes = static_cast<const uint8_t *>(mapped.pData);
    const uint16_t bar_y = *reinterpret_cast<const uint16_t *>(bytes);
    const auto *bar_uv = reinterpret_cast<const uint16_t *>(bytes + 128 * mapped.RowPitch);
    const uint16_t mid_y = reinterpret_cast<const uint16_t *>(bytes + 64 * mapped.RowPitch)[64];
    const auto *mid_uv = reinterpret_cast<const uint16_t *>(bytes + 160 * mapped.RowPitch);
    ctx->Unmap(staging.Get(), 0);
    const int y10 = mid_y >> 6, u10 = mid_uv[64] >> 6, v10 = mid_uv[65] >> 6;
    std::cout << "Fused FP16->P010 PQ 1000nit YUV10 = " << y10 << "," << u10 << "," << v10 << "\n";
    if (bar_y != (64U << 6) || bar_uv[0] != (512U << 6) || bar_uv[1] != (512U << 6)) return 37;
    if (std::abs(y10 - 723) > 4 || std::abs(u10 - 512) > 2 || std::abs(v10 - 512) > 2) return 38;

    host_daemon::CapturedDesktopFrame frame {};
    frame.width = 64;
    frame.height = 32;
    frame.hdr10 = true;
    frame.gpu_bgra = src.Get();
    host_daemon::HostVideoEncoder enc;
    uint32_t codec = 0;
    for (uint32_t c : {2U, 3U}) {
      if (enc.configure(1280, 720, 60, 12000, false, &frame, c, {}, true) && enc.uses_gpu_input()) {
        codec = c;
        break;
      }
    }
    if (!codec) return 77;
    stage::StageFfmpegVideoDecoder dec;
    dec.set_render_device(dev);
    host_daemon::EncodedAccessUnit au;
    for (unsigned i = 0; i < 8U; ++i) {
      if (!enc.encode_bgra_frame(frame, au)) continue;
      auto &buf = au.annex_b_bytes;
      const auto len = buf.size();
      buf.resize(len + AV_INPUT_BUFFER_PADDING_SIZE, 0);
      stage::VibeCSliceView slice {};
      slice.data = buf.data();
      slice.len = len;
      slice.frame_id = i + 1;
      slice.frame_flags = au.is_keyframe ? VSP_VIDEO_FLAG_KEYFRAME : 0;
      slice.performance_plan = uint64_t(codec) << 8;
      if (dec.decode_annex_b_slice(slice) < 0) return 39;
      if (!dec.has_new_frame()) continue;
      const auto &s = dec.consume_latest_surface();
      if (s.format != stage::DecodedSurfaceFormat::D3d11 || !s.texture || !s.hdr_pq || !s.bt2020)
        return 40;
      if (presenter.draw(&s) == Result::Failed) return 41;
      auto at = video::FrameDeadline::Clock::now();
      if (presenter.present(nullptr, at) == Result::Failed) return 42;
      return 0;
    }
    return 43;
  }
}

int main(int argc, char **argv) {
  HWND window = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, L"STATIC", L"", WS_POPUP,
    0, 0, 1280, 720, nullptr, nullptr, GetModuleHandleW(nullptr), nullptr);
  if (!window) return 77;
  const std::string_view arg = argc > 1 ? argv[1] : "";
  const int rc = arg == "--hdr10" ? run_hdr10(window) : run(window, arg == "--fused", arg == "--qsv");
  DestroyWindow(window);
  if (rc) std::cerr << "D3D11 media test status " << rc << "\n";
  return rc;
}
