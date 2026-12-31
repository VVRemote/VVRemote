#pragma once

#include <cstdint>
#include <optional>

#if defined(_WIN32)
struct ID3D11Texture2D;
#endif

namespace vibe::video {

  // Cumulative work charged to this process by the adapter's video engine(s).
  // Some drivers expose encode/decode together. Do not substitute total GPU
  // utilisation or count other processes. Absence of counters is not zero.
  class VideoEngineMeter {
    std::optional<uint64_t> last_us_;
  public:
    // One stream owns this meter. Sample once after dispatch instead of
    // issuing two synchronous driver queries inside the encode deadline.
    [[nodiscard]] std::optional<uint64_t> delta_us() {
      const auto previous = last_us_;
      last_us_ = read_us();
      if (!previous || !last_us_ || *last_us_ < *previous) return {};
      return *last_us_ - *previous;
    }
#if defined(_WIN32)
    enum class Engine { Codec, Graphics, Copy, Processing };
    bool bind(ID3D11Texture2D *texture, Engine engine=Engine::Codec);
    [[nodiscard]] std::optional<uint64_t> read_us() const;
  private:
    uint32_t low_ = 0;
    int32_t high_ = 0;
    uint64_t nodes_ = 0;
#else
    [[nodiscard]] std::optional<uint64_t> read_us() const { return {}; }
#endif
  };

}  // namespace vibe::video
