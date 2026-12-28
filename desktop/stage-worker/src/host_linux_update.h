#pragma once

#if defined(__linux__)
  #include <chrono>
  #include <filesystem>
  #include <sys/stat.h>
  #include <unistd.h>

namespace vibe::host_daemon {
  // deb/rpm atomically replace the sidecar on disk. The existing user
  // process keeps its old inode and its desktop session environment.
  class InstalledHost {
    std::string path_;

    struct stat running_ {};

    ino_t observed_ = 0;

  public:
    InstalledHost() {
      std::error_code ec;
      auto path = std::filesystem::read_symlink("/proc/self/exe", ec);
      if (!ec && path.is_absolute() && path.filename() == "vv-host-daemon" &&
          ::stat("/proc/self/exe", &running_) == 0 && ::geteuid() != 0) {
        path_ = path.string();
      }
    }

    bool replaced() noexcept {
      struct stat next {};

      if (path_.empty() || ::lstat(path_.c_str(), &next) != 0 ||
          !S_ISREG(next.st_mode) || next.st_uid != running_.st_uid ||
          next.st_dev != running_.st_dev || next.st_ino == running_.st_ino ||
          (next.st_mode & (S_ISUID | S_ISGID | S_IWOTH)) || ::access(path_.c_str(), X_OK) != 0) {
        observed_ = 0;
        return false;
      }
      // Wait for the replacement to settle across two maintenance ticks.
      if (next.st_ino == observed_) {
        return true;
      }
      observed_ = next.st_ino;
      return false;
    }

    int restart(char **argv) noexcept {
      if (replaced()) {
        ::execv(path_.c_str(), argv);
      }
      return 1;
    }
  };
}  // namespace vibe::host_daemon
#endif
