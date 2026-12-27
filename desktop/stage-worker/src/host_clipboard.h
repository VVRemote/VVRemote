#pragma once

#include "clipboard_platform.h"
#include "src/vibe_quic/vibe_quic_ffi.h"

#include <atomic>
#include <cstring>

namespace vibe::host_daemon {
  // Lifetime is independent of a media launch. The core checks subscription,
  // owner and clipboard permission before the platform read is requested.
  class HostClipboard {
    std::atomic<uint64_t> server_ {0};
    clipboard::Listener listener_ {[this] {
      if (const auto handle = server_.load()) {
        (void) vibe_server_clipboard_changed(handle);
      }
    }};

    static std::ptrdiff_t read(uint8_t *out, std::size_t capacity, int32_t automatic) noexcept {
      try {
        const auto text = clipboard::read_text(automatic != 0);
        if (!out || !text || text->size() > capacity) {
          return -1;
        }
        std::memcpy(out, text->data(), text->size());
        return static_cast<std::ptrdiff_t>(text->size());
      } catch (...) {
        return -1;
      }
    }

    static int32_t write(const uint8_t *bytes, std::size_t length) noexcept {
      try {
        return bytes && clipboard::write_text(
                          std::string_view(reinterpret_cast<const char *>(bytes), length),
                          true
                        ) ?
                 1 :
                 0;
      } catch (...) {
        return 0;
      }
    }

  public:
    ~HostClipboard() {
      attach(0);
    }

    void attach(uint64_t handle) {
      if (server_.load() == handle) {
        return;
      }
      if (const auto previous = server_.exchange(0)) {
        (void) vibe_server_bind_clipboard_io(previous, nullptr, nullptr);
      }
      if (handle && listener_.ready() && vibe_server_bind_clipboard_io(handle, &read, &write) == 0) {
        server_.store(handle);
      }
    }
  };
}  // namespace vibe::host_daemon
