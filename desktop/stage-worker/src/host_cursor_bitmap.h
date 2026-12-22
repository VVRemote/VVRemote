#pragma once
#if defined(_WIN32)
#include "cursor_resample.h"
#include "resize_arrow.h"
#include <windows.h>
#include <algorithm>
#include <array>
#include <vector>
#include <cstdint>
#include <string>
namespace vibe::host_daemon {
    inline unsigned cursor_dpi(POINT pos) {
      using DpiQuery = HRESULT(WINAPI *)(HMONITOR, int, UINT *, UINT *);
      static auto query = []() -> DpiQuery {
        auto mod = LoadLibraryExW(L"shcore.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
        return mod ? reinterpret_cast<DpiQuery>(GetProcAddress(mod, "GetDpiForMonitor")) : nullptr;
      }();
      UINT x = 96, y = 96;
      HMONITOR m = MonitorFromPoint(pos, MONITOR_DEFAULTTONEAREST);
      if (query && m && SUCCEEDED(query(m, 0, &x, &y))) return std::clamp(x, 96u, 480u);
      return GetDpiForSystem();
    }

    inline int cursor_extent(int bitmap_width, unsigned dpi) {
      // LoadCursor's shared HCURSOR can still carry the primary monitor's
      // resource size after crossing displays. Avoid scaling a per-window
      // cursor twice and preserve larger accessibility pointers.
      if (!dpi || bitmap_width <= 0) return bitmap_width;
      const int baseline = MulDiv(32, GetDpiForSystem(), 96);
      const int target = MulDiv(32, dpi, 96);
      if (bitmap_width == target) return target;
      if (bitmap_width == baseline || bitmap_width == 32 || bitmap_width == GetSystemMetrics(SM_CXCURSOR))
        return target;
      return bitmap_width;
    }

    // Composite against black and white to recover straight alpha, including
    // monochrome masks. Only the cursor image is drawn, never desktop pixels.
    struct CursorRaster {
      int w = 0, h = 0;
      int hot_x = 0, hot_y = 0;
      std::vector<uint8_t> rgba;
    };

    inline bool read_cursor_pixels(HCURSOR cursor, CursorRaster &raster) {
      ICONINFO icon {};
      if (!GetIconInfo(cursor, &icon)) return false;
      BITMAP dims {};
      const bool color = icon.hbmColor != nullptr;
      GetObjectW(color ? icon.hbmColor : icon.hbmMask, sizeof(dims), &dims);
      if (icon.hbmColor) DeleteObject(icon.hbmColor);
      if (icon.hbmMask) DeleteObject(icon.hbmMask);
      // Let GDI handle the AND/XOR masks at native resolution. Asking
      // DrawIconEx to stretch first introduces repeated and missing pixels.
      const int w = dims.bmWidth, h = color ? dims.bmHeight : dims.bmHeight / 2;
      if (w < 1 || h < 1 || w > cursor::max_side || h > cursor::max_side) return false;
      auto &rgba = raster.rgba;
      BITMAPINFO bi {};
      bi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
      bi.bmiHeader.biWidth = w;
      bi.bmiHeader.biHeight = -h * 2;
      bi.bmiHeader.biPlanes = 1;
      bi.bmiHeader.biBitCount = 32;
      bi.bmiHeader.biCompression = BI_RGB;
      void *pixels = nullptr;
      HDC dc = CreateCompatibleDC(nullptr);
      if (!dc) return false;
      auto dib = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &pixels, nullptr, 0);
      if (!dib || !pixels) {
        if (dib) DeleteObject(dib);
        DeleteDC(dc);
        return false;
      }
      auto previous = SelectObject(dc, dib);
      PatBlt(dc, 0, 0, w, h, BLACKNESS);
      PatBlt(dc, 0, h, w, h, WHITENESS);
      bool ok = DrawIconEx(dc, 0, 0, cursor, w, h, 0, nullptr, DI_NORMAL)
        && DrawIconEx(dc, 0, h, cursor, w, h, 0, nullptr, DI_NORMAL);
      GdiFlush();
      if (ok) {
        auto *bgra = static_cast<const uint8_t *>(pixels);
        const int size = w * h * 4;
        rgba.resize(size);
        int opaque = 0;
        bool inverted = false;
        for (int i = 0; i < size; i += 4) {
          const int alpha = std::clamp(255 + bgra[i] - bgra[i + size], 0, 255);
          for (int c = 0; c < 3; ++c) {
            rgba[i + c] = static_cast<uint8_t>(alpha ? std::min(255, (bgra[i + 2 - c] * 255 + alpha/2) / alpha) : 0);
          }
          rgba[i+3] = static_cast<uint8_t>(alpha);
          opaque += alpha > 20;
          inverted |= bgra[i] > bgra[i + size] + 96;
        }
        if (!opaque) ok = false;
        // A monochrome XOR cursor (often a text caret) would otherwise be
        // pure white on a white editor. Add its opposite-colour edge.
        if (inverted) {
          auto original = rgba;
          for (int y=0; y<h; ++y) for (int x=0; x<w; ++x) {
            const int i=(y*w+x)*4;
            if (original[i+3] > 20) continue;
            if ((x && original[i-1]>20) || (x+1<w && original[i+7]>20) ||
                (y && original[i-w*4+3]>20) || (y+1<h && original[i+w*4+3]>20)) {
              rgba[i]=rgba[i+1]=rgba[i+2]=0;
              rgba[i+3]=245;
            }
          }
        }
        raster.w = w;
        raster.h = h;
        raster.hot_x = int(icon.xHotspot);
        raster.hot_y = int(icon.yHotspot);
      }
      SelectObject(dc, previous);
      DeleteObject(dib);
      DeleteDC(dc);
      return ok;
    }

    // The shared arrow can be a 32/64 px bitmap even on a high-DPI monitor.
    // Only select another resolution if the installed system asset exactly
    // matches the live pixels and hotspot. Never substitute a custom theme.
    inline bool load_system_cursor_at(const wchar_t *name, int size, CursorRaster &raster) {
      wchar_t directory[MAX_PATH] {};
      const UINT n = GetSystemWindowsDirectoryW(directory, MAX_PATH);
      if (!n || n >= MAX_PATH) return false;
      const auto file = std::wstring(directory,n) + L"\\Cursors\\" + name;
      const auto icon = static_cast<HCURSOR>(LoadImageW(nullptr,file.c_str(),
          IMAGE_CURSOR,size,size,LR_LOADFROMFILE));
      if (!icon) return false;
      const bool ok = read_cursor_pixels(icon,raster);
      DestroyCursor(icon);
      return ok && raster.w == size && raster.h == size;
    }

    struct SystemArrow {
      CursorRaster reference, large;
      int checked_width = 0;
      bool valid = false;
      bool matches(const CursorRaster &live) {
        if (live.w != checked_width) {
          checked_width = live.w;
          valid = load_system_cursor_at(L"aero_arrow.cur",live.w,reference)
               && load_system_cursor_at(L"aero_arrow.cur",128,large)
               && large.hot_x == 0 && large.hot_y == 0;
        }
        return valid && live.w == live.h && live.hot_x == reference.hot_x &&
               live.hot_y == reference.hot_y && live.hot_x == 0 && live.hot_y == 0 &&
               reference.rgba == live.rgba;
      }
    };

    // A shared IDC_SIZEWE / IDC_SIZENS handle can also hold a user theme.
    // Only replace a pixel-exact stock cursor, including its original hotspot.
    struct SystemResize {
      CursorRaster reference;
      int checked_width = 0;
      bool valid = false;
      bool matches(const CursorRaster &live, const wchar_t *name) {
        if (live.w != live.h || live.w <= 0) return false;
        if (live.w != checked_width) {
          checked_width = live.w;
          valid = load_system_cursor_at(name,live.w,reference);
        }
        return valid && live.hot_x == reference.hot_x && live.hot_y == reference.hot_y &&
               reference.rgba == live.rgba;
      }
    };

    inline int stock_resize_kind(const CursorRaster &live) {
      if (live.hot_x <= 0 || live.hot_y <= 0 || live.w != live.h) return 0;
      thread_local SystemResize cache[4];
      if (live.hot_x > live.hot_y && cache[0].matches(live,L"aero_ew.cur")) return 5;
      if (live.hot_y > live.hot_x && cache[1].matches(live,L"aero_ns.cur")) return 6;
      if (cache[2].matches(live,L"aero_nwse.cur")) return 7;
      if (cache[3].matches(live,L"aero_nesw.cur")) return 8;
      return 0;
    }

    enum class CursorTarget { Bitmap, Overlay };

    inline bool custom_cursor(HCURSOR handle, std::array<int32_t,11> &out, std::vector<uint8_t> &rgba,
                              unsigned dpi = 0, CursorTarget target = CursorTarget::Bitmap) {
      thread_local CursorRaster live;
      if (!read_cursor_pixels(handle,live)) return false;
      const int axis = stock_resize_kind(live);
      const int w = axis && dpi ? MulDiv(32,dpi,96) : cursor_extent(live.w,dpi);
      const int h = std::max(1,MulDiv(live.h,w,live.w));
      if (w < 1 || w > cursor::max_side || h > cursor::max_side) return false;
      out[1] = 11;
      if (axis && target == CursorTarget::Overlay) {
        // Carry only the kind and DPI extent. The viewer knows its final
        // output scale and can draw both tips directly on the pixel grid.
        rgba.clear();
        out[1] = axis;
        out[3] = out[4] = w / 2;
        out[5] = out[6] = w;
        out[7] = (w << 8) | axis;
        out[8] = 0;
        return true;
      }
      if (axis) {
        cursor::draw_resize_rgba(axis, w, rgba);
      } else if (live.w == w) {
        rgba.swap(live.rgba);
      } else {
        const auto *source = &live;
        if (w > live.w && live.w < 128 && handle == LoadCursorW(nullptr,MAKEINTRESOURCEW(32512))) {
          thread_local SystemArrow stock;
          if (stock.matches(live)) source = &stock.large;
        }
        if (!cursor::resize(source->rgba,source->w,source->h,w,h,rgba)) return false;
      }
      uint64_t hash = 14695981039346656037ULL;
      for (const auto b : rgba) hash = (hash ^ b) * 1099511628211ULL;
      hash ^= uint64_t(w) << 48 | uint64_t(h) << 32;
      out[3] = axis ? w/2 : std::clamp(MulDiv(live.hot_x,w,live.w),0,w-1);
      out[4] = axis ? h/2 : std::clamp(MulDiv(live.hot_y,h,live.h),0,h-1);
      out[5] = w;
      out[6] = h;
      out[7] = static_cast<int32_t>(hash);
      out[8] = static_cast<int32_t>(hash >> 32);
      return true;
    }
}
#endif
