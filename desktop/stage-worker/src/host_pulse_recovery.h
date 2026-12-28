#pragma once

#include <cerrno>
#include <charconv>
#include <cstdint>
#include <cstdio>
#include <fcntl.h>
#include <filesystem>
#include <optional>
#include <string>
#include <string_view>
#include <sys/file.h>
#include <sys/stat.h>
#include <unistd.h>
#include <utility>

namespace vibe::host_daemon::pulse {
  // Sink indices can be reused. The server cookie identifies the running
  // PulseAudio instance, not the user's authentication cookie.
  struct Sink {
    uint32_t server = 0, index = UINT32_MAX;
    std::string name, monitor;
    bool operator==(const Sink &) const = default;

    bool valid() const {
      const auto safe = [](std::string_view s) {
        return !s.empty() && s.size() <= 255 &&
               s.find_first_not_of("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789._-") ==
                 std::string_view::npos;
      };
      return index != UINT32_MAX && safe(name) && safe(monitor) &&
             name != "vv_remote_mic" && monitor != "vv_remote_mic.monitor";
    }
  };

  // A single audio worker owns the mute on a system sink. An ordinary restart
  // and a crash both release the directory lock. Only a crash leaves a record.
  class MuteRecovery {
    int dir_ = -1;
    bool busy_ = false;
    std::optional<Sink> pending_;
    static constexpr auto record = "muted";
    static constexpr auto temporary = "muted.tmp";

    static std::string encode(const Sink &s) {
      return "vvremote-pulse-v1\n" + std::to_string(s.server) + "\n" + std::to_string(s.index) +
             "\n" + s.name + "\n" + s.monitor + "\n";
    }

    static bool decode(std::string_view data, Sink &s) {
      const auto original = data;
      auto line = [&]() {
        const auto end = data.find('\n');
        if (end == std::string_view::npos) {
          return std::string_view {};
        }
        auto part = data.substr(0, end);
        data.remove_prefix(end + 1);
        return part;
      };
      auto number = [&](uint32_t &value) {
        auto part = line();
        if (part.empty()) {
          return false;
        }
        auto r = std::from_chars(part.data(), part.data() + part.size(), value);
        return r.ec == std::errc {} && r.ptr == part.data() + part.size();
      };
      if (line() != "vvremote-pulse-v1" || !number(s.server) || !number(s.index)) {
        return false;
      }
      s.name = line();
      s.monitor = line();
      return s.valid() && original == encode(s);
    }

    static bool private_file(int fd) {
      struct stat st {};

      return fstat(fd, &st) == 0 && S_ISREG(st.st_mode) && st.st_uid == geteuid() &&
             (st.st_mode & 07777) == 0600 && st.st_nlink == 1;
    }

    bool private_dir() const {
      struct stat st {};

      return dir_ >= 0 && fstat(dir_, &st) == 0 && st.st_uid == geteuid() &&
             (st.st_mode & 07777) == 0700;
    }

    bool read_record(std::optional<Sink> &value) const {
      if (!private_dir()) {
        return false;
      }
      int fd = openat(dir_, record, O_RDONLY | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK);
      if (fd < 0) {
        return errno == ENOENT;
      }
      char bytes[640];
      const auto size = private_file(fd) ? read(fd, bytes, sizeof(bytes)) : -1;
      close(fd);
      Sink sink;
      if (size <= 0 || !decode({bytes, std::size_t(size)}, sink)) {
        return false;
      }
      value = std::move(sink);
      return true;
    }

  public:
    explicit MuteRecovery(const std::filesystem::path &config) {
      if (!config.is_absolute()) {
        return;
      }
      constexpr auto flags = O_DIRECTORY | O_RDONLY | O_NOFOLLOW | O_CLOEXEC;
      const int root = open(config.c_str(), flags);
      if (root < 0) {
        return;
      }

      struct stat st {};

      if (fstat(root, &st) == 0 && st.st_uid == geteuid() && !(st.st_mode & 0022) &&
          (mkdirat(root, "pulse-recovery", 0700) == 0 || errno == EEXIST)) {
        dir_ = openat(root, "pulse-recovery", flags);
      }
      close(root);
      if (dir_ < 0) {
        return;
      }
      if (private_dir()) {
        if (flock(dir_, LOCK_EX | LOCK_NB) == 0) {
          if (read_record(pending_)) {
            return;
          }
        } else {
          busy_ = errno == EWOULDBLOCK;
        }
      }
      close(dir_);
      dir_ = -1;
    }

    ~MuteRecovery() {
      if (dir_ >= 0) {
        close(dir_);
      }
    }

    MuteRecovery(const MuteRecovery &) = delete;
    MuteRecovery &operator=(const MuteRecovery &) = delete;

    bool busy() const {
      return busy_;
    }

    const std::optional<Sink> &pending() const {
      return pending_;
    }

    // Publish before issuing the first mute request. An interrupted write
    // never has the final name, and a pre-muted sink never enters the journal.
    bool arm(const Sink &sink, bool already_muted) {
      if (pending_ || already_muted || !sink.valid() || !private_dir()) {
        return false;
      }

      struct stat st {};

      if (fstatat(dir_, record, &st, AT_SYMLINK_NOFOLLOW) == 0 || errno != ENOENT) {
        return false;
      }
      const auto data = encode(sink);
      (void) unlinkat(dir_, temporary, 0);
      int fd = openat(dir_, temporary, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0600);
      if (fd < 0) {
        return false;
      }
      const bool written = private_file(fd) && write(fd, data.data(), data.size()) == ssize_t(data.size()) &&
                           fsync(fd) == 0;
      if (close(fd) != 0 || !written || renameat(dir_, temporary, dir_, record) != 0) {
        (void) unlinkat(dir_, temporary, 0);
        return false;
      }
      if (fsync(dir_) != 0) {
        (void) unlinkat(dir_, record, 0);
        return false;
      }
      pending_ = sink;
      return true;
    }

    // A failed Pulse request (including a timeout) can have taken effect.
    // Leave the journal intact until a fresh lookup and successful restore.
    template<class Unmute>
    bool restore(const Sink &current, bool muted, Unmute unmute) {
      std::optional<Sink> stored;
      if (!pending_ || current != *pending_ || !read_record(stored) || stored != pending_) {
        return false;
      }
      if (muted && !unmute()) {
        return false;
      }
      return forget();
    }

    // A different PulseAudio instance cannot own the old sink index.
    bool forget() {
      std::optional<Sink> stored;
      if (!pending_ || !read_record(stored) || stored != pending_ || unlinkat(dir_, record, 0) != 0) {
        return false;
      }
      pending_.reset();
      return fsync(dir_) == 0;
    }
  };
}  // namespace vibe::host_daemon::pulse
