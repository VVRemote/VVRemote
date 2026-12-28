#pragma once

#include <algorithm>
#include <string>
#include <string_view>
#include <vector>

namespace vibe::host_daemon::unix_launch {
  struct Command {
    std::vector<std::string> arguments;
    bool opener = false;
  };

  inline bool printable(std::string_view s) {
    return s.size() <= 32768 && std::none_of(s.begin(), s.end(), [](unsigned char ch) {
             return ch < ' ' || ch == 127;
           });
  }

  inline bool uri(std::string_view s) {
    const auto sep = s.find("://");
    if (!sep || sep == s.npos || sep + 3 >= s.size() || s.find_first_of(" \"'\\") != s.npos) {
      return false;
    }
    for (std::size_t i = 0; i < sep; ++i) {
      const char c = s[i];
      if (('a' <= c && c <= 'z') || ('A' <= c && c <= 'Z')) {
        continue;
      }
      if (!i || (!(c >= '0' && c <= '9') && c != '+' && c != '-' && c != '.')) {
        return false;
      }
    }
    return true;
  }

  // Input comes exclusively from the configured host application. Quotes and
  // backslashes group literal arguments. No shell expansions or pipelines.
  inline Command parse(const std::string &text, const std::string &directory, bool macos, bool exact_path = false) {
    if (text.empty() || !printable(text) || !printable(directory)) {
      return {};
    }
    const auto opener = macos ? "/usr/bin/open" : "/usr/bin/xdg-open";
    if (uri(text)) {
      return {{opener, text}, true};
    }
    if (macos && text.starts_with('/') && text.ends_with(".app")) {
      return {{opener, text}, true};
    }
    if (exact_path) {
      return {{text}, false};
    }
    Command cmd;
    std::string arg;
    char quote = 0;
    bool token = false, escape = false;
    for (char c : text) {
      if (escape) {
        arg += c;
        escape = false;
      } else if (c == '\\' && quote != '\'') {
        escape = true;
      } else if (quote) {
        if (c == quote) {
          quote = 0;
        } else {
          arg += c;
        }
      } else if (c == '\'' || c == '"') {
        quote = c;
      } else if (c == ' ') {
        if (token) {
          cmd.arguments.push_back(arg);
        }
        arg.clear();
        token = false;
        continue;
      } else {
        if (std::string_view(";|&<>$\x60()").find(c) != std::string_view::npos) {
          return {};
        }
        arg += c;
      }
      token = true;
    }
    if (quote || escape) {
      return {};
    }
    if (token) {
      cmd.arguments.push_back(arg);
    }
    if (cmd.arguments.empty() || cmd.arguments[0].empty() || cmd.arguments[0].starts_with('-')) {
      return {};
    }
    if (cmd.arguments.size() == 1 && (uri(cmd.arguments[0]) ||
                                      (macos && cmd.arguments[0].starts_with('/') && cmd.arguments[0].ends_with(".app")))) {
      return {{opener, cmd.arguments[0]}, true};
    }
    if (cmd.arguments[0].find("://") != std::string::npos) {
      return {};
    }
    return cmd;
  }

  bool run(const std::string &text, const std::string &directory);
}  // namespace vibe::host_daemon::unix_launch
