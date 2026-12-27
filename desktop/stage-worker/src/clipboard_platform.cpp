#include "clipboard_platform.h"

#if defined(_WIN32)
  #include <windows.h>
  #include <objbase.h>
  #include <wincodec.h>
  #include "src/platform/windows/win32_clipboard_safe.h"
  #include <atomic>
  #include <cstring>
  #include <future>
  #include <thread>
  #include <utility>
#endif

namespace vibe::clipboard {
#if defined(_WIN32)
  namespace {
    struct ComScope {
      HRESULT hr = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
      ~ComScope() { if (hr == S_OK || hr == S_FALSE) CoUninitialize(); }
      bool ok() const noexcept { return SUCCEEDED(hr) || hr == RPC_E_CHANGED_MODE; }
    };

    template <typename T>
    struct ComPtr {
      T *ptr = nullptr;
      ~ComPtr() { if (ptr) ptr->Release(); }
      T **put() noexcept { return &ptr; }
      T *operator->() const noexcept { return ptr; }
      explicit operator bool() const noexcept { return ptr != nullptr; }
    };

    // Give EmptyClipboard a real owner. OpenClipboard(nullptr) followed by
    // EmptyClipboard can leave SetClipboardData without a valid owner.
    struct MessageWindow {
      HWND handle = CreateWindowExW(0, L"STATIC", L"", 0, 0, 0, 0, 0, HWND_MESSAGE,
                                    nullptr, GetModuleHandleW(nullptr), nullptr);
      ~MessageWindow() { if (handle) DestroyWindow(handle); }
    };

    struct ClipboardLock {
      bool valid = false;
      explicit ClipboardLock(HWND owner = nullptr) {
        if (platf::win32_clipboard::should_skip_clipboard_on_secure_desktop()) return;
        for (int i = 0; i < 5; ++i) {
          if (OpenClipboard(owner)) { valid = true; return; }
          if (i != 4) Sleep(6);
        }
      }
      ~ClipboardLock() { if (valid) CloseClipboard(); }
    };

    struct Block {
      HGLOBAL storage;
      explicit Block(SIZE_T bytes): storage(GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes)) {}
      ~Block() { if (storage) GlobalFree(storage); }
      bool publish(UINT format) {
        if (!storage || !format || !SetClipboardData(format, storage)) return false;
        storage = nullptr;
        return true;
      }
    };

    UINT origin_format() {
      static const UINT id = RegisterClipboardFormatW(L"VVRemote.ReceivedClipboard.v1");
      return id;
    }

    UINT legacy_origin_format() {
      static const UINT id = RegisterClipboardFormatW(L"VVRemote.ReceivedText.v1");
      return id;
    }

    UINT png_format() {
      static const UINT id = RegisterClipboardFormatW(L"PNG");
      return id;
    }

    bool copy_protected() {
      static const UINT exclude = RegisterClipboardFormatW(L"ExcludeClipboardContentFromMonitorProcessing");
      static const UINT history = RegisterClipboardFormatW(L"CanIncludeInClipboardHistory");
      static const UINT cloud = RegisterClipboardFormatW(L"CanUploadToCloudClipboard");
      if (IsClipboardFormatAvailable(exclude)) return true;
      for (const UINT id : {history, cloud}) {
        if (!IsClipboardFormatAvailable(id)) continue;
        const auto data = GetClipboardData(id);
        if (!data || GlobalSize(data) < sizeof(DWORD)) return true;
        const auto value = static_cast<const DWORD *>(GlobalLock(data));
        if (!value) return true;
        const bool excluded = *value == 0;
        GlobalUnlock(data);
        if (excluded) return true;
      }
      return false;
    }

    // Reject file-list copies (CF_HDROP) before touching the clipboard lock.
    bool has_sync_content() {
      if (IsClipboardFormatAvailable(CF_HDROP)) return false;
      return IsClipboardFormatAvailable(CF_UNICODETEXT) ||
             IsClipboardFormatAvailable(png_format()) ||
             IsClipboardFormatAvailable(CF_DIBV5) ||
             IsClipboardFormatAvailable(CF_DIB);
    }

    std::atomic<DWORD> last_remote_sequence {0};

    std::optional<std::vector<uint8_t>> copy_hglobal_bytes(HANDLE handle, std::size_t max_bytes) {
      if (!handle) return {};
      const auto bytes = GlobalSize(handle);
      if (bytes == 0 || bytes > max_bytes) return {};
      const auto *src = static_cast<const uint8_t *>(GlobalLock(handle));
      if (!src) return {};
      std::vector<uint8_t> out(src, src + bytes);
      GlobalUnlock(handle);
      return out;
    }

    std::optional<std::vector<uint8_t>> dib_to_png(const std::vector<uint8_t> &dib) {
      if (dib.size() < sizeof(BITMAPINFOHEADER)) return {};
      BITMAPINFOHEADER hdr {};
      std::memcpy(&hdr, dib.data(), sizeof(hdr));
      if (hdr.biSize < sizeof(BITMAPINFOHEADER) || hdr.biSize > dib.size()) return {};
      std::size_t palette_bytes = 0;
      if (hdr.biBitCount <= 8) {
        const std::size_t colors = hdr.biClrUsed ? hdr.biClrUsed : (std::size_t{1} << hdr.biBitCount);
        palette_bytes = colors * sizeof(RGBQUAD);
      } else if (hdr.biSize == sizeof(BITMAPINFOHEADER) && hdr.biCompression == BI_BITFIELDS) {
        palette_bytes = 3 * sizeof(DWORD);
      }
      const std::size_t pixel_offset = sizeof(BITMAPFILEHEADER) + hdr.biSize + palette_bytes;
      const std::size_t total_bmp = sizeof(BITMAPFILEHEADER) + dib.size();
      if (pixel_offset > total_bmp || total_bmp > 64u * 1024u * 1024u) return {};

      std::vector<uint8_t> bmp(total_bmp);
      BITMAPFILEHEADER bfh {};
      bfh.bfType = 0x4D42;
      bfh.bfSize = static_cast<DWORD>(total_bmp);
      bfh.bfOffBits = static_cast<DWORD>(pixel_offset);
      std::memcpy(bmp.data(), &bfh, sizeof(bfh));
      std::memcpy(bmp.data() + sizeof(bfh), dib.data(), dib.size());

      ComScope com;
      if (!com.ok()) return {};
      ComPtr<IWICImagingFactory> factory;
      if (FAILED(CoCreateInstance(CLSID_WICImagingFactory, nullptr, CLSCTX_INPROC_SERVER,
                                  IID_PPV_ARGS(factory.put())))) return {};
      ComPtr<IWICStream> in_stream;
      if (FAILED(factory->CreateStream(in_stream.put())) ||
          FAILED(in_stream->InitializeFromMemory(bmp.data(), static_cast<DWORD>(bmp.size())))) return {};
      ComPtr<IWICBitmapDecoder> decoder;
      if (FAILED(factory->CreateDecoderFromStream(in_stream.ptr, nullptr, WICDecodeMetadataCacheOnDemand,
                                                  decoder.put()))) return {};
      ComPtr<IWICBitmapFrameDecode> frame;
      if (FAILED(decoder->GetFrame(0, frame.put()))) return {};

      ComPtr<IStream> out_stream;
      if (FAILED(CreateStreamOnHGlobal(nullptr, TRUE, out_stream.put()))) return {};
      ComPtr<IWICBitmapEncoder> encoder;
      if (FAILED(factory->CreateEncoder(GUID_ContainerFormatPng, nullptr, encoder.put())) ||
          FAILED(encoder->Initialize(out_stream.ptr, WICBitmapEncoderNoCache))) return {};
      ComPtr<IWICBitmapFrameEncode> fenc;
      if (FAILED(encoder->CreateNewFrame(fenc.put(), nullptr)) ||
          FAILED(fenc->Initialize(nullptr)) ||
          FAILED(fenc->WriteSource(frame.ptr, nullptr)) ||
          FAILED(fenc->Commit()) ||
          FAILED(encoder->Commit())) return {};

      HGLOBAL hmem = nullptr;
      if (FAILED(GetHGlobalFromStream(out_stream.ptr, &hmem)) || !hmem) return {};
      STATSTG stat {};
      if (FAILED(out_stream->Stat(&stat, STATFLAG_NONAME))) return {};
      const std::size_t png_len = static_cast<std::size_t>(stat.cbSize.QuadPart);
      if (png_len < 8 || png_len > max_image_png_bytes) return {};
      const auto *ptr = static_cast<const uint8_t *>(GlobalLock(hmem));
      if (!ptr) return {};
      std::vector<uint8_t> png(ptr, ptr + png_len);
      GlobalUnlock(hmem);
      if (!has_png_signature(png.data(), png.size())) return {};
      return png;
    }

    std::optional<std::vector<uint8_t>> png_to_dib(const std::vector<uint8_t> &png) {
      if (!has_png_signature(png.data(), png.size()) || png.size() > max_image_png_bytes) return {};
      ComScope com;
      if (!com.ok()) return {};
      ComPtr<IWICImagingFactory> factory;
      if (FAILED(CoCreateInstance(CLSID_WICImagingFactory, nullptr, CLSCTX_INPROC_SERVER,
                                  IID_PPV_ARGS(factory.put())))) return {};
      ComPtr<IWICStream> in_stream;
      if (FAILED(factory->CreateStream(in_stream.put())) ||
          FAILED(in_stream->InitializeFromMemory(const_cast<BYTE *>(png.data()),
                                                 static_cast<DWORD>(png.size())))) return {};
      ComPtr<IWICBitmapDecoder> decoder;
      if (FAILED(factory->CreateDecoderFromStream(in_stream.ptr, nullptr, WICDecodeMetadataCacheOnDemand,
                                                  decoder.put()))) return {};
      ComPtr<IWICBitmapFrameDecode> frame;
      if (FAILED(decoder->GetFrame(0, frame.put()))) return {};
      UINT w = 0, h = 0;
      if (FAILED(frame->GetSize(&w, &h)) || w == 0 || h == 0 || w > 16384 || h > 16384) return {};
      const std::size_t stride = static_cast<std::size_t>(w) * 4u;
      const std::size_t pixels_bytes = stride * static_cast<std::size_t>(h);
      if (pixels_bytes > 128u * 1024u * 1024u) return {};

      ComPtr<IWICFormatConverter> converter;
      if (FAILED(factory->CreateFormatConverter(converter.put())) ||
          FAILED(converter->Initialize(frame.ptr, GUID_WICPixelFormat32bppBGRA,
                                       WICBitmapDitherTypeNone, nullptr, 0.0,
                                       WICBitmapPaletteTypeCustom))) return {};
      std::vector<uint8_t> top_down(pixels_bytes);
      if (FAILED(converter->CopyPixels(nullptr, static_cast<UINT>(stride),
                                       static_cast<UINT>(pixels_bytes), top_down.data()))) return {};

      std::vector<uint8_t> dib(sizeof(BITMAPINFOHEADER) + pixels_bytes);
      BITMAPINFOHEADER bih {};
      bih.biSize = sizeof(BITMAPINFOHEADER);
      bih.biWidth = static_cast<LONG>(w);
      bih.biHeight = static_cast<LONG>(h);  // bottom-up DIB for broad Windows app compatibility
      bih.biPlanes = 1;
      bih.biBitCount = 32;
      bih.biCompression = BI_RGB;
      bih.biSizeImage = static_cast<DWORD>(pixels_bytes);
      std::memcpy(dib.data(), &bih, sizeof(bih));
      uint8_t *dst = dib.data() + sizeof(bih);
      for (UINT row = 0; row < h; ++row) {
        std::memcpy(dst + static_cast<std::size_t>(row) * stride,
                    top_down.data() + static_cast<std::size_t>(h - 1 - row) * stride, stride);
      }
      return dib;
    }
  }

  std::optional<ClipboardPayload> read_payload(bool automatic) {
    if (!has_sync_content()) return {};
    std::optional<std::vector<uint8_t>> pending_dib;
    {
      ClipboardLock guard;
      if (!guard.valid || !has_sync_content()) return {};
      if (copy_protected()) return {};
      const DWORD seq = GetClipboardSequenceNumber();
      if (automatic && (IsClipboardFormatAvailable(origin_format()) ||
                        IsClipboardFormatAvailable(legacy_origin_format()) ||
                        (seq != 0 && seq == last_remote_sequence.load()))) {
        return {};
      }
      if (IsClipboardFormatAvailable(CF_UNICODETEXT)) {
        const auto handle = GetClipboardData(CF_UNICODETEXT);
        if (!handle) return {};
        const auto bytes = GlobalSize(handle);
        if (bytes < sizeof(wchar_t) || bytes > (max_text_bytes + 16) * sizeof(wchar_t)) return {};
        const auto *data = static_cast<const wchar_t *>(GlobalLock(handle));
        if (!data) return {};
        struct Unlock { HANDLE handle; ~Unlock() { GlobalUnlock(handle); } } unlock {handle};
        const auto capacity = bytes / sizeof(wchar_t);
        const auto size = wcsnlen(data, capacity);
        if (!size || size >= capacity) return {};
        const int needed = WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, data, static_cast<int>(size),
                                               nullptr, 0, nullptr, nullptr);
        if (needed <= 0 || static_cast<std::size_t>(needed) > max_text_bytes) return {};
        std::vector<uint8_t> utf8(static_cast<std::size_t>(needed));
        if (WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, data, static_cast<int>(size),
                                reinterpret_cast<char *>(utf8.data()), needed, nullptr, nullptr) != needed) {
          return {};
        }
        return ClipboardPayload {std::string(mime_text_utf8), std::move(utf8)};
      }
      if (IsClipboardFormatAvailable(png_format())) {
        auto png = copy_hglobal_bytes(GetClipboardData(png_format()), max_image_png_bytes);
        if (png && has_png_signature(png->data(), png->size())) {
          return ClipboardPayload {std::string(mime_image_png), std::move(*png)};
        }
      }
      if (IsClipboardFormatAvailable(CF_DIBV5)) {
        pending_dib = copy_hglobal_bytes(GetClipboardData(CF_DIBV5), 64u * 1024u * 1024u);
      } else if (IsClipboardFormatAvailable(CF_DIB)) {
        pending_dib = copy_hglobal_bytes(GetClipboardData(CF_DIB), 64u * 1024u * 1024u);
      }
    }
    // Convert DIB to PNG after releasing the OS clipboard lock.
    if (pending_dib) {
      if (auto png = dib_to_png(*pending_dib)) {
        return ClipboardPayload {std::string(mime_image_png), std::move(*png)};
      }
    }
    return {};
  }

  bool write_payload(const ClipboardPayload &payload, bool remote) {
    if (payload.is_text()) {
      const std::string_view text(reinterpret_cast<const char *>(payload.data.data()), payload.data.size());
      if (text.empty() || text.size() > max_text_bytes || text.find('\0') != std::string_view::npos) return false;
      const int len = static_cast<int>(text.size());
      const int count = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, text.data(), len, nullptr, 0);
      if (count <= 0) return false;
      Block buffer((static_cast<SIZE_T>(count) + 1) * sizeof(wchar_t));
      if (!buffer.storage) return false;
      auto *dst = static_cast<wchar_t *>(GlobalLock(buffer.storage));
      if (!dst) return false;
      const bool ok = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, text.data(), len, dst, count) == count;
      GlobalUnlock(buffer.storage);
      if (!ok) return false;
      MessageWindow owner;
      if (!owner.handle) return false;
      ClipboardLock guard(owner.handle);
      if (!guard.valid || !EmptyClipboard() || !buffer.publish(CF_UNICODETEXT)) return false;
      if (remote) {
        Block source(1);
        source.publish(origin_format());
        last_remote_sequence.store(GetClipboardSequenceNumber());
      }
      return true;
    }
    if (payload.is_png()) {
      if (!has_png_signature(payload.data.data(), payload.data.size()) ||
          payload.data.size() > max_image_png_bytes) return false;
      const auto dib = png_to_dib(payload.data);
      if (!dib) return false;

      Block png_block(payload.data.size());
      Block dib_block(dib->size());
      if (!png_block.storage || !dib_block.storage) return false;
      if (auto *dst = GlobalLock(png_block.storage)) {
        std::memcpy(dst, payload.data.data(), payload.data.size());
        GlobalUnlock(png_block.storage);
      } else {
        return false;
      }
      if (auto *dst = GlobalLock(dib_block.storage)) {
        std::memcpy(dst, dib->data(), dib->size());
        GlobalUnlock(dib_block.storage);
      } else {
        return false;
      }

      MessageWindow owner;
      if (!owner.handle) return false;
      ClipboardLock guard(owner.handle);
      if (!guard.valid || !EmptyClipboard()) return false;
      const bool wrote_png = png_block.publish(png_format());
      const bool wrote_dib = dib_block.publish(CF_DIB);
      if (!wrote_png && !wrote_dib) return false;
      if (remote) {
        Block source(1);
        source.publish(origin_format());
        last_remote_sequence.store(GetClipboardSequenceNumber());
      }
      return true;
    }
    return false;
  }

  std::optional<std::string> read_text(bool automatic) {
    auto payload = read_payload(automatic);
    if (!payload || !payload->is_text()) return {};
    return std::string(reinterpret_cast<const char *>(payload->data.data()), payload->data.size());
  }

  bool write_text(std::string_view text, bool remote) {
    ClipboardPayload payload;
    payload.mime_type = std::string(mime_text_utf8);
    payload.data.assign(text.begin(), text.end());
    return write_payload(payload, remote);
  }

  struct Listener::Impl {
    HWND window = nullptr;
    std::thread thread;
    explicit Impl(std::function<void()> callback) {
      std::promise<HWND> started;
      auto ready = started.get_future();
      thread = std::thread([fn = std::move(callback), startup = std::move(started)]() mutable {
        MessageWindow window;
        if (!window.handle || !AddClipboardFormatListener(window.handle)) {
          startup.set_value(nullptr);
          return;
        }
        DWORD observed = GetClipboardSequenceNumber();
        startup.set_value(window.handle);
        MSG msg {};
        while (GetMessageW(&msg, nullptr, 0, 0) > 0) {
          if (msg.hwnd == window.handle && msg.message == WM_APP + 27) break;
          if (msg.hwnd == window.handle && msg.message == WM_CLIPBOARDUPDATE) {
            const DWORD seq = GetClipboardSequenceNumber();
            if (observed != seq || seq == 0) {
              observed = seq;
              if (!has_sync_content()) continue;
              try { fn(); } catch (...) { /* Wait for the next change. */ }
            }
            continue;
          }
          DispatchMessageW(&msg);
        }
        RemoveClipboardFormatListener(window.handle);
      });
      window = ready.get();
    }
    ~Impl() {
      if (window) PostMessageW(window, WM_APP + 27, 0, 0);
      if (thread.joinable()) thread.join();
    }
  };
  Listener::Listener(std::function<void()> callback) : impl_(std::make_unique<Impl>(std::move(callback))) {}
  Listener::~Listener() = default;
  bool Listener::ready() const noexcept { return impl_->window != nullptr; }
#elif !defined(VIBE_HAS_XCB_CLIPBOARD) && !defined(__APPLE__)
  struct Listener::Impl {};
  Listener::Listener(std::function<void()>) {}
  Listener::~Listener() = default;
  bool Listener::ready() const noexcept { return false; }
  std::optional<ClipboardPayload> read_payload(bool) { return {}; }
  bool write_payload(const ClipboardPayload &, bool) { return false; }
  std::optional<std::string> read_text(bool) { return {}; }
  bool write_text(std::string_view, bool) { return false; }
#endif
}
