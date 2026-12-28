#pragma once

#include "host_unix_display.h"

#include <cerrno>
#include <cstdio>
#include <cstdlib>
#include <fcntl.h>
#include <filesystem>
#include <iomanip>
#include <sstream>
#include <sys/file.h>
#include <sys/stat.h>
#include <unistd.h>

namespace vibe::host_daemon::unix_display {
  // Both resolution and scale are applied on the media thread. Keep one
  // original across nested overrides and two possible outcomes of a write
  // interrupted before the monitor could be read back.
  class Recovery {
    struct Record {
      Output original, before, desired;
      std::string display;

      bool expects(const Output &live) const {
        return (live.matches(before) || live.matches(desired)) && live.primary == original.primary;
      }

      std::string serialize() const {
        std::ostringstream out;
        out << "vv-display-1 " << std::quoted(display) << ' ' << std::quoted(original.name)
            << ' ' << original.id << ' ' << original.crtc << ' ' << original.x << ' ' << original.y
            << ' ' << original.rotation << ' ' << original.single << ' ' << original.primary;
        for (auto *o : {&original, &before, &desired}) {
          out << '\n'
              << o->mode.id << ' ' << o->mode.width << ' ' << o->mode.height << ' '
              << o->mode.hz_x100 << ' ' << o->mode.scale << ' ' << o->root_w << ' '
              << o->root_h << ' ' << o->mm_w << ' ' << o->mm_h;
        }
        return out.str() + "\n";
      }

      bool parse(const std::string &text) {
        std::istringstream in(text);
        std::string version;
        if (!(in >> version >> std::quoted(display) >> std::quoted(original.name) >> original.id >> original.crtc >> original.x >> original.y >> original.rotation >> original.single >> original.primary) || version != "vv-display-1" ||
            !original.id || original.name.empty()) {
          return false;
        }
        before = desired = original;
        for (auto *o : {&original, &before, &desired}) {
          if (!(in >> o->mode.id >> o->mode.width >> o->mode.height >> o->mode.hz_x100 >> o->mode.scale >> o->root_w >> o->root_h >> o->mm_w >> o->mm_h) || !o->valid()) {
            return false;
          }
        }
        return serialize() == text;
      }
    };

    inline static thread_local Recovery *active_ = nullptr;
    int dir_ = -1;
    bool ready_ = false;
    std::optional<Record> pending_;
    static constexpr auto filename = "monitor";
    static constexpr auto temporary = "monitor.tmp";

    static std::string display_server() {
#if defined(__APPLE__)
      return "Quartz";
#else
      const char *name = std::getenv("DISPLAY");
      return name ? name : "";
#endif
    }

    static bool owned(int fd, bool directory) {
      struct stat st {};

      return fd >= 0 && fstat(fd, &st) == 0 && st.st_uid == geteuid() &&
             (directory ? S_ISDIR(st.st_mode) && (st.st_mode & 07777) == 0700 : S_ISREG(st.st_mode) && (st.st_mode & 07777) == 0600 && st.st_nlink == 1);
    }

    bool discard() {
      if (unlinkat(dir_, filename, 0) != 0) {
        return false;
      }
      pending_.reset();
      return fsync(dir_) == 0;
    }

  public:
    explicit Recovery(const std::filesystem::path &config) {
      if (!config.is_absolute() || active_) {
        return;
      }
      constexpr auto flags = O_DIRECTORY | O_RDONLY | O_NOFOLLOW | O_CLOEXEC;
      const int root = open(config.c_str(), flags);
      if (root < 0) {
        return;
      }

      struct stat st {};

      if (!fstat(root, &st) && st.st_uid == geteuid() && !(st.st_mode & 0022) &&
          (mkdirat(root, "display-recovery", 0700) == 0 || errno == EEXIST)) {
        dir_ = openat(root, "display-recovery", flags);
      }
      close(root);
      if (!owned(dir_, true) || flock(dir_, LOCK_EX | LOCK_NB) != 0) {
        if (dir_ >= 0) {
          close(dir_);
        }
        dir_ = -1;
      }
    }

    Recovery(const Recovery &) = delete;
    Recovery &operator=(const Recovery &) = delete;

    ~Recovery() {
      if (active_ == this) {
        active_ = nullptr;
      }
      if (dir_ >= 0) {
        close(dir_);
      }
    }

    static Recovery *current() {
      return active_;
    }

    // The directory lock is automatically released on a crash. No PID
    // lookup, shared temporary directory or other user's state is involved.
    bool start(Override::Reader reader = read, Override::Writer writer = apply) {
      if (active_) {
        return false;
      }
      active_ = this;
      if (dir_ < 0) {
        return false;
      }
      int fd = openat(dir_, filename, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK);
      if (fd < 0) {
        ready_ = errno == ENOENT;
        return ready_;
      }
      char data[4096];
      const auto n = owned(fd, false) ? ::read(fd, data, sizeof data) : -1;
      close(fd);
      Record record;
      if (n <= 0 || n >= ssize_t(sizeof data) || !record.parse(std::string(data, std::size_t(n))) ||
          record.display != display_server()) {
        return false;
      }
      const auto &original = record.original;
      auto live = reader(original.name, true);
      if (!live.valid()) {
        return false;
      }
      if (!live.matches(original) && record.expects(live)) {
        if (std::find(live.choices.begin(), live.choices.end(), original.mode) == live.choices.end()) {
          return false;
        }
        auto target = live;
        target.mode = original.mode;
        target.root_w = original.root_w;
        target.root_h = original.root_h;
        if (!writer(live, target) || !reader(original.name, true).matches(original)) {
          return false;
        }
      }
      // A local mode change or replacement monitor supersedes the journal.
      ready_ = discard();
      return ready_;
    }

    bool prepare(const Output &before, const Output &desired) {
      if (!ready_ || !owned(dir_, true) || !before.same_target(desired) || before.primary != desired.primary ||
          (pending_ && !pending_->expects(before))) {
        return false;
      }
      // The current record already covers a return to the initial state.
      if (pending_ && desired.matches(pending_->original)) {
        return true;
      }
      Record candidate {pending_ ? pending_->original : before, before, desired, display_server()};
      const auto text = candidate.serialize();
      if (text.size() >= 4096) {
        return false;
      }
      (void) unlinkat(dir_, temporary, 0);
      const int fd = openat(dir_, temporary, O_WRONLY | O_CLOEXEC | O_CREAT | O_EXCL | O_NOFOLLOW, 0600);
      if (fd < 0) {
        return false;
      }
      const bool saved = owned(fd, false) && write(fd, text.data(), text.size()) == ssize_t(text.size()) && fsync(fd) == 0;
      if (close(fd) != 0 || !saved || renameat(dir_, temporary, dir_, filename)) {
        (void) unlinkat(dir_, temporary, 0);
        return false;
      }
      pending_ = std::move(candidate);
      return fsync(dir_) == 0;
    }

    void observe(const Output &live) {
      if (pending_ && live.valid() && (live.matches(pending_->original) || !pending_->expects(live))) {
        ready_ = discard();
      }
    }
  };
}  // namespace vibe::host_daemon::unix_display
