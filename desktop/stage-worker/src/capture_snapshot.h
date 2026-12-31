#pragma once
#if defined(_WIN32)
#include "host_video_encoder.h"
#include "frame_reuse.h"
#include "performance_features.h"

namespace vibe::host_daemon {
  inline bool create_snapshot(ID3D11Device *device, D3D11_TEXTURE2D_DESC desc, ID3D11Texture2D **out,
                              bool allow_combined = true) {
    desc.Usage = D3D11_USAGE_DEFAULT;
    desc.BindFlags = D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET;
    desc.MiscFlags = desc.CPUAccessFlags = 0;
    UINT flags = 0;
    if (allow_combined && desc.Format == DXGI_FORMAT_B8G8R8A8_UNORM &&
        SUCCEEDED(device->CheckFormatSupport(desc.Format, &flags)) &&
        (flags & D3D11_FORMAT_SUPPORT_TYPED_UNORDERED_ACCESS_VIEW)) {
      desc.BindFlags |= D3D11_BIND_UNORDERED_ACCESS;
      if (SUCCEEDED(device->CreateTexture2D(&desc, nullptr, out))) return true;
      desc.BindFlags &= ~D3D11_BIND_UNORDERED_ACCESS;
    }
    return SUCCEEDED(device->CreateTexture2D(&desc, nullptr, out));
  }

  inline void update_snapshot(ID3D11Device *device, ID3D11DeviceContext *ctx, ID3D11Texture2D *texture,
                              ID3D11Texture2D *cache, CapturedDesktopFrame &out_frame,
                              uint32_t dupl_w, uint32_t dupl_h, bool keep_fp16, bool have_snapshot,
                              DesktopState desktop, const StreamCaptureOptions &previous, FrameReuse &reuse,
                              HostVideoEncoder *encoder) {
    const auto &r = out_frame.changed_bounds;
    const uint64_t full = uint64_t(dupl_w) * dupl_h;
    const bool use_reuse = have_snapshot && desktop == DesktopState::Ordinary &&
                           (previous.experiments & video::experiment::frame_reuse);
    if (use_reuse) {
      reuse.before_write(device, ctx, cache, r, dupl_w, dupl_h,
                         previous.may_coalesce);
      out_frame.experiments_used |= video::experiment::frame_reuse;
    }
    const auto copy = [&](DesktopRect box) {
      const D3D11_BOX region {box.left, box.top, 0, box.right, box.bottom, 1};
      ctx->CopySubresourceRegion(cache, 0, box.left, box.top, 0, texture, 0, &region);
    };
    auto &parts = out_frame.regions;
    const bool bounded = have_snapshot && !r.empty() && r.right <= dupl_w && r.bottom <= dupl_h;
    if (!bounded || !parts.complete || !parts.count || !r.contains(parts.bounds())) {
      parts.clear();
      if (bounded) parts.add(r);
    }
    const bool partial = bounded && r.area() < full/2;
    const auto original_pixels = partial ? r.area() : full;
    // The producer texture stays valid through the GPU submission only.
    // Keep a complete BGRA image for idle, retry, patch and reference work.
    const bool together = encoder && use_reuse && previous.sustained_motion && !keep_fp16 &&
        bounded && r.area() == full && !out_frame.moves.count &&
        (previous.experiments & video::experiment::fused_color) && out_frame.damage_time.conservative;
    out_frame.prepared_input = together ? encoder->prepare_snapshot(texture, cache) : 0;
    if (out_frame.prepared_input) {
      // Submit the joint NV12 / snapshot dispatch before any remaining
      // host work and before releasing the borrowed frame. Do not wait
      // on a fence, and keep small updates and idle frames batched.
      ctx->Flush();
      out_frame.avoided_copy_bytes = full * 4;
    } else if (use_reuse && bounded && parts.count && parts.area() < original_pixels &&
        (parts.area() < full/2 || parts.count == 1)) {
      for (uint32_t i = 0; i < parts.count; ++i) copy(parts.rects[i]);
      out_frame.avoided_copy_bytes = (keep_fp16 ? 8u : 4u) * (original_pixels - parts.area());
    } else if (partial) {
      copy(r);
    } else {
      ctx->CopyResource(cache, texture);
    }
  }
}  // namespace vibe::host_daemon
#endif
