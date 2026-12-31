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
#include <cwchar>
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
      bool system_resource = false;
    };

    inline bool read_cursor_pixels(HCURSOR cursor, CursorRaster &raster, int reference_size = 0) {
      ICONINFOEXW icon {};
      icon.cbSize = sizeof(icon);
      if (!GetIconInfoExW(cursor, &icon)) return false;
      const auto *module = std::wcsrchr(icon.szModName, L'\\');
      const auto *name = module ? module + 1 : icon.szModName;
      raster.system_resource = _wcsicmp(name,L"user32.dll") == 0 || _wcsicmp(name,L"user32") == 0;
      BITMAP dims {};
      const bool color = icon.hbmColor != nullptr;
      GetObjectW(color ? icon.hbmColor : icon.hbmMask, sizeof(dims), &dims);
      if (icon.hbmColor) DeleteObject(icon.hbmColor);
      if (icon.hbmMask) DeleteObject(icon.hbmMask);
      // Only reference matching may reproduce a DPI-stretched DrawIconEx.
      // Always read live and custom artwork at its original resolution.
      const int w = reference_size ? reference_size : dims.bmWidth;
      const int h = reference_size ? reference_size : (color ? dims.bmHeight : dims.bmHeight / 2);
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
          const int a_b = 255 + bgra[i] - bgra[i + size];
          const int a_g = 255 + bgra[i + 1] - bgra[i + 1 + size];
          const int a_r = 255 + bgra[i + 2] - bgra[i + 2 + size];
          const int alpha = std::clamp(std::max({a_b, a_g, a_r}), 0, 255);
          for (int c = 0; c < 3; ++c) {
            rgba[i + c] = static_cast<uint8_t>(alpha ? std::min(255, (bgra[i + 2 - c] * 255 + alpha/2) / alpha) : 0);
          }
          rgba[i+3] = static_cast<uint8_t>(alpha);
          opaque += alpha > 20;
          inverted |= (bgra[i] > bgra[i + size] + 96) ||
                      (bgra[i + 1] > bgra[i + 1 + size] + 96) ||
                      (bgra[i + 2] > bgra[i + 2 + size] + 96);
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

    inline HCURSOR open_system_cursor(const wchar_t *name, int size) {
      wchar_t directory[MAX_PATH] {};
      const UINT n = GetSystemWindowsDirectoryW(directory, MAX_PATH);
      if (!n || n >= MAX_PATH) return nullptr;
      const auto file = std::wstring(directory,n) + L"\\Cursors\\" + name;
      return static_cast<HCURSOR>(LoadImageW(nullptr,file.c_str(),
          IMAGE_CURSOR,size,size,LR_LOADFROMFILE));
    }

    inline bool load_system_cursor_at(const wchar_t *name, int size, CursorRaster &raster) {
      const auto icon = open_system_cursor(name,size);
      if (!icon) return false;
      const bool ok = read_cursor_pixels(icon,raster);
      DestroyCursor(icon);
      return ok && raster.w == size && raster.h == size;
    }

    // Match the pixels and hotspot, not just the handle. Shared Windows
    // handles can represent user themes and accessibility cursors.
    struct SystemCursor {
      CursorRaster reference, large, stretched, copied;
      int checked_width = 0;
      int copy_source = 0;
      bool valid = false;
      // In a long-lived service, ICONINFO can report the old desktop size
      // while DrawIconEx draws the 32px frame into it. A private CopyImage
      // handle has yet another raster. Never send either upscaled reference.
      bool matches_variant(const CursorRaster &live, const wchar_t *name) {
        if (live.w > 32 && stretched.w == 0) {
          stretched.w = -1;
          if (auto base = open_system_cursor(name,32)) {
            read_cursor_pixels(base,stretched,live.w);
            DestroyCursor(base);
          }
        }
        if (stretched.w == live.w && stretched.rgba == live.rgba) {
          const auto at = [&](int x, int y) { return live.hot_x == x && live.hot_y == y; };
          return at(reference.hot_x,reference.hot_y) ||
                 at(MulDiv(stretched.hot_x,live.w,32),MulDiv(stretched.hot_y,live.h,32)) ||
                 at(stretched.hot_x * live.w / 32,stretched.hot_y * live.h / 32);
        }
        const int src = GetSystemMetrics(SM_CXCURSOR);
        if (src == live.w || src < 1 || src > cursor::max_side) return false;
        if (copy_source != src) {
          copy_source = src;
          copied.w = 0;
          if (auto base = open_system_cursor(name,src)) {
            if (auto copy = static_cast<HCURSOR>(CopyImage(base,IMAGE_CURSOR,live.w,live.h,0))) {
              read_cursor_pixels(copy,copied);
              DestroyCursor(copy);
            }
            DestroyCursor(base);
          }
        }
        return copied.w == live.w && copied.hot_x == live.hot_x && copied.hot_y == live.hot_y &&
               copied.rgba == live.rgba;
      }

      bool matches(const CursorRaster &live, const wchar_t *name) {
        if (live.w != live.h || live.w <= 0 || live.w > cursor::max_side || !name) return false;
        if (live.w != checked_width) {
          checked_width = live.w;
          copy_source = stretched.w = 0;
          valid = load_system_cursor_at(name,live.w,reference);
        }
        if (!valid) return false;
        if (reference.rgba == live.rgba)
          return live.hot_x == reference.hot_x && live.hot_y == reference.hot_y;
        return matches_variant(live,name);
      }

      const CursorRaster &source(const CursorRaster &live, const wchar_t *name) {
        // Available sizes vary by Windows theme. Prefer downsampling for bitmap capture.
        if (live.w >= 128 || !name) return live;
        if (large.w == 0 && !load_system_cursor_at(name,128,large)) large.w = -1;
        return large.w == 128 ? large : live;
      }
    };

    inline int stock_resize_kind(const CursorRaster &live) {
      if (live.hot_x <= 0 || live.hot_y <= 0 || live.w != live.h) return 0;
      thread_local SystemCursor cache[4];
      if (cache[0].matches(live,L"aero_ew.cur")) return 5;
      if (cache[1].matches(live,L"aero_ns.cur")) return 6;
      if (cache[2].matches(live,L"aero_nwse.cur")) return 7;
      if (cache[3].matches(live,L"aero_nesw.cur")) return 8;
      return 0;
    }

    enum class CursorTarget { Bitmap, Overlay };
    struct StockCursor {
      unsigned win_id;
      int vector_kind;
      const wchar_t *file;
      HCURSOR shared;
      SystemCursor pixels;
      StockCursor(unsigned id, int kind, const wchar_t *name):
        win_id(id), vector_kind(kind), file(name), shared(LoadCursorW(nullptr,MAKEINTRESOURCEW(id))) {}
    };

    inline StockCursor *stock_cursor(HCURSOR handle, const CursorRaster &live) {
      // Only verified stock images can use the controller's native-size glyphs.
      // Bitmap capture and custom/accessibility themes retain their original artwork.
      thread_local StockCursor stock[] = {
        {32512,1,L"aero_arrow.cur"}, {32513,2,nullptr}, {32649,3,L"aero_link.cur"},
        {32515,4,nullptr}, {32514,9,L"aero_busy.ani"}, {32646,0,L"aero_move.cur"},
        {32648,0,L"aero_unavail.cur"}, {32650,0,L"aero_working.ani"}, {32651,0,L"aero_helpsel.cur"},
        {32516,0,L"aero_up.cur"}, {32671,0,L"aero_pin.cur"}, {32672,0,L"aero_person.cur"}
      };
      for (auto &s : stock) {
        if (s.shared != handle) continue;
        if (s.file ? s.pixels.matches(live,s.file) : live.system_resource) return &s;
        return nullptr;
      }
      // Some applications copy stock images into private handles.
      for (auto &s : stock)
        if (s.vector_kind && s.file && s.pixels.matches(live,s.file)) return &s;
      return nullptr;
    }

    inline bool encode_cursor_pixels(HCURSOR handle, CursorRaster &live, std::array<int32_t,11> &out,
                                     std::vector<uint8_t> &rgba, unsigned dpi, CursorTarget target) {
      const int axis = stock_resize_kind(live);
      auto *stock = axis ? nullptr : stock_cursor(handle,live);
      const int kind = stock ? stock->vector_kind : axis;
      const bool move = stock && stock->win_id == 32646;
      const bool bar = stock && (stock->win_id == 32513 || stock->win_id == 32515);
      const bool stock_size = axis || move || bar || (kind && target == CursorTarget::Overlay);
      const int w = stock_size && dpi ? MulDiv(32,dpi,96) : cursor_extent(live.w,dpi);
      const int h = std::max(1,MulDiv(live.h,w,live.w));
      if (w < 1 || w > cursor::max_side || h > cursor::max_side) return false;
      out[1] = 11;
      if (kind && target == CursorTarget::Overlay) {
        rgba.clear();
        out[1] = kind;
        out[3] = kind == 1 ? 0 : kind == 3 ? w/4 : w/2;
        out[4] = kind == 1 || kind == 3 ? 0 : w/2;
        out[5] = out[6] = w;
        out[7] = (w << 8) | kind;
        out[8] = 0;
        return true;
      }
      int hot_src_x = live.hot_x, hot_src_y = live.hot_y, hot_src_w = live.w, hot_src_h = live.h;
      if (axis || move) {
        cursor::draw_resize_rgba(move ? cursor::move_all : axis, w, rgba);
      } else if (bar) {
        cursor::draw_bar_cursor_rgba(stock->win_id == 32513, w, rgba);
      } else {
        const auto &source = stock ? stock->pixels.source(live,stock->file) : live;
        hot_src_x = source.hot_x; hot_src_y = source.hot_y;
        hot_src_w = source.w; hot_src_h = source.h;
        if (&source == &live && live.w == w && live.h == h) {
          rgba.swap(live.rgba);
        } else if (!cursor::resize(source.rgba,source.w,source.h,w,h,rgba)) {
          return false;
        }
      }
      uint64_t hash = 14695981039346656037ULL;
      for (const auto b : rgba) hash = (hash ^ b) * 1099511628211ULL;
      hash ^= uint64_t(w) << 48 | uint64_t(h) << 32;
      out[3] = (axis || move || bar) ? w/2 : std::clamp(MulDiv(hot_src_x,w,hot_src_w),0,w-1);
      out[4] = (axis || move || bar) ? h/2 : std::clamp(MulDiv(hot_src_y,h,hot_src_h),0,h-1);
      out[5] = w;
      out[6] = h;
      out[7] = static_cast<int32_t>(hash);
      out[8] = static_cast<int32_t>(hash >> 32);
      return true;
    }

    inline bool custom_cursor(HCURSOR handle, std::array<int32_t,11> &out, std::vector<uint8_t> &rgba,
                              unsigned dpi = 0, CursorTarget target = CursorTarget::Bitmap) {
      thread_local CursorRaster live;
      return read_cursor_pixels(handle,live) && encode_cursor_pixels(handle,live,out,rgba,dpi,target);
    }
}
#endif
