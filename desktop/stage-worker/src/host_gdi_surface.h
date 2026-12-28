#pragma once
#include "host_cursor_bitmap.h"

#if defined(_WIN32)
  #include <windows.h>
  #include <cstdint>

namespace vibe::host_daemon {
  // Reuse a top-down CPU-visible bitmap. BitBlt writes the encoder input
  // directly, avoiding a per-frame DC, bitmap allocation and GetDIBits copy.
  class GdiSurface {
    HDC dc_ = nullptr;
    HBITMAP bitmap_ = nullptr;
    HGDIOBJ old_ = nullptr;
    void *bits_ = nullptr;
    int w_ = 0, h_ = 0;

    void clear() noexcept {
      if (old_) {
        SelectObject(dc_, old_);
      }
      if (bitmap_) {
        DeleteObject(bitmap_);
      }
      if (dc_) {
        DeleteDC(dc_);
      }
      dc_ = nullptr;
      bitmap_ = nullptr;
      old_ = nullptr;
      bits_ = nullptr;
    }

    bool prepare(HDC src, int w, int h) {
      if (old_ && w == w_ && h == h_) {
        return true;
      }
      clear();
      BITMAPINFO bmi {};
      bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
      bmi.bmiHeader.biWidth = w;
      bmi.bmiHeader.biHeight = -h;
      bmi.bmiHeader.biPlanes = 1;
      bmi.bmiHeader.biBitCount = 32;
      bmi.bmiHeader.biCompression = BI_RGB;
      dc_ = CreateCompatibleDC(src);
      bitmap_ = CreateDIBSection(src, &bmi, DIB_RGB_COLORS, &bits_, nullptr, 0);
      if (!dc_ || !bitmap_ || !bits_) {
        return false;
      }
      old_ = SelectObject(dc_, bitmap_);
      w_ = w;
      h_ = h;
      return old_ != nullptr;
    }

  public:
    GdiSurface() = default;
    GdiSurface(const GdiSurface &) = delete;
    GdiSurface &operator=(const GdiSurface &) = delete;

    ~GdiSurface() {
      clear();
    }

    const uint8_t *capture(int x, int y, int w, int h, bool cursor = false) {
      auto *src = GetDC(nullptr);
      if (!src) {
        return nullptr;
      }
      const bool copied = prepare(src, w, h) && BitBlt(dc_, 0, 0, w, h, src, x, y, SRCCOPY | CAPTUREBLT);
      ReleaseDC(nullptr, src);
      if (!copied) {
        return nullptr;
      }
      CURSORINFO ci {};
      ci.cbSize = sizeof(ci);
      if (cursor && GetCursorInfo(&ci) && ci.flags == CURSOR_SHOWING && ci.hCursor &&
          ci.ptScreenPos.x >= x && ci.ptScreenPos.x < x + w && ci.ptScreenPos.y >= y && ci.ptScreenPos.y < y + h) {
        ICONINFO info {};
        if (GetIconInfo(ci.hCursor, &info)) {
          BITMAP details {};
          GetObjectW(info.hbmColor ? info.hbmColor : info.hbmMask, sizeof(details), &details);
          int src_w = std::max(1, int(details.bmWidth));
          int src_h = std::max(1, int(details.bmHeight) / (info.hbmColor ? 1 : 2));
          const int dst_w = cursor_extent(src_w, cursor_dpi(ci.ptScreenPos));
          const int dst_h = MulDiv(src_h, dst_w, src_w);
          DrawIconEx(dc_, ci.ptScreenPos.x - x - MulDiv(int(info.xHotspot), dst_w, src_w), ci.ptScreenPos.y - y - MulDiv(int(info.yHotspot), dst_h, src_h), ci.hCursor, dst_w, dst_h, 0, nullptr, DI_NORMAL);
          if (info.hbmColor) {
            DeleteObject(info.hbmColor);
          }
          if (info.hbmMask) {
            DeleteObject(info.hbmMask);
          }
        }
      }
      return GdiFlush() ? static_cast<const uint8_t *>(bits_) : nullptr;
    }
  };
}  // namespace vibe::host_daemon
#endif
