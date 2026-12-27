#include "clipboard_platform.h"

#if defined(_WIN32)
  #include "src/platform/windows/win32_clipboard_safe.h"

  #include <atomic>
  #include <cstring>
  #include <future>
  #include <thread>
  #include <utility>
  #include <windows.h>
#endif

namespace vibe::clipboard {
#if defined(_WIN32)
  namespace {
    // Give EmptyClipboard a real owner. OpenClipboard(nullptr) followed by
    // EmptyClipboard can leave SetClipboardData without a valid owner.
    struct MessageWindow {
      HWND handle = CreateWindowExW(0, L"STATIC", L"", 0, 0, 0, 0, 0, HWND_MESSAGE, nullptr, GetModuleHandleW(nullptr), nullptr);

      ~MessageWindow() {
        if (handle) {
          DestroyWindow(handle);
        }
      }
    };

    struct ClipboardLock {
      bool valid = false;

      explicit ClipboardLock(HWND owner = nullptr) {
        if (platf::win32_clipboard::should_skip_clipboard_on_secure_desktop()) {
          return;
        }
        for (int i = 0; i < 5; ++i) {
          if (OpenClipboard(owner)) {
            valid = true;
            return;
          }
          if (i != 4) {
            Sleep(6);
          }
        }
      }

      ~ClipboardLock() {
        if (valid) {
          CloseClipboard();
        }
      }
    };

    struct Block {
      HGLOBAL storage;

      explicit Block(SIZE_T bytes):
          storage(GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes)) {}

      ~Block() {
        if (storage) {
          GlobalFree(storage);
        }
      }

      bool publish(UINT format) {
        if (!storage || !format || !SetClipboardData(format, storage)) {
          return false;
        }
        storage = nullptr;
        return true;
      }
    };

    UINT origin_format() {
      static const UINT id = RegisterClipboardFormatW(L"VVRemote.ReceivedText.v1");
      return id;
    }

    bool copy_protected() {
      static const UINT exclude = RegisterClipboardFormatW(L"ExcludeClipboardContentFromMonitorProcessing");
      static const UINT history = RegisterClipboardFormatW(L"CanIncludeInClipboardHistory");
      static const UINT cloud = RegisterClipboardFormatW(L"CanUploadToCloudClipboard");
      if (IsClipboardFormatAvailable(exclude)) {
        return true;
      }
      for (const UINT id : {history, cloud}) {
        if (!IsClipboardFormatAvailable(id)) {
          continue;
        }
        const auto data = GetClipboardData(id);
        if (!data || GlobalSize(data) < sizeof(DWORD)) {
          return true;
        }
        const auto value = static_cast<const DWORD *>(GlobalLock(data));
        if (!value) {
          return true;
        }
        const bool excluded = *value == 0;
        GlobalUnlock(data);
        if (excluded) {
          return true;
        }
      }
      return false;
    }

    // A screenshot or file copy needs no clipboard lock for text sync.
    // Recheck after acquiring the lock in case the owner has just changed.
    bool has_sync_text() {
      return IsClipboardFormatAvailable(CF_UNICODETEXT) && !IsClipboardFormatAvailable(CF_HDROP);
    }

    std::atomic<DWORD> last_remote_sequence {0};
  }  // namespace

  std::optional<std::string> read_text(bool automatic) {
    if (!has_sync_text()) {
      return {};
    }
    ClipboardLock guard;
    if (!guard.valid || !has_sync_text()) {
      return {};
    }
    if (copy_protected()) {
      return {};
    }
    if (automatic && (IsClipboardFormatAvailable(origin_format()) ||
                      (GetClipboardSequenceNumber() != 0 && GetClipboardSequenceNumber() == last_remote_sequence.load()))) {
      return {};
    }
    const auto handle = GetClipboardData(CF_UNICODETEXT);
    if (!handle) {
      return {};
    }
    const auto bytes = GlobalSize(handle);
    if (bytes < sizeof(wchar_t) || bytes > (max_text_bytes + 16) * sizeof(wchar_t)) {
      return {};
    }
    auto data = static_cast<const wchar_t *>(GlobalLock(handle));
    if (!data) {
      return {};
    }

    struct Unlock {
      HANDLE handle;

      ~Unlock() {
        GlobalUnlock(handle);
      }
    } unlock {handle};

    const auto capacity = bytes / sizeof(wchar_t);
    const auto size = wcsnlen(data, capacity);
    if (!size || size >= capacity) {
      return {};
    }
    const int needed = WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, data, static_cast<int>(size), nullptr, 0, nullptr, nullptr);
    if (needed <= 0 || static_cast<std::size_t>(needed) > max_text_bytes) {
      return {};
    }
    std::string text(needed, '\0');
    if (WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, data, static_cast<int>(size), text.data(), needed, nullptr, nullptr) != needed) {
      return {};
    }
    return text;
  }

  bool write_text(std::string_view text, bool remote) {
    if (text.empty() || text.size() > max_text_bytes || text.find('\0') != std::string_view::npos) {
      return false;
    }
    const int len = static_cast<int>(text.size());
    const int count = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, text.data(), len, nullptr, 0);
    if (count <= 0) {
      return false;
    }
    Block buffer((static_cast<SIZE_T>(count) + 1) * sizeof(wchar_t));
    if (!buffer.storage) {
      return false;
    }
    auto dst = static_cast<wchar_t *>(GlobalLock(buffer.storage));
    if (!dst) {
      return false;
    }
    const bool ok = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, text.data(), len, dst, count) == count;
    GlobalUnlock(buffer.storage);
    if (!ok) {
      return false;
    }
    MessageWindow owner;
    if (!owner.handle) {
      return false;
    }
    ClipboardLock guard(owner.handle);
    if (!guard.valid || !EmptyClipboard() || !buffer.publish(CF_UNICODETEXT)) {
      return false;
    }
    if (remote) {
      Block source(1);
      source.publish(origin_format());
      last_remote_sequence.store(GetClipboardSequenceNumber());
    }
    return true;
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
          if (msg.hwnd == window.handle && msg.message == WM_APP + 27) {
            break;
          }
          if (msg.hwnd == window.handle && msg.message == WM_CLIPBOARDUPDATE) {
            const DWORD seq = GetClipboardSequenceNumber();
            if (observed != seq || seq == 0) {
              observed = seq;
              if (!has_sync_text()) {
                continue;
              }
              try {
                fn();
              } catch (...) { /* Wait for the next change. */
              }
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
      if (window) {
        PostMessageW(window, WM_APP + 27, 0, 0);
      }
      if (thread.joinable()) {
        thread.join();
      }
    }
  };

  Listener::Listener(std::function<void()> callback):
      impl_(std::make_unique<Impl>(std::move(callback))) {}

  Listener::~Listener() = default;

  bool Listener::ready() const noexcept {
    return impl_->window != nullptr;
  }
#elif !defined(VIBE_HAS_XCB_CLIPBOARD) && !defined(__APPLE__)
  struct Listener::Impl {};

  Listener::Listener(std::function<void()>) {}

  Listener::~Listener() = default;

  bool Listener::ready() const noexcept {
    return false;
  }

  std::optional<std::string> read_text(bool) {
    return {};
  }

  bool write_text(std::string_view, bool) {
    return false;
  }
#endif
}  // namespace vibe::clipboard
