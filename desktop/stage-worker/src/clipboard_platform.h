#pragma once

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <functional>
#include <memory>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

namespace vibe::clipboard {
  constexpr std::size_t max_text_bytes = 256u * 1024u;
  constexpr std::size_t max_image_png_bytes = 8u * 1024u * 1024u;
  inline constexpr std::string_view mime_text_utf8 = "text/plain;charset=utf-8";
  inline constexpr std::string_view mime_image_png = "image/png";

  struct ClipboardPayload {
    std::string mime_type;
    std::vector<uint8_t> data;

    bool is_text() const noexcept { return mime_type == mime_text_utf8; }
    bool is_png() const noexcept { return mime_type == mime_image_png; }
  };

  inline bool has_png_signature(const uint8_t *data, std::size_t len) noexcept {
    static constexpr uint8_t kPngMagic[8] {0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A};
    return data && len >= sizeof(kPngMagic) && std::memcmp(data, kPngMagic, sizeof(kPngMagic)) == 0;
  }

  std::optional<ClipboardPayload> read_payload(bool automatic);
  bool write_payload(const ClipboardPayload &payload, bool remote);

  std::optional<std::string> read_text(bool automatic);
  bool write_text(std::string_view text, bool remote);

  // Platform-owned change listener. The callback runs off the media loop.
  class Listener {
  public:
    explicit Listener(std::function<void()> changed);
    ~Listener();
    Listener(const Listener &) = delete;
    Listener &operator=(const Listener &) = delete;
    bool ready() const noexcept;

  private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
  };
}
