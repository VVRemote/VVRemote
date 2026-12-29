#pragma once

#include <cctype>
#include <cstddef>
#include <string>

namespace vdisplay_win32 {
  inline bool equals_ci(const std::string &lhs, const std::string &rhs) {
    if (lhs.size() != rhs.size()) {
      return false;
    }
    for (std::size_t i = 0; i < lhs.size(); ++i) {
      if (std::tolower(static_cast<unsigned char>(lhs[i])) != std::tolower(static_cast<unsigned char>(rhs[i]))) {
        return false;
      }
    }
    return true;
  }

  inline std::string normalize_display_name(std::string name) {
    auto trim = [](std::string &inout) {
      std::size_t start = 0;
      while (start < inout.size() && std::isspace(static_cast<unsigned char>(inout[start]))) {
        ++start;
      }
      std::size_t end = inout.size();
      while (end > start && std::isspace(static_cast<unsigned char>(inout[end - 1]))) {
        --end;
      }
      if (start > 0 || end < inout.size()) {
        inout = inout.substr(start, end - start);
      }
    };

    trim(name);

    std::string upper;
    upper.reserve(name.size());
    for (char ch : name) {
      upper.push_back(static_cast<char>(std::toupper(static_cast<unsigned char>(ch))));
    }

    if (upper.size() >= 4 && upper[0] == '\\' && upper[1] == '\\' && upper[2] == '.' && upper[3] == '\\') {
      upper.erase(0, 4);
    }

    return upper;
  }
}  // namespace vdisplay_win32
