#include "d3d11_fused_color.h"

#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
#include "d3d11_shader.h"
#include <algorithm>

namespace vibe::host_daemon {
  namespace {
    // Even bars, per-pixel BT.709 luma and 2x2 box-filtered chroma. The
    // 6:5 path integrates pixel areas and preserves text and isolated lines.
    constexpr char program[] = R"(
      cbuffer Mapping : register(b0) {
        uint2 srcSize; uint2 dstSize;
        uint2 origin; uint2 content;
        float scale; uint hdr; uint area6; uint mode;
      };
      Texture2D<float4> fp : register(t0);
      RWTexture2D<unorm float> planeY : register(u0);
      RWTexture2D<unorm float2> planeUV : register(u1);
#if !FIXED_CENTER && !HDR10_PQ
      RWTexture2D<unorm float4> snapshot : register(u2);
#endif
#if FIXED_CENTER
      Texture1D<float4> xmap: register(t1);
      Texture1D<float4> ymap: register(t2);
      SamplerState lin: register(s0);
      float3 sampleColor(uint2 p) {
        float4 x=xmap.Load(int2(p.x,0));
        float4 y=ymap.Load(int2(p.y,0));
        float3 a=fp.SampleLevel(lin,float2(x.x,y.x),0).rgb;
        [branch] if (x.z>0 || y.z>0) {
          float3 b=fp.SampleLevel(lin,float2(x.y,y.x),0).rgb;
          float3 c=fp.SampleLevel(lin,float2(x.x,y.y),0).rgb;
          float3 d=fp.SampleLevel(lin,float2(x.y,y.y),0).rgb;
          a=lerp(lerp(a,b,x.z),lerp(c,d,x.z),y.z);
        }
        return a*x.w*y.w;
      }
#else
#if HDR10_PQ
      float3 toLinear709(float3 c) {
        return lerp(c / 12.92, pow((c + 0.055) / 1.055, 2.4), step(0.04045, c));
      }
      float3 toPq2020(float3 rgb709Nits) {
        float3 rgb2020 = float3(
          dot(rgb709Nits, float3(0.6274039, 0.3292830, 0.0433131)),
          dot(rgb709Nits, float3(0.0690973, 0.9195404, 0.0113623)),
          dot(rgb709Nits, float3(0.0163914, 0.0880133, 0.8955953))
        );
        float3 y = clamp(rgb2020 / 10000.0, 0.0, 1.0);
        float3 ym1 = pow(y, 0.1593017578125);
        return pow((0.8359375 + 18.8515625 * ym1) / (1.0 + 18.6875 * ym1), 78.84375);
      }
      float3 rgbAt(int2 p) {
        float3 value = fp.Load(int3(clamp(p, 0, int2(srcSize)-1), 0)).rgb;
        float3 nits = hdr ? max(0.0, value) * 80.0 : toLinear709(saturate(value)) * (80.0 / max(scale, 1e-4));
        return toPq2020(nits);
      }
#else
      float3 rgbAt(int2 p) {
        float3 value = fp.Load(int3(clamp(p, 0, int2(srcSize)-1), 0)).rgb;
        if (!hdr) return value;
        float3 rgb = max(0.0, value * scale);
        float peak = max(rgb.r, max(rgb.g, rgb.b));
        if (peak > 0.98) {
          float above = peak - 0.98;
          rgb *= (0.98 + above / (1.0 + 50.0 * above)) / peak;
        }
        return lerp(rgb * 12.92, 1.055 * pow(rgb, 1.0/2.4) - 0.055, step(0.0031308, rgb));
      }
#endif
      float3 sampleColor(uint2 p) {
        if (all(srcSize == content)) return rgbAt(p);
        int2 xy;
        float2 f;
        if (area6) {
          xy = int2(p*6u/5u);
          f = (float2(p%5u) + 1.0) / 6.0;
        } else {
          float2 pos = (float2(p) + 0.5) * float2(srcSize) / float2(content) - 0.5;
          xy = int2(floor(pos));
          f = frac(pos);
        }
        return lerp(lerp(rgbAt(xy), rgbAt(xy+int2(1,0)), f.x),
                    lerp(rgbAt(xy+int2(0,1)), rgbAt(xy+int2(1,1)), f.x), f.y);
      }
#endif
#if HDR10_PQ
      float luma(float3 rgb) { return dot(rgb,float3(.2627,.6780,.0593)); }
      float yOut(float3 rgb) { return round(clamp(64.0+876.0*luma(rgb), 64.0, 940.0))*(64.0/65535.0); }
      float2 uvOut(float3 avg) {
        float2 uv = round(clamp(512.0+896.0*(avg.br-luma(avg))/float2(1.8814,1.4746), 64.0, 960.0));
        return uv*(64.0/65535.0);
      }
      float yBlack() { return 4096.0/65535.0; }
      float2 uvNeutral() { return float2(32768.0,32768.0)/65535.0; }
#else
      float luma(float3 rgb) { return dot(rgb,float3(.2126,.7152,.0722)); }
      float yOut(float3 rgb) { return (16.0+219.0*luma(rgb))/255.0; }
      float2 uvOut(float3 avg) { return (128.0+224.0*(avg.br-luma(avg))/float2(1.8556,1.5748))/255.0; }
      float yBlack() { return 16.0/255.0; }
      float2 uvNeutral() { return float2(128.0,128.0)/255.0; }
#endif
      [numthreads(16,8,1)]
      void main(uint3 tid: SV_DispatchThreadID) {
        uint2 p = tid.xy*2;
        if (any(p >= dstSize)) return;
        if (mode == 1 || any(p < origin) || any(p >= origin+content)) {
          planeY[p] = planeY[p+uint2(1,0)] = planeY[p+uint2(0,1)] = planeY[p+uint2(1,1)] = yBlack();
          planeUV[tid.xy] = uvNeutral();
          return;
        }
        uint2 pos=p-origin;
        float3 a,b,c,d;
#if !FIXED_CENTER && !HDR10_PQ
        // Four adjacent input texels already cover this NV12 block.
        // Keep the scaling and scRGB math out of the native SDR path.
        [branch] if (!hdr && all(srcSize == content) && all(((content | origin) & 1u) == 0u)) {
          float4 tl=fp.Load(int3(pos,0)), tr=fp.Load(int3(pos+uint2(1,0),0));
          float4 bl=fp.Load(int3(pos+uint2(0,1),0)), br=fp.Load(int3(pos+uint2(1,1),0));
          [branch] if (mode == 2) {
            snapshot[p]=tl;
            snapshot[p+uint2(1,0)]=tr;
            snapshot[p+uint2(0,1)]=bl;
            snapshot[p+uint2(1,1)]=br;
          }
          a=tl.rgb; b=tr.rgb; c=bl.rgb; d=br.rgb;
        } else
#endif
        {
          a=sampleColor(pos); b=sampleColor(pos+uint2(1,0));
          c=sampleColor(pos+uint2(0,1)); d=sampleColor(pos+uint2(1,1));
        }
        planeY[p]=yOut(a);
        planeY[p+uint2(1,0)]=yOut(b);
        planeY[p+uint2(0,1)]=yOut(c);
        planeY[p+uint2(1,1)]=yOut(d);
        float3 avg=(a+b+c+d)*.25;
        planeUV[tid.xy]=uvOut(avg);
      }
    )";
    struct Parameters {
      UINT sw, sh, dw, dh, left, top, w, h;
      float scale;
      UINT hdr, area6, mode;
    };
    static_assert(sizeof(Parameters) == 48);
  } // namespace

  bool FusedColor::open(ID3D11Device *device, bool spatial, bool hdr10) {
    disabled_ = true;
    if (!device || device->GetFeatureLevel() < D3D_FEATURE_LEVEL_11_0) return false;
    device_ = device;
    device_->GetImmediateContext(&context_);
    spatial_ = spatial && !hdr10;
    hdr10_ = hdr10;
    if (spatial_) {
      D3D11_SAMPLER_DESC sd {};
      sd.Filter = D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT;
      sd.AddressU = sd.AddressV = sd.AddressW = D3D11_TEXTURE_ADDRESS_CLAMP;
      sd.MaxLOD = D3D11_FLOAT32_MAX;
      sd.MaxAnisotropy = 1;
      sd.ComparisonFunc = D3D11_COMPARISON_NEVER;
      if (FAILED(device_->CreateSamplerState(&sd, &sampler_))) return false;
    }
    const D3D_SHADER_MACRO defines[] = {
        {"FIXED_CENTER", spatial_ ? "1" : "0"},
        {"HDR10_PQ", hdr10_ ? "1" : "0"},
        {nullptr, nullptr}};
    if (!d3d11::create_compute_shader(device_.Get(), program, "main", shader_, "cs_5_0", defines))
      return false;
    D3D11_BUFFER_DESC cb {};
    cb.ByteWidth = sizeof(Parameters);
    cb.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
    if (FAILED(device_->CreateBuffer(&cb, nullptr, &constants_)) || !probe()) return false;
    disabled_ = false;
    return true;
  }

  bool FusedColor::bind_target(ID3D11Texture2D *dst, Views &view) {
    D3D11_UNORDERED_ACCESS_VIEW_DESC d {};
    d.ViewDimension = D3D11_UAV_DIMENSION_TEXTURE2D;
    d.Format = hdr10_ ? DXGI_FORMAT_R16_UNORM : DXGI_FORMAT_R8_UNORM;
    view = {};
    if (FAILED(device_->CreateUnorderedAccessView(dst, &d, &view.y))) return false;
    d.Format = hdr10_ ? DXGI_FORMAT_R16G16_UNORM : DXGI_FORMAT_R8G8_UNORM;
    if (FAILED(device_->CreateUnorderedAccessView(dst, &d, &view.uv))) return false;
    view.target = dst;
    return true;
  }

  // Some drivers accept plane views but silently unbind one on dispatch.
  // Verify the two planes once on a synthetic 16x16 image, never on user pixels.
  bool FusedColor::probe() {
    D3D11_TEXTURE2D_DESC d {};
    d.Width = d.Height = 16;
    d.MipLevels = d.ArraySize = d.SampleDesc.Count = 1;
    d.Format = hdr10_ ? DXGI_FORMAT_P010 : DXGI_FORMAT_NV12;
    d.BindFlags = D3D11_BIND_UNORDERED_ACCESS | D3D11_BIND_RENDER_TARGET;
    ComPtr<ID3D11Texture2D> surface, check;
    Views view;
    if (FAILED(device_->CreateTexture2D(&d, nullptr, &surface)) || !bind_target(surface.Get(), view))
      return false;
    d.Usage = D3D11_USAGE_STAGING;
    d.BindFlags = 0;
    d.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    if (FAILED(device_->CreateTexture2D(&d, nullptr, &check))) return false;
    const Parameters v {16, 16, 16, 16, 0, 0, 16, 16, 1.f, 0, 0, 1};
    context_->UpdateSubresource(constants_.Get(), 0, nullptr, &v, 0, 0);
    ID3D11UnorderedAccessView *views[] = {view.y.Get(), view.uv.Get()};
    context_->CSSetShader(shader_.Get(), nullptr, 0);
    context_->CSSetConstantBuffers(0, 1, constants_.GetAddressOf());
    context_->CSSetUnorderedAccessViews(0, 2, views, nullptr);
    context_->Dispatch(1, 1, 1);
    ID3D11UnorderedAccessView *no_views[2] {};
    ID3D11Buffer *none = nullptr;
    context_->CSSetUnorderedAccessViews(0, 2, no_views, nullptr);
    context_->CSSetConstantBuffers(0, 1, &none);
    context_->CSSetShader(nullptr, nullptr, 0);
    context_->CopyResource(check.Get(), surface.Get());
    D3D11_MAPPED_SUBRESOURCE mapped {};
    if (FAILED(context_->Map(check.Get(), 0, D3D11_MAP_READ, 0, &mapped))) return false;
    const auto *data = static_cast<const uint8_t *>(mapped.pData);
    bool ok = false;
    if (hdr10_) {
      const auto y0 = *reinterpret_cast<const uint16_t *>(data);
      const auto *uv = reinterpret_cast<const uint16_t *>(data + 16 * mapped.RowPitch);
      ok = y0 == (64U << 6) && uv[0] == (512U << 6) && uv[1] == (512U << 6);
    } else {
      ok = data[0] == 16 && data[16 * mapped.RowPitch] == 128 && data[16 * mapped.RowPitch + 1] == 128;
    }
    context_->Unmap(check.Get(), 0);
    return ok;
  }

  bool FusedColor::convert(ID3D11Texture2D *src, ID3D11Texture2D *dst, const StreamViewport &area,
                           float white, ID3D11Texture2D *snapshot) {
    if (!available() || !src || !dst || area.content_w <= 0 || area.content_h <= 0 ||
        (!spatial_ && (area.width > 2 * area.content_w || area.height > 2 * area.content_h)))
      return false;
    const auto dw = spatial_ ? video::FixedAxis {UINT(area.out_w)}.coded() : UINT(area.out_w);
    const auto dh = spatial_ ? video::FixedAxis {UINT(area.out_h)}.coded() : UINT(area.out_h);
    // The duplication frame is only valid inside this call. Never cache
    // its SRV, even when the driver recycles the same surface address.
    ComPtr<ID3D11ShaderResourceView> transient;
    bool check_bindings = false;
    if (snapshot) {
      if (hdr10_ || spatial_ || snapshot == src || area.needs_bars() || area.width != area.out_w ||
          area.height != area.out_h || ((dw | dh) & 1U)) return false;
      D3D11_TEXTURE2D_DESC a {}, b {};
      src->GetDesc(&a);
      snapshot->GetDesc(&b);
      if (a.Width != dw || a.Height != dh || a.Format != DXGI_FORMAT_B8G8R8A8_UNORM ||
          a.Width != b.Width || a.Height != b.Height || a.Format != b.Format ||
          !(a.BindFlags & D3D11_BIND_SHADER_RESOURCE) || !(b.BindFlags & D3D11_BIND_UNORDERED_ACCESS))
        return false;
      if (cache_.Get() != snapshot) {
        cache_ = snapshot;
        cache_view_.Reset();
        if (FAILED(device_->CreateUnorderedAccessView(snapshot, nullptr, &cache_view_))) return false;
        check_bindings = true;
      }
      if (!cache_view_ || FAILED(device_->CreateShaderResourceView(src, nullptr, &transient))) return false;
    } else if (input_.Get() != src) {
      if (FAILED(device_->CreateShaderResourceView(src, nullptr, source_.ReleaseAndGetAddressOf()))) {
        disabled_ = true;
        return false;
      }
      input_ = src;
      viewport_ = {};
    }
    Views *out = nullptr;
    for (auto &v : outputs_)
      if (v.target.Get() == dst) out = &v;
    if (!out) {
      out = &outputs_[next_++ % outputs_.size()];
      if (!bind_target(dst, *out)) {
        disabled_ = true;
        return false;
      }
    }
    if (viewport_ != area || white_ != white || writing_snapshot_ != bool(snapshot)) {
      D3D11_TEXTURE2D_DESC d {};
      src->GetDesc(&d);
      if (spatial_ &&
          (d.Format != DXGI_FORMAT_B8G8R8A8_UNORM ||
           !x_.set(device_.Get(), {UINT(area.out_w), d.Width, UINT(area.left), UINT(area.content_w)}) ||
           !y_.set(device_.Get(), {UINT(area.out_h), d.Height, UINT(area.top), UINT(area.content_h)})))
        return false;
      D3D11_TEXTURE2D_DESC output {};
      dst->GetDesc(&output);
      if (output.Width < dw || output.Height < dh) return false;
      const Parameters v {
          UINT(area.width),
          UINT(area.height),
          dw,
          dh,
          spatial_ ? 0U : UINT(area.left),
          spatial_ ? 0U : UINT(area.top),
          spatial_ ? dw : UINT(area.content_w),
          spatial_ ? dh : UINT(area.content_h),
          1.f / std::max(1.f, white),
          UINT(d.Format == DXGI_FORMAT_R16G16B16A16_FLOAT),
          UINT(area.width * 5 == area.content_w * 6 && area.height * 5 == area.content_h * 6),
          snapshot ? 2U : 0U};
      writing_snapshot_ = snapshot != nullptr;
      context_->UpdateSubresource(constants_.Get(), 0, nullptr, &v, 0, 0);
      white_ = white;
      viewport_ = area;
    }
    ID3D11UnorderedAccessView *targets[] = {out->y.Get(), out->uv.Get(), snapshot ? cache_view_.Get() : nullptr};
    const UINT count = snapshot ? 3U : 2U;
    context_->CSSetShader(shader_.Get(), nullptr, 0);
    context_->CSSetConstantBuffers(0, 1, constants_.GetAddressOf());
    ID3D11ShaderResourceView *inputs[] {snapshot ? transient.Get() : source_.Get(), x_.srv.Get(), y_.srv.Get()};
    context_->CSSetShaderResources(0, spatial_ ? 3 : 1, inputs);
    if (spatial_) context_->CSSetSamplers(0, 1, sampler_.GetAddressOf());
    context_->CSSetUnorderedAccessViews(0, count, targets, nullptr);
    if (check_bindings) {
      ID3D11UnorderedAccessView *bound[3] {};
      context_->CSGetUnorderedAccessViews(0, count, bound);
      for (UINT i=0; i<count; ++i) {
        if (bound[i] != targets[i]) cache_view_.Reset();
        if (bound[i]) bound[i]->Release();
      }
    }
    const bool ready = !snapshot || cache_view_;
    if (ready) context_->Dispatch((dw + 31) / 32, (dh + 15) / 16, 1);
    ID3D11UnorderedAccessView *no_views[3] {};
    ID3D11Buffer *none = nullptr;
    ID3D11ShaderResourceView *empty[3] {};
    context_->CSSetUnorderedAccessViews(0, count, no_views, nullptr);
    context_->CSSetConstantBuffers(0, 1, &none);
    context_->CSSetShaderResources(0, spatial_ ? 3 : 1, empty);
    if (spatial_) {
      ID3D11SamplerState *none_sampler = nullptr;
      context_->CSSetSamplers(0, 1, &none_sampler);
    }
    context_->CSSetShader(nullptr, nullptr, 0);
    return ready;
  }
} // namespace vibe::host_daemon
#endif
