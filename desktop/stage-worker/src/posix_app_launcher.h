/**
 * @file desktop/stage-worker/src/posix_app_launcher.h
 * @brief Safe POSIX app & URI launcher using double-fork + setsid + chdir + execvp
 *        with zero shell invocation (`std::system` / `/bin/sh -c` are never used).
 */
#pragma once

#include <cctype>
#include <string>
#include <string_view>
#include <vector>

#if !defined(_WIN32)
  #include <cerrno>
  #include <fcntl.h>
  #include <sys/types.h>
  #include <sys/wait.h>
  #include <unistd.h>
#endif

namespace vibe::host_daemon {

  inline std::string_view trim_posix_whitespace(std::string_view s) noexcept {
    while (!s.empty() && std::isspace(static_cast<unsigned char>(s.front()))) {
      s.remove_prefix(1);
    }
    while (!s.empty() && std::isspace(static_cast<unsigned char>(s.back()))) {
      s.remove_suffix(1);
    }
    return s;
  }

  /// Returns true if `cmd` (after trimming) is a single RFC 3986 `scheme://...` URI.
  inline bool is_posix_uri_scheme(std::string_view cmd) noexcept {
    const std::string_view s = trim_posix_whitespace(cmd);
    const std::size_t sep = s.find("://");
    if (sep == std::string_view::npos || sep == 0U || sep + 3U >= s.size()) {
      return false;
    }
    if (!std::isalpha(static_cast<unsigned char>(s[0]))) {
      return false;
    }
    for (std::size_t i = 1U; i < sep; ++i) {
      const unsigned char c = static_cast<unsigned char>(s[i]);
      if (!std::isalnum(c) && c != '+' && c != '-' && c != '.') {
        return false;
      }
    }
    for (std::size_t i = sep + 3U; i < s.size(); ++i) {
      if (std::isspace(static_cast<unsigned char>(s[i]))) {
        return false;
      }
    }
    return true;
  }

  /// Splits a POSIX command string into argv tokens without invoking a shell.
  /// Supports single quotes, double quotes, and backslash escapes.
  /// Returns false on unterminated quotes or trailing bare backslash.
  inline bool split_posix_command(std::string_view cmd, std::vector<std::string> &out_argv) {
    out_argv.clear();
    std::string current;
    bool in_token = false;
    bool in_single = false;
    bool in_double = false;

    for (std::size_t i = 0; i < cmd.size(); ++i) {
      const char c = cmd[i];
      if (in_single) {
        if (c == '\'') {
          in_single = false;
        } else {
          current.push_back(c);
        }
        continue;
      }
      if (in_double) {
        if (c == '"') {
          in_double = false;
        } else if (c == '\\' && i + 1U < cmd.size()) {
          const char next = cmd[i + 1U];
          if (next == '"' || next == '\\' || next == '$' || next == '`') {
            current.push_back(next);
            ++i;
          } else {
            current.push_back(c);
          }
        } else {
          current.push_back(c);
        }
        continue;
      }
      if (std::isspace(static_cast<unsigned char>(c))) {
        if (in_token) {
          out_argv.push_back(std::move(current));
          current.clear();
          in_token = false;
        }
        continue;
      }
      if (c == '\'') {
        in_single = true;
        in_token = true;
      } else if (c == '"') {
        in_double = true;
        in_token = true;
      } else if (c == '\\') {
        if (i + 1U >= cmd.size()) {
          out_argv.clear();
          return false;
        }
        current.push_back(cmd[++i]);
        in_token = true;
      } else {
        current.push_back(c);
        in_token = true;
      }
    }
    if (in_single || in_double) {
      out_argv.clear();
      return false;
    }
    if (in_token) {
      out_argv.push_back(std::move(current));
    }
    return !out_argv.empty();
  }

  /// Builds the argv vector for launching `cmd` on Linux (`is_apple == false`) or macOS (`is_apple == true`).
  inline bool build_posix_launch_argv(std::string_view cmd, bool is_apple, std::vector<std::string> &out_argv) {
    out_argv.clear();
    const std::string_view trimmed = trim_posix_whitespace(cmd);
    if (trimmed.empty()) {
      return false;
    }
    if (is_posix_uri_scheme(trimmed)) {
      out_argv.emplace_back(is_apple ? "open" : "xdg-open");
      out_argv.emplace_back(trimmed);
      return true;
    }
    return split_posix_command(trimmed, out_argv);
  }

#if !defined(_WIN32)
  /// Spawns `argv[0]` with `argv` in a detached session (`setsid`), redirecting
  /// stdin/stdout/stderr to `/dev/null` and optionally calling `chdir(working_dir)`.
  /// Uses a double-fork + `FD_CLOEXEC` pipe to avoid zombies and synchronously
  /// report `chdir` / `execvp` failure without invoking a shell.
  inline bool spawn_posix_detached(const std::vector<std::string> &argv, const std::string &working_dir) noexcept {
    if (argv.empty() || argv[0].empty()) {
      return false;
    }
    std::vector<char *> exec_argv;
    exec_argv.reserve(argv.size() + 1U);
    for (const auto &arg : argv) {
      exec_argv.push_back(const_cast<char *>(arg.c_str()));
    }
    exec_argv.push_back(nullptr);

    int err_pipe[2] {-1, -1};
    if (::pipe(err_pipe) != 0) {
      return false;
    }
    for (int fd : err_pipe) {
      const int flags = ::fcntl(fd, F_GETFD, 0);
      if (flags >= 0) {
        (void) ::fcntl(fd, F_SETFD, flags | FD_CLOEXEC);
      }
    }

    const pid_t mid = ::fork();
    if (mid < 0) {
      ::close(err_pipe[0]);
      ::close(err_pipe[1]);
      return false;
    }
    if (mid == 0) {
      ::close(err_pipe[0]);
      (void) ::setsid();
      const int devnull = ::open("/dev/null", O_RDWR);
      if (devnull >= 0) {
        (void) ::dup2(devnull, STDIN_FILENO);
        (void) ::dup2(devnull, STDOUT_FILENO);
        (void) ::dup2(devnull, STDERR_FILENO);
        if (devnull > STDERR_FILENO) {
          ::close(devnull);
        }
      }
      const auto report_errno_and_exit = [&](int err) {
        const ssize_t written = ::write(err_pipe[1], &err, sizeof(err));
        (void) written;
        ::_exit(127);
      };
      const pid_t grandchild = ::fork();
      if (grandchild < 0) {
        report_errno_and_exit(errno != 0 ? errno : EAGAIN);
      }
      if (grandchild > 0) {
        ::_exit(0);
      }
      if (!working_dir.empty() && ::chdir(working_dir.c_str()) != 0) {
        report_errno_and_exit(errno != 0 ? errno : ENOENT);
      }
      ::execvp(exec_argv[0], exec_argv.data());
      report_errno_and_exit(errno != 0 ? errno : ENOENT);
    }

    ::close(err_pipe[1]);
    int status = 0;
    while (::waitpid(mid, &status, 0) < 0 && errno == EINTR) {}

    int child_errno = 0;
    ssize_t n = 0;
    do {
      n = ::read(err_pipe[0], &child_errno, sizeof(child_errno));
    } while (n < 0 && errno == EINTR);
    ::close(err_pipe[0]);

    if (n > 0) {
      return false;
    }
    return WIFEXITED(status) && WEXITSTATUS(status) == 0;
  }

  inline bool launch_posix_app_command(const std::string &cmd, const std::string &working_dir) {
    if (trim_posix_whitespace(cmd).empty()) {
      return true;
    }
    std::vector<std::string> argv;
#if defined(__APPLE__)
    constexpr bool kIsApple = true;
#else
    constexpr bool kIsApple = false;
#endif
    if (!build_posix_launch_argv(cmd, kIsApple, argv)) {
      return false;
    }
    return spawn_posix_detached(argv, working_dir);
  }
#endif

}  // namespace vibe::host_daemon
