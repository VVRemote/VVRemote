#pragma once

#include <cstddef>
#include <cstdint>
#include <functional>
#include <memory>
#include <optional>
#include <string>
#include <string_view>

namespace vibe::clipboard {
  constexpr std::size_t max_text_bytes = 256u * 1024u;
  std::optional<std::string> read_text(bool automatic);
  bool write_text(std::string_view text, bool remote);

  // Owns a Windows message-only window. The callback runs off the media loop.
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
