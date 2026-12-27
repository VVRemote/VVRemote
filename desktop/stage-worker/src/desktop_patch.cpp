#include "desktop_patch.h"

#include "d3d11_sdr.h"
#include "performance_features.h"

#include <cstring>
#if defined(_WIN32)
  #include <d3d11.h>
  #include <wrl/client.h>
#endif

namespace vibe::host_daemon {
  namespace {
    void copy_rows(const uint8_t *src, size_t pitch, uint32_t width, uint32_t height, uint8_t *dst) {
      const size_t row = size_t(width) * 4;
      for (uint32_t y = 0; y < height; ++y) {
        std::memcpy(dst + y * row, src + y * pitch, row);
      }
      // Desktop duplication doesn't define alpha. Never transmit uninitialized
      // alpha or let the compositor blend a text update with the old image.
      for (size_t offset = 3; offset < row * height; offset += 4) {
        dst[offset] = 255;
      }
    }
  }  // namespace

  struct DesktopPatch::Readback {
#if defined(_WIN32)
    Microsoft::WRL::ComPtr<ID3D11Device> device;
    Microsoft::WRL::ComPtr<ID3D11DeviceContext> context;
    Microsoft::WRL::ComPtr<ID3D11Texture2D> staging;
    ScRgbToSdr sdr;
    uint32_t width = 0, height = 0;

    bool read(ID3D11Texture2D *tex, std::span<const DesktopRect> rects, uint8_t *dst, float white) {
      // Pack into one small staging texture, then synchronize only once.
      unsigned max_w = 0, rows = 0;
      for (const auto &r : rects) {
        max_w = std::max(max_w, r.width());
        rows += r.height();
      }
      const auto w = (max_w + 31) & ~31U, h = (rows + 15) & ~15U;
      if (!w || !h || h > 4096 || uint64_t(w) * h > 131'072) {
        return false;
      }
      Microsoft::WRL::ComPtr<ID3D11Device> owner;
      tex->GetDevice(&owner);
      if (!staging || owner.Get() != device.Get() || width < w || height < h) {
        if (owner.Get() != device.Get()) {
          sdr = {};
        }
        staging.Reset();
        device = owner;
        device->GetImmediateContext(context.ReleaseAndGetAddressOf());
        D3D11_TEXTURE2D_DESC desc {};
        desc.Width = width = w;
        desc.Height = height = h;
        desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
        desc.SampleDesc.Count = desc.ArraySize = desc.MipLevels = 1;
        desc.Usage = D3D11_USAGE_STAGING;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
        if (FAILED(device->CreateTexture2D(&desc, nullptr, &staging))) {
          return false;
        }
      }
      D3D11_TEXTURE2D_DESC input {};
      tex->GetDesc(&input);
      UINT y = 0;
      for (const auto &rect : rects) {
        auto *source = tex;
        if (input.Format == DXGI_FORMAT_R16G16B16A16_FLOAT) {
          source = sdr.convert(device.Get(), context.Get(), tex, white, rect, true);
          if (!source) {
            return false;
          }
        }
        const D3D11_BOX box {rect.left, rect.top, 0, rect.right, rect.bottom, 1};
        context->CopySubresourceRegion(staging.Get(), 0, 0, y, 0, source, 0, &box);
        y += rect.height();
      }
      D3D11_MAPPED_SUBRESOURCE map {};
      if (FAILED(context->Map(staging.Get(), 0, D3D11_MAP_READ, 0, &map))) {
        return false;
      }
      y = 0;
      for (const auto &rect : rects) {
        copy_rows(static_cast<const uint8_t *>(map.pData) + size_t(y) * map.RowPitch, map.RowPitch, rect.width(), rect.height(), dst);
        dst += rect.area() * 4;
        y += rect.height();
      }
      context->Unmap(staging.Get(), 0);
      return true;
    }
#endif
  };

  DesktopPatch::DesktopPatch() = default;
  DesktopPatch::~DesktopPatch() = default;

  void DesktopPatch::invalidate() noexcept {
    commit_base(0);
    readback_.reset();
  }

  void DesktopPatch::commit_base(uint32_t frame_id) noexcept {
    // Retain geometry, never a second image. A late refinement is sampled
    // from the stable desktop only while this video frame is still the base.
    detail_.clear();
    if (frame_id && parts_.complete && !moves_.count && parts_.area() <= video::max_patch_bytes / 4) {
      detail_ = parts_;
    }
    base_ = frame_id;
    oversized_ = false;
    changed_ = {};
    parts_.clear();
    moves_.clear();
  }

  void DesktopPatch::observe(const CapturedDesktopFrame &frame) noexcept {
    if (!base_ || !frame.changed_permille) {
      return;
    }
    detail_.clear();
    const DesktopRect whole {0, 0, frame.width, frame.height};
    if (!whole.contains(frame.changed_bounds)) {
      oversized_ = true;
      parts_.fail();
      moves_.fail();
      return;
    }
    changed_.include(frame.changed_bounds);
    oversized_ = oversized_ || !changed_.fits(frame.width, frame.height);
    const auto &pieces = frame.regions;
    const bool precise = pieces.complete && pieces.count && pieces.bounds() == frame.changed_bounds;
    if (moves_.pixels.complete && (frame.experiments & video::experiment::move_rect)) {
      if (frame.source_changed || frame.system_desktop) {
        moves_.fail();
      } else if (frame.moves.count) {
        if (!moves_.advance(frame.moves, whole)) {
          moves_.fail();
        }
      } else if (precise) {
        for (unsigned i = 0; i < pieces.count; ++i) {
          moves_.pixels.add(pieces.rects[i]);
        }
      } else {
        moves_.pixels.add(frame.changed_bounds);
      }
    }
    if (precise) {
      for (uint32_t i = 0; i < pieces.count; ++i) {
        parts_.add(pieces.rects[i]);
      }
    } else {
      parts_.add(frame.changed_bounds);
    }
  }

  bool DesktopPatch::multiple_possible(uint32_t options) const noexcept {
    return (options & video::experiment::multi_rect) && parts_.complete && parts_.count > 1 &&
           parts_.area() * 4 + video::patch_header_bytes * parts_.count <= video::max_patch_bytes;
  }

  bool DesktopPatch::move_possible(uint32_t options) const noexcept {
    if (!(options & video::experiment::move_rect) || !moves_.count || !moves_.pixels.complete) {
      return false;
    }
    const auto &edits = moves_.pixels;
    const bool split = (options & video::experiment::multi_rect) && edits.count > 1;
    const auto count = split ? edits.count : unsigned(edits.count > 0);
    const auto pixels = split ? edits.area() : edits.bounds().area();
    const auto bytes = pixels * 4 + count * video::patch_header_bytes + moves_.count * 16;
    const auto raw = multiple_possible(options) ? parts_.area() * 4 + parts_.count * video::patch_header_bytes :
                                                  changed_.area() * 4;
    return bytes <= video::max_move_bytes && bytes < raw;
  }

  bool DesktopPatch::eligible(uint32_t options) const noexcept {
    return base_ && ((!oversized_ && !changed_.empty()) || multiple_possible(options) || move_possible(options));
  }

  bool DesktopPatch::prepare(const CapturedDesktopFrame &frame, const StreamViewport &v, uint32_t options) {
    if (!eligible(options)) {
      return false;
    }
    if (move_possible(options) && !frame.system_desktop && !frame.source_changed) {
      const auto &edits = moves_.pixels;
      const auto all = edits.bounds();
      const std::span<const DesktopRect> regions = (options & video::experiment::multi_rect) ? std::span<const DesktopRect>(edits.rects.data(), edits.count) : std::span<const DesktopRect>(&all, edits.count ? 1u : 0u);
      if (prepare_parts(frame, v, regions, false, {moves_.items.data(), moves_.count})) {
        return true;
      }
      if (oversized_ && !multiple_possible(options)) {
        return false;
      }
    }
    if (multiple_possible(options) && (oversized_ ||
                                       parts_.area() * 4 + video::patch_header_bytes * parts_.count < changed_.area() * 4)) {
      return prepare_parts(frame, v, {parts_.rects.data(), parts_.count}, false);
    }
    return prepare_parts(frame, v, {&changed_, 1}, false);
  }

  bool DesktopPatch::prepare_detail(const CapturedDesktopFrame &frame, const StreamViewport &v, uint32_t options) {
    if (!(options & video::experiment::detail_refine) || !base_ || !detail_.count ||
        !changed_.empty() || frame.changed_permille || frame.source_changed || frame.system_desktop) {
      return false;
    }
    const auto all = detail_.bounds();
    const bool split = (options & video::experiment::multi_rect) && detail_.count > 1 &&
                       detail_.area() * 4 + detail_.count * video::patch_header_bytes < all.area() * 4 + video::patch_header_bytes;
    return split ? prepare_parts(frame, v, {detail_.rects.data(), detail_.count}, true) :
                   prepare_parts(frame, v, {&all, 1}, true);
  }

  bool DesktopPatch::prepare_parts(const CapturedDesktopFrame &frame, const StreamViewport &v, std::span<const DesktopRect> rects, bool detail, std::span<const DesktopMove> moves) {
    if (!base_ || (rects.empty() && moves.empty()) || rects.size() > video::max_patch_rects ||
        moves.size() > video::max_patch_moves ||
        !frame.width || !frame.height || v.width != int(frame.width) || v.height != int(frame.height) ||
        v.out_w <= 0 || v.out_h <= 0 || v.content_w <= 0 || v.content_h <= 0 ||
        v.left < 0 || v.top < 0 || v.content_w > v.out_w - v.left || v.content_h > v.out_h - v.top) {
      return false;
    }
    const auto norm = [](uint32_t pos, int size, int offset, int content, int canvas) {
      const auto divisor = int64_t(size) * canvas;
      return static_cast<uint16_t>(((int64_t(offset) * size + int64_t(pos) * content) * 65535 + divisor / 2) / divisor);
    };
    const bool compound = rects.size() != 1 || detail || !moves.empty();
    const size_t prefix = compound ? rects.size() * video::patch_header_bytes + 16 * moves.size() : 0;
    const size_t limit = moves.empty() ? video::max_patch_bytes : video::max_move_bytes;
    size_t bytes = prefix;
    for (const auto &r : rects) {
      if (!r.fits(frame.width, frame.height, uint32_t(limit / 4))) {
        return false;
      }
      bytes += size_t(r.area()) * 4;
    }
    if (bytes > limit) {
      return false;
    }
    pixels_.resize(bytes);
    size_t off = 0;
    for (const auto &r : rects) {
      const video::PatchRect rect {uint16_t(r.width()), uint16_t(r.height()), norm(r.left, v.width, v.left, v.content_w, v.out_w), norm(r.top, v.height, v.top, v.content_h, v.out_h), norm(r.right, v.width, v.left, v.content_w, v.out_w), norm(r.bottom, v.height, v.top, v.content_h, v.out_h)};
      if (rect[2] >= rect[4] || rect[3] >= rect[5]) {
        return false;
      }
      if (!compound) {
        geometry_ = rect;
      } else {
        for (const auto word : rect) {
          pixels_[off++] = uint8_t(word);
          pixels_[off++] = uint8_t(word >> 8);
        }
      }
    }
    for (const auto &m : moves) {
      const DesktopRect whole {0, 0, frame.width, frame.height};
      if (!whole.contains(m.from) || !whole.contains(m.to)) {
        return false;
      }
      for (const auto &r : {m.from, m.to}) {
        const std::array<uint16_t, 4> box {
          norm(r.left, v.width, v.left, v.content_w, v.out_w),
          norm(r.top, v.height, v.top, v.content_h, v.out_h),
          norm(r.right, v.width, v.left, v.content_w, v.out_w),
          norm(r.bottom, v.height, v.top, v.content_h, v.out_h)
        };
        if (box[0] >= box[2] || box[1] >= box[3]) {
          return false;
        }
        for (const auto word : box) {
          pixels_[off++] = uint8_t(word);
          pixels_[off++] = uint8_t(word >> 8);
        }
      }
    }
    if (compound) {
      geometry_ = {0, uint16_t(rects.size()), uint16_t(moves.size()), uint16_t(detail), uint16_t(bytes), uint16_t(bytes >> 16)};
    }
    if (rects.empty()) {
      return true;
    }
    auto *dst = pixels_.data() + prefix;
#if defined(_WIN32)
    if (frame.gpu_bgra) {
      if (!readback_) {
        readback_ = std::make_unique<Readback>();
      }
      return readback_->read(frame.gpu_bgra, rects, dst, frame.sdr_white);
    }
#endif
    if (frame.stride_bytes < uint64_t(frame.width) * 4 ||
        frame.pixels().size() < uint64_t(frame.stride_bytes) * frame.height) {
      return false;
    }
    for (const auto &r : rects) {
      const auto *src = frame.pixels().data() + size_t(r.top) * frame.stride_bytes + r.left * 4;
      copy_rows(src, frame.stride_bytes, r.width(), r.height(), dst);
      dst += r.area() * 4;
    }
    return true;
  }
}  // namespace vibe::host_daemon
