#include "d3d11_damage.h"
#include "desktop_cadence.h"

#if defined(_WIN32)
#include <d3dcompiler.h>
#include <algorithm>

namespace vibe::host_daemon {
  namespace {
    // Each group checks 32x32 pixels, preserving the 8x8 damage grid.
    // A lane reads four RGB values down a column, so neighbouring lanes
    // read adjacent texels. One shared bit describes each affected tile.
    constexpr char parallel_source[] = R"(
      cbuffer Region : register(b0) { uint2 origin; uint2 endPixel; uint2 refOrigin; uint2 grid; };
      Texture2D<float4> a : register(t0);
      Texture2D<float4> b : register(t1);
      RWBuffer<uint> total : register(u0);
      groupshared uint mask;
      [numthreads(32, 8, 1)]
      void main(uint3 tid : SV_DispatchThreadID, uint3 group : SV_GroupID,
                uint idx : SV_GroupIndex) {
        if (idx == 0) mask = 0;
        GroupMemoryBarrierWithGroupSync();

        uint2 p = origin + tid.xy * uint2(1, 4);
        uint different = 0;
        [unroll] for (uint j = 0; j < 4; ++j) {
          uint2 q = p + uint2(0, j);
          bool changed = any(a.Load(int3(q, 0)).rgb != b.Load(int3(q - refOrigin, 0)).rgb);
          different |= (all(q < endPixel) && changed) ? 1u : 0u;
        }
        // Each 8x8 tile spans eight adjacent lanes in two thread rows.
        uint tile = (idx & 31) / 8 + 4 * (idx / 64);
        if (different) InterlockedOr(mask, 1u << tile);
        GroupMemoryBarrierWithGroupSync();

        if (idx == 0 && mask) {
          // OR the four rows to identify changed columns. Set bits in
          // the original row-major mask give the top and bottom directly.
          uint cols = mask | (mask >> 8);
          cols = (cols | (cols >> 4)) & 15u;
          uint2 base = group.xy * 4;
          InterlockedAdd(total[0], countbits(mask));
          InterlockedMax(total[1], 65535u - (base.x + firstbitlow(cols)));
          InterlockedMax(total[2], 65535u - (base.y + firstbitlow(mask) / 4));
          InterlockedMax(total[3], base.x + firstbithigh(cols) + 1);
          InterlockedMax(total[4], base.y + firstbithigh(mask) / 4 + 1);
          if (grid.x) {
            uint2 cell = min(base / max(grid,1u), 3u);
            uint outAt = 5 + (cell.x + 4*cell.y)*4;
            InterlockedMax(total[outAt], 65535u - (base.x + firstbitlow(cols)));
            InterlockedMax(total[outAt+1], 65535u - (base.y + firstbitlow(mask)/4));
            InterlockedMax(total[outAt+2], base.x + firstbithigh(cols) + 1);
            InterlockedMax(total[outAt+3], base.y + firstbithigh(mask)/4 + 1);
          }
        }
      }
    )";

    // One thread per 8x8 tile. Ignore compositor alpha, compare every visible
    // RGB value (including one-pixel text/caret changes). Limit work to
    // the declared dirty rectangle. Read back the tile count and bounds.
    constexpr char source[] = R"(
      cbuffer Region : register(b0) { uint2 origin; uint2 endPixel; uint2 refOrigin; uint2 grid; };
      Texture2D<float4> a : register(t0);
      Texture2D<float4> b : register(t1);
      RWBuffer<uint> total : register(u0);
      groupshared uint count, l, t, r, d;
      [numthreads(8,8,1)]
      void main(uint3 tid : SV_DispatchThreadID, uint idx : SV_GroupIndex) {
        if (idx == 0) count = l = t = r = d = 0;
        GroupMemoryBarrierWithGroupSync();
        uint changed = 0;
        uint2 first = origin + tid.xy * 8;
        [loop] for (uint i=0; i<64 && changed==0 && all(first < endPixel); i++) {
          int3 p = int3(min(first + uint2(i & 7, i >> 3), endPixel - 1), 0);
          changed = any(a.Load(p).rgb != b.Load(p - int3(refOrigin, 0)).rgb) ? 1 : 0;
        }
        if (changed) {
          InterlockedAdd(count, 1);
          InterlockedMax(l, 65535 - tid.x);
          InterlockedMax(t, 65535 - tid.y);
          InterlockedMax(r, tid.x + 1);
          InterlockedMax(d, tid.y + 1);
        }
        GroupMemoryBarrierWithGroupSync();
        if (idx == 0 && count) {
          InterlockedAdd(total[0], count);
          InterlockedMax(total[1], l);
          InterlockedMax(total[2], t);
          InterlockedMax(total[3], r);
          InterlockedMax(total[4], d);
          if (grid.x) {
            uint2 cell = min(tid.xy / max(grid,1u), 3u);
            uint outAt = 5 + (cell.x + 4*cell.y)*4;
            InterlockedMax(total[outAt], l);
            InterlockedMax(total[outAt+1], t);
            InterlockedMax(total[outAt+2], r);
            InterlockedMax(total[outAt+3], d);
          }
        }
      }
    )";
  }

  bool D3D11Damage::init(ID3D11Device *device, ID3D11Texture2D *last) {
    const auto compile = [&](const auto &program) {
      ComPtr<ID3DBlob> bytecode;
      return SUCCEEDED(D3DCompile(program, sizeof(program) - 1, nullptr, nullptr, nullptr, "main", "cs_5_0",
                                  D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &bytecode, nullptr)) &&
             SUCCEEDED(device->CreateComputeShader(bytecode->GetBufferPointer(), bytecode->GetBufferSize(),
                                                   nullptr, shader_.ReleaseAndGetAddressOf()));
    };
    if (parallel_) parallel_ = compile(parallel_source);
    if ((!parallel_ && !compile(source)) ||
        FAILED(device->CreateShaderResourceView(last, nullptr, &previous_))) return false;
    D3D11_BUFFER_DESC desc {};
    desc.Usage = D3D11_USAGE_DEFAULT;
    desc.ByteWidth = 8 * sizeof(uint32_t);
    desc.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
    if (FAILED(device->CreateBuffer(&desc, nullptr, &region_))) return false;
    desc.ByteWidth = (support_regions_ ? 5 + 16*4 : 5) * sizeof(uint32_t);
    desc.BindFlags = D3D11_BIND_UNORDERED_ACCESS;
    D3D11_UNORDERED_ACCESS_VIEW_DESC view {};
    view.Format = DXGI_FORMAT_R32_UINT;
    view.ViewDimension = D3D11_UAV_DIMENSION_BUFFER;
    view.Buffer.NumElements = desc.ByteWidth / sizeof(uint32_t);
    if (FAILED(device->CreateBuffer(&desc, nullptr, &counter_)) ||
        FAILED(device->CreateUnorderedAccessView(counter_.Get(), &view, &uav_))) return false;
    desc.Usage = D3D11_USAGE_STAGING;
    desc.BindFlags = 0;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    return SUCCEEDED(device->CreateBuffer(&desc, nullptr, &staging_));
  }

  uint32_t D3D11Damage::classify(ID3D11Device *device, ID3D11DeviceContext *ctx,
                                 ID3D11Texture2D *now, ID3D11Texture2D *last,
                                 uint32_t metadata_permille, DesktopRect *bounds,
                                 bool parallel, ID3D11ShaderResourceView *saved, uint32_t ref_x, uint32_t ref_y,
                                 DirtyRegions *regions, bool check_repaints, DesktopMoves *find_scroll) {
    if (!metadata_permille || disabled_ || !last) return metadata_permille;
    const auto stamp = std::chrono::steady_clock::now();
    if (!shader_) {
      parallel_ = parallel;
      support_regions_ = regions != nullptr;
    }
    if (check_repaints || saved || metadata_permille < video::motion_threshold_permille ||
        stamp - last_motion_ > std::chrono::milliseconds(100)) {
      motion_skip_ = 0;
    } else if (motion_skip_) {
      --motion_skip_;
      last_motion_ = stamp;
      return metadata_permille;
    }
    D3D11_TEXTURE2D_DESC desc {};
    now->GetDesc(&desc);
    ComPtr<ID3D11ShaderResourceView> current;
    if (!(desc.BindFlags & D3D11_BIND_SHADER_RESOURCE) ||
        (!shader_ && !init(device, last)) ||
        FAILED(device->CreateShaderResourceView(now, nullptr, &current))) {
      disabled_ = true;
      return metadata_permille;
    }

    DesktopRect rect {0, 0, desc.Width, desc.Height};
    if (bounds && !bounds->empty() && bounds->right <= desc.Width && bounds->bottom <= desc.Height) {
      rect = *bounds;
    }
    const bool split = regions && support_regions_ && !saved && rect.area() > 16'384;
    if (last_split_ != split || last_x_ != ref_x || last_y_ != ref_y || last_region_.left != rect.left || last_region_.top != rect.top ||
        last_region_.right != rect.right || last_region_.bottom != rect.bottom) {
      // 4x4 spatial bins separate far-apart invalidations without mapping a
      // per-pixel bitmap. Only 276 bytes are read for a multi-region update.
      const UINT region[8] {rect.left, rect.top, rect.right, rect.bottom, ref_x, ref_y,
        split ? (rect.width()+31U)/32U : 0U, split ? (rect.height()+31U)/32U : 0U};
      last_split_ = split;
      last_x_ = ref_x;
      last_y_ = ref_y;
      ctx->UpdateSubresource(region_.Get(), 0, nullptr, region, 0, 0);
      last_region_ = rect;
    }
    constexpr UINT zero[4] {};
    ctx->ClearUnorderedAccessViewUint(uav_.Get(), zero);
    ID3D11ShaderResourceView *inputs[] = {current.Get(), saved ? saved : previous_.Get()};
    ctx->CSSetShader(shader_.Get(), nullptr, 0);
    ctx->CSSetConstantBuffers(0, 1, region_.GetAddressOf());
    ctx->CSSetShaderResources(0, 2, inputs);
    ctx->CSSetUnorderedAccessViews(0, 1, uav_.GetAddressOf(), nullptr);
    const UINT side = parallel_ ? 32u : 64u;
    ctx->Dispatch((rect.width() + side - 1) / side, (rect.height() + side - 1) / side, 1);
    ID3D11Buffer *empty_buffer = nullptr;
    ctx->CSSetConstantBuffers(0, 1, &empty_buffer);
    ID3D11ShaderResourceView *empty[2] {};
    ID3D11UnorderedAccessView *none = nullptr;
    ctx->CSSetShaderResources(0, 2, empty);
    ctx->CSSetUnorderedAccessViews(0, 1, &none, nullptr);
    ctx->CSSetShader(nullptr, nullptr, 0);
    ctx->CopyResource(staging_.Get(), counter_.Get());
    D3D11_MAPPED_SUBRESOURCE result {};
    if (FAILED(ctx->Map(staging_.Get(), 0, D3D11_MAP_READ, 0, &result))) {
      disabled_ = true;
      return metadata_permille;
    }
    const auto *values = static_cast<const uint32_t *>(result.pData);
    const uint32_t changed = values[0];
    if (bounds) {
      *bounds = changed ? DesktopRect {
        rect.left + (65535U - values[1]) * 8U, rect.top + (65535U - values[2]) * 8U,
        std::min(rect.left + values[3] * 8U, rect.right), std::min(rect.top + values[4] * 8U, rect.bottom)
      } : DesktopRect {};
    }
    if (split && changed) {
      DirtyRegions refined;
      for (unsigned i = 0; i < 16; ++i) {
        const auto v = values + 5 + 4*i;
        if (!v[2] || !v[3]) continue;
        refined.add({rect.left + (65535U-v[0])*8U, rect.top + (65535U-v[1])*8U,
          std::min(rect.left+v[2]*8U,rect.right), std::min(rect.top+v[3]*8U,rect.bottom)});
      }
      if (refined.complete && refined.count && (!bounds || refined.bounds() == *bounds) &&
          (!regions->complete || !regions->count || refined.area() < regions->area())) *regions = refined;
    }
    ctx->Unmap(staging_.Get(), 0);
    const uint32_t tiles = ((desc.Width + 7U) / 8U) * ((desc.Height + 7U) / 8U);
    const uint32_t coverage = static_cast<uint32_t>((uint64_t(changed) * 1000 + tiles - 1) / tiles);
    // Reuse the two live SRVs before the previous snapshot is overwritten.
    // DXGI-provided moves take precedence, and no sampled result is sufficient.
    const bool verified = find_scroll && bounds && changed && !saved && rect.contains(*bounds) &&
      scroll_.find(device, ctx, current.Get(), previous_.Get(), *bounds, *find_scroll);
    // Exact duplicate suppression opts out of sampling. Otherwise leave
    // sustained motion free of readbacks on 15 of 16 frames.
    if (!saved && !check_repaints && !verified && coverage >= video::motion_threshold_permille) {
      motion_skip_ = 15;
      last_motion_ = stamp;
    }
    return coverage;
  }

}  // namespace vibe::host_daemon
#endif
