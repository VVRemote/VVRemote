#pragma once

#include <cstdint>
#include <string_view>

namespace vibe::linux_text {
  // X11 selections and IME commits are length-delimited, but both eventually
  // cross APIs which treat a zero byte as a terminator.
  template<class Accept>
  bool visit(std::string_view text, Accept accept) noexcept {
    for (std::size_t i = 0; i < text.size();) {
      const auto lead = static_cast<unsigned char>(text[i++]);
      if (lead == 0 || (lead >= 0x80 && lead < 0xc2) || lead >= 0xf5) {
        return false;
      }
      const unsigned extra = lead < 0x80 ? 0 : lead < 0xe0 ? 1 :
                                             lead < 0xf0   ? 2 :
                                                             3;
      if (text.size() - i < extra) {
        return false;
      }
      uint32_t value = extra ? lead & (0x3f >> extra) : lead;
      for (unsigned n = 0; n < extra; ++n) {
        const auto byte = static_cast<unsigned char>(text[i++]);
        if ((byte & 0xc0) != 0x80) {
          return false;
        }
        value = (value << 6) | (byte & 0x3f);
      }
      if ((extra == 2 && value < 0x800) || (extra == 3 && value < 0x10000) ||
          (value >= 0xd800 && value <= 0xdfff) || value > 0x10ffff || !accept(value)) {
        return false;
      }
    }
    return true;
  }

  inline bool valid(std::string_view text) noexcept {
    return !text.empty() && visit(text, [](uint32_t) {
      return true;
    });
  }
}  // namespace vibe::linux_text
