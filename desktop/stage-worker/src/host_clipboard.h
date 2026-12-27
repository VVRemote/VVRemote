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
      if (const auto handle = server_.load()) (void) vibe_server_clipboard_changed(handle);
    }};

    static std::ptrdiff_t read(
      char *mime_buf,
      std::size_t mime_cap,
      uint8_t *data_buf,
      std::size_t data_cap,
      int32_t automatic
    ) noexcept {
      try {
        const auto payload = clipboard::read_payload(automatic != 0);
        if (!mime_buf || !data_buf || !payload || payload->data.empty() ||
            payload->mime_type.size() + 1 > mime_cap || payload->data.size() > data_cap) {
          return -1;
        }
        std::memcpy(mime_buf, payload->mime_type.c_str(), payload->mime_type.size() + 1);
        std::memcpy(data_buf, payload->data.data(), payload->data.size());
        return static_cast<std::ptrdiff_t>(payload->data.size());
      } catch (...) { return -1; }
    }

    static int32_t write(const char *mime_type, const uint8_t *bytes, std::size_t length) noexcept {
      try {
        if (!mime_type || !bytes || length == 0) return 0;
        clipboard::ClipboardPayload payload;
        payload.mime_type = mime_type;
        payload.data.assign(bytes, bytes + length);
        return clipboard::write_payload(payload, true) ? 1 : 0;
      } catch (...) { return 0; }
    }

  public:
    ~HostClipboard() { attach(0); }
    void attach(uint64_t handle) {
      if (server_.load() == handle) return;
      if (const auto previous = server_.exchange(0)) {
        (void) vibe_server_bind_clipboard_payload_io(previous, nullptr, nullptr);
      }
      if (handle && listener_.ready() &&
          vibe_server_bind_clipboard_payload_io(handle, &read, &write) == 0) {
        server_.store(handle);
      }
    }
  };
}
