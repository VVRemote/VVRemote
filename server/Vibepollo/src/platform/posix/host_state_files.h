// Per-user host state on Linux and macOS. Restrict the open object before
// reading legacy data or writing any bytes, independently of the process umask.
#pragma once

#include <cerrno>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <optional>
#include <stdexcept>
#include <string>
#include <string_view>
#include <fcntl.h>
#include <sys/stat.h>
#include <unistd.h>
#if defined(__APPLE__)
  #include <sys/acl.h>
#endif

namespace vibe::host_storage {

  using Path = std::filesystem::path;
  inline constexpr std::size_t max_bytes = 64 * 1024 * 1024;
  inline constexpr int read_flags = O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK;

  struct Descriptor {
    int fd;
    explicit Descriptor(int value) : fd(value) {}
    Descriptor(const Descriptor &) = delete;
    Descriptor &operator=(const Descriptor &) = delete;
    ~Descriptor() { if (fd >= 0) ::close(fd); }
  };

  inline bool protect(int fd, bool directory = false) {
    struct stat st {};
    if (::fstat(fd, &st) || st.st_uid != ::geteuid() ||
        (directory ? !S_ISDIR(st.st_mode) : !S_ISREG(st.st_mode) || st.st_nlink != 1)) return false;
    const mode_t mode = directory ? 0700 : 0600;
    if ((st.st_mode & 07777) != mode && ::fchmod(fd, mode)) return false;
#if defined(__APPLE__)
    // An inherited macOS extended ACL can grant access independently of mode.
    acl_t empty = ::acl_init(0);
    if (!empty) return false;
    const int result = ::acl_set_fd(fd, empty);
    ::acl_free(empty);
    if (result != 0) return false;
#endif
    return ::fstat(fd, &st) == 0 && (st.st_mode & 07777) == mode && st.st_uid == ::geteuid();
  }

  inline bool present(const Path &path) {
    struct stat st {};
    if (!::lstat(path.c_str(), &st)) return true;
    if (errno == ENOENT) return false;
    throw std::runtime_error("Cannot check host data");
  }

  inline Path private_directory(const Path &path, bool custom = false) {
    auto dir = std::filesystem::absolute(path).lexically_normal();
    if (!dir.has_filename()) dir = dir.parent_path();
    if (dir == dir.root_path() ||
        (custom && present(dir) && !std::filesystem::is_empty(dir) &&
         !present(dir / "host_identity.pkcs8") && !present(dir / "host_daemon_state.json")))
      throw std::runtime_error("Not a dedicated host directory");
    std::filesystem::create_directories(dir.parent_path());
    if (::mkdir(dir.c_str(), 0700) && errno != EEXIST)
      throw std::runtime_error("Cannot create host directory");
    Descriptor parent(::open(dir.c_str(), read_flags | O_DIRECTORY));
    if (parent.fd < 0 || !protect(parent.fd, true))
      throw std::runtime_error("Cannot protect host directory");
    // Run even when hosting is disabled. Repair old staging files in place
    // without treating a partial write as an authoritative pairing or key.
    for (auto name : {"host_daemon_state.json", "host_identity.pkcs8"}) {
      for (auto suffix : {"", ".tmp", ".new"}) {
        Descriptor file(::openat(parent.fd, (std::string(name) + suffix).c_str(), read_flags));
        if (file.fd < 0 && errno == ENOENT) continue;
        if (file.fd < 0 || !protect(file.fd))
          throw std::runtime_error("Cannot protect existing host data");
      }
    }
    return dir;
  }

  inline Path select_directory(const Path &profile, bool self_test) {
    if (self_test) {
      struct TestStore {
        Path path;
        TestStore() {
          auto tmp = (std::filesystem::temp_directory_path() / "vv-host-test-XXXXXX").string();
          if (!::mkdtemp(tmp.data())) throw std::runtime_error("Cannot isolate host self-test");
          path = private_directory(tmp);
        }
        ~TestStore() {
          std::error_code ec;
          std::filesystem::remove_all(path, ec);
        }
      };
      static const TestStore isolated;
      return isolated.path;
    }
    if (const auto *custom = std::getenv("VIBE_HOST_CONFIG_DIR"); custom && *custom)
      return private_directory(custom, true);
    // Without a home directory older versions used a fixed name under /tmp.
    // Retain an existing store only for its owner. Never chmod another user's.
    std::error_code ec;
    const auto temp = std::filesystem::temp_directory_path(ec);
    if (!ec && profile == temp / "vvremote") {
      struct stat st {};
      const int rc = ::lstat(profile.c_str(), &st);
      if (rc && errno != ENOENT) throw std::runtime_error("Cannot check legacy host directory");
      if (rc || st.st_uid != ::geteuid())
        return private_directory(temp / ("vvremote-" + std::to_string(::geteuid())));
    }
    return private_directory(profile);
  }

  // Absence and an inaccessible or incomplete file have different meanings.
  inline std::optional<std::string> read_file(const Path &path) {
    Descriptor file(::open(path.c_str(), read_flags));
    if (file.fd < 0 && errno == ENOENT) return std::nullopt;
    struct stat st {};
    if (file.fd < 0 || !protect(file.fd) || ::fstat(file.fd, &st) ||
        st.st_size <= 0 || st.st_size > static_cast<off_t>(max_bytes))
      throw std::runtime_error("Cannot open private host file");
    std::string data(static_cast<std::size_t>(st.st_size), '\0');
    for (std::size_t offset = 0; offset < data.size();) {
      const auto n = ::read(file.fd, data.data() + offset, data.size() - offset);
      if (n < 0 && errno == EINTR) continue;
      if (n <= 0) throw std::runtime_error("Cannot read private host file");
      offset += static_cast<std::size_t>(n);
    }
    return data;
  }

  inline bool write_contents(int fd, std::string_view data) {
    if (!protect(fd)) return false;
    while (!data.empty()) {
      const auto n = ::write(fd, data.data(), data.size());
      if (n < 0 && errno == EINTR) continue;
      if (n <= 0) return false;
      data.remove_prefix(static_cast<std::size_t>(n));
    }
    return ::fsync(fd) == 0;
  }

  // Never unlink or copy over the current file. First-launch identities must
  // also survive two concurrent launches without either replacing the other.
  inline bool publish(int dir, const char *tmp, const char *target, bool replace) {
    if (replace) return ::renameat(dir, tmp, dir, target) == 0;
#if defined(__APPLE__)
    return ::renameatx_np(dir, tmp, dir, target, RENAME_EXCL) == 0;
#elif defined(__linux__) && defined(RENAME_NOREPLACE)
    return ::renameat2(dir, tmp, dir, target, RENAME_NOREPLACE) == 0;
#else
    return ::linkat(dir, tmp, dir, target, 0) == 0 && ::unlinkat(dir, tmp, 0) == 0;
#endif
  }

  inline bool write_atomic(const Path &target, std::string_view data, bool replace = true) {
    if (data.empty() || data.size() > max_bytes || !target.has_filename()) return false;
    const Path parent = target.has_parent_path() ? target.parent_path() : Path(".");
    const std::string name = target.filename().string();
    Descriptor dir(::open(parent.c_str(), read_flags | O_DIRECTORY));
    if (dir.fd < 0) return false;
    if (replace) {
      Descriptor old(::openat(dir.fd, name.c_str(), read_flags));
      if (old.fd < 0 ? errno != ENOENT : !protect(old.fd)) return false;
    }
    const std::string prefix = name + ".new-" + std::to_string(::getpid()) + "-";
    for (int i = 0; i < 32; ++i) {
      const auto tmp = prefix + std::to_string(i);
      const int fd = ::openat(dir.fd, tmp.c_str(), O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC | O_NOFOLLOW, 0600);
      if (fd < 0 && errno == EEXIST) continue;
      if (fd < 0) return false;
      const bool written = write_contents(fd, data);
      if (::close(fd) || !written || !publish(dir.fd, tmp.c_str(), name.c_str(), replace)) {
        (void) ::unlinkat(dir.fd, tmp.c_str(), 0);
        return false;
      }
      (void) ::fsync(dir.fd);
      return true;
    }
    return false;
  }

}  // namespace vibe::host_storage
