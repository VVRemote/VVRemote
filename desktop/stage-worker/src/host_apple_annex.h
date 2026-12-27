#pragma once

#include <cstddef>
#include <cstdint>
#include <span>
#include <vector>

namespace vibe::host_daemon::apple {
  enum class Access : uint8_t {
    Invalid,
    Delta,
    Anchor
  };

  // VideoToolbox returns length-prefixed AVC/HEVC, including on a forced
  // keyframe. Do not claim a new decoding chain from a sync flag alone.
  inline Access classify(std::span<const uint8_t> bytes, int prefix, bool hevc) {
    if (prefix != 4 && prefix != 2 && prefix != 1) {
      return Access::Invalid;
    }
    auto result = Access::Invalid;
    while (!bytes.empty()) {
      if (bytes.size() < std::size_t(prefix)) {
        return Access::Invalid;
      }
      uint32_t size = 0;
      for (int i = 0; i < prefix; ++i) {
        size = (size << 8) | bytes[i];
      }
      bytes = bytes.subspan(prefix);
      if (size > bytes.size() || size < (hevc ? 2u : 1u) || (bytes[0] & 0x80)) {
        return Access::Invalid;
      }
      const auto kind = hevc ? (bytes[0] >> 1) & 63 : bytes[0] & 31;
      if (hevc ? kind < 32 : (kind >= 1 && kind <= 5)) {
        const bool idr = hevc ? (kind == 19 || kind == 20) : kind == 5;
        const auto slice = idr ? Access::Anchor : Access::Delta;
        if (result != Access::Invalid && slice != result) {
          return Access::Invalid;
        }
        result = slice;
      }
      bytes = bytes.subspan(size);
    }
    return result;
  }

  inline void append_nal(std::vector<uint8_t> &dst, std::span<const uint8_t> nal) {
    dst.insert(dst.end(), {0, 0, 0, 1});
    dst.insert(dst.end(), nal.begin(), nal.end());
  }

  // Only called after classify() has validated every length and NAL.
  inline void append_validated(std::vector<uint8_t> &dst, std::span<const uint8_t> bytes, int prefix) {
    dst.reserve(dst.size() + bytes.size());
    while (!bytes.empty()) {
      uint32_t size = 0;
      for (int i = 0; i < prefix; ++i) {
        size = (size << 8) | bytes[i];
      }
      append_nal(dst, bytes.subspan(prefix, size));
      bytes = bytes.subspan(prefix + size);
    }
  }
}  // namespace vibe::host_daemon::apple
