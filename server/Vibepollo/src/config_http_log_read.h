#pragma once

#include <algorithm>
#include <array>
#include <cstdint>
#include <istream>
#include <string>

namespace confighttp::policy {
  struct log_read_t {
    std::string text;
    bool truncated = false;
  };

  // Snapshot the end once. A poll for a few lines should only touch the end
  // of a long-running session log, even if the logger keeps appending to it.
  inline log_read_t read_log(std::istream &input, std::size_t lines, std::size_t max_bytes, bool normalize_crlf = false) {
    input.seekg(0, std::ios::end);
    const std::streamoff end = input.tellg();
    if (end <= 0) return {};
    const auto count = std::min<std::uintmax_t>(end, max_bytes);
    auto start = end - static_cast<std::streamoff>(count);
    bool truncated = start != 0;
    if (lines) {
      std::array<char, 32 * 1024> block;
      auto cursor = end;
      while (lines && cursor > start) {
        const auto length = std::min<std::streamoff>(cursor - start, block.size());
        cursor -= length;
        input.seekg(cursor);
        if (!input.read(block.data(), length)) return {};  // rotated or truncated
        for (auto i = length; i > 0; --i) {
          if (block[i - 1] == '\n' && cursor + i != end && --lines == 0) {
            start = cursor + i;
            truncated = false;
            break;
          }
        }
      }
    }
    log_read_t result {{}, truncated};
    result.text.resize(static_cast<std::size_t>(end - start));
    if (truncated) input.seekg(start - 1);
    const bool partial_line = truncated && input.get() != '\n';
    input.seekg(start);
    input.read(result.text.data(), end - start);
    result.text.resize(static_cast<std::size_t>(input.gcount()));
    if (partial_line) {
      // Do not start a response in the middle of a character or record.
      const auto newline = result.text.find('\n');
      result.text.erase(0, newline == std::string::npos ? result.text.size() : newline + 1);
    }
    if (normalize_crlf) {
      // The Windows host log used to be opened in text mode. Preserve that
      // response convention while seeking the binary file by byte offsets.
      std::size_t written = 0;
      for (std::size_t i = 0; i < result.text.size(); ++i) {
        if (result.text[i] == '\r' && i + 1 < result.text.size() && result.text[i + 1] == '\n') continue;
        result.text[written++] = result.text[i];
      }
      result.text.resize(written);
    }
    return result;
  }
}  // namespace confighttp::policy
