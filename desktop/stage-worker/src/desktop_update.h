#pragma once

#include <array>
#include <cstdint>
#include <span>

namespace vibe::video {
  inline constexpr size_t max_patch_bytes = 65536;
  inline constexpr size_t patch_header_bytes = 12;
  // Wire size is still limited to 64 KiB plus its header. The larger bound
  // is only for verified move strips after lossless decompression.
  inline constexpr size_t max_move_bytes = 256 * 1024 - patch_header_bytes;
  inline constexpr size_t max_patch_rects = 16;
  inline constexpr size_t max_patch_moves = 8;
  using PatchRect = std::array<uint16_t, 6>;
  using PatchMove = std::array<uint16_t, 8>;

  // Single rectangle and batched updates share one capped receive buffer.
  // Always validate the entire update before modifying any texture.
  struct DesktopUpdate {
    std::array<PatchRect, max_patch_rects> rectangles {};
    std::array<PatchMove, max_patch_moves> moves {};
    uint16_t count = 0, move_count = 0;
    bool detail = false;
    std::span<const uint8_t> pixels;

    bool parse(std::span<const uint8_t> bytes) {
      count = move_count = 0;
      detail = false;
      pixels = {};
      if (bytes.size() < 16 || bytes.size() > patch_header_bytes + max_move_bytes) {
        return false;
      }
      size_t offset = 0;
      const auto words = [&](auto &out) {
        if (offset + out.size() * 2 > bytes.size()) {
          return false;
        }
        for (auto &word : out) {
          word = uint16_t(bytes[offset] | (bytes[offset + 1] << 8));
          offset += 2;
        }
        return true;
      };
      PatchRect header {};
      if (!words(header)) {
        return false;
      }
      if (header[0]) {
        count = 1;
        rectangles[0] = header;
      } else {
        count = header[1];
        move_count = header[2];
        detail = header[3] == 1;
        if (count > rectangles.size() || move_count > moves.size() || count + move_count == 0 ||
            header[3] > 1 || (uint32_t(header[4]) | uint32_t(header[5]) << 16) != bytes.size() - offset) {
          return false;
        }
        for (unsigned i = 0; i < count; ++i) {
          if (!words(rectangles[i])) {
            return false;
          }
        }
        for (unsigned i = 0; i < move_count; ++i) {
          auto &v = moves[i];
          if (!words(v)) {
            return false;
          }
          for (unsigned k = 0; k < 2; ++k) {
            const int src = int(v[2 + k]) - v[k], dst = int(v[6 + k]) - v[4 + k];
            if (src <= 0 || dst <= 0 || src > dst + 1 || dst > src + 1) {
              return false;
            }
          }
        }
      }
      const auto limit = move_count ? max_move_bytes : max_patch_bytes;
      if ((detail && move_count) || bytes.size() > patch_header_bytes + limit) {
        return false;
      }
      size_t size = 0;
      for (unsigned i = 0; i < count; ++i) {
        const auto &[w, h, x, y, r, b] = rectangles[i];
        if (!w || !h || w > 4096 || h > 4096 || x >= r || y >= b) {
          return false;
        }
        size += 4u * size_t(w) * h;
        if (size > limit) {
          return false;
        }
      }
      if (size != bytes.size() - offset) {
        return false;
      }
      pixels = bytes.subspan(offset);
      return true;
    }
  };
}  // namespace vibe::video
