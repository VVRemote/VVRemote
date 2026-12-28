#pragma once

#include <cerrno>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <ctime>
#include <filesystem>
#include <string>
#include <string_view>
#include <utility>

#if defined(_WIN32)
  #include <windows.h>
  #include <shlobj.h>
  #include <fcntl.h>
  #include <io.h>
  #include <share.h>
  #include <sys/stat.h>
#else
  #include <fcntl.h>
  #include <unistd.h>
#endif

namespace vibe::stage {

  // The caller owns a new file until every write, flush and close succeeds.
  // Never retry a configured directory failure in a different location.
  class StageCaptureFile {
  public:
    StageCaptureFile() = default;
    StageCaptureFile(const StageCaptureFile &) = delete;
    StageCaptureFile &operator=(const StageCaptureFile &) = delete;
    ~StageCaptureFile() {
      if (handle_) std::fclose(handle_);
      if (created_) {
        std::error_code ec;
        std::filesystem::remove(path_, ec);
      }
    }

    bool open(const std::string &configured, bool video, const std::string &exact = {}) {
      if (!exact.empty()) return create(from_utf8(exact));
      const auto directory = configured.empty() ? default_dir(video) : from_utf8(configured);
      if (directory.empty()) return false;
      std::error_code ec;
      std::filesystem::create_directories(directory, ec);
      if (ec) return false;
      const auto name = timestamp(video);
      const char *ext = video ? ".mkv" : ".png";
      for (int index = 0; index < 100; ++index) {
        const auto suffix = index ? "_" + std::to_string(index) : std::string {};
        if (create(directory / (name + suffix + ext))) return true;
        if (created_ || errno != EEXIST) break;
      }
      return false;
    }

    [[nodiscard]] std::FILE *handle() const noexcept { return handle_; }

    std::string commit() {
      if (!handle_ || std::fflush(handle_) || std::ferror(handle_)) return {};
      if (std::fclose(std::exchange(handle_, nullptr))) return {};
      const auto name = path_.u8string();
      created_ = false;
      return {reinterpret_cast<const char *>(name.data()), name.size()};
    }

  private:
    static std::filesystem::path from_utf8(const std::string &s) {
      if (s.find('\0') != std::string::npos) return {};
      return std::filesystem::path(std::u8string_view(reinterpret_cast<const char8_t *>(s.data()), s.size()));
    }

    static std::filesystem::path default_dir(bool video) {
#if defined(_WIN32)
      PWSTR folder = nullptr;
      const auto hr = SHGetKnownFolderPath(video ? FOLDERID_Videos : FOLDERID_Pictures, 0, nullptr, &folder);
      const std::filesystem::path root = SUCCEEDED(hr) && folder ? folder : L"";
      CoTaskMemFree(folder);
      if (root.empty()) return {};
#else
      const auto *home = std::getenv("HOME");
      if (!home || !std::filesystem::path(home).is_absolute()) return {};
#if defined(__APPLE__)
      const auto root = std::filesystem::path(home) / (video ? "Movies" : "Pictures");
#else
      const auto root = std::filesystem::path(home) / (video ? "Videos" : "Pictures");
#endif
#endif
      return root / "VVRemoteCaptures";
    }

    static std::string timestamp(bool video) {
      const auto now = std::chrono::system_clock::now();
      const auto tt = std::chrono::system_clock::to_time_t(now);
      const auto ms = std::chrono::duration_cast<std::chrono::milliseconds>(now.time_since_epoch()).count() % 1000;
      std::tm local {};
#if defined(_WIN32)
      localtime_s(&local, &tt);
#else
      localtime_r(&tt, &local);
#endif
      char name[96] {};
      std::snprintf(name, sizeof(name), "VVRemote_%s_%04d%02d%02d_%02d%02d%02d_%03d",
                    video ? "rec" : "shot", local.tm_year + 1900, local.tm_mon + 1, local.tm_mday,
                    local.tm_hour, local.tm_min, local.tm_sec, static_cast<int>(ms));
      return name;
    }

    bool create(const std::filesystem::path &path) {
      if (path.empty()) return false;
      path_ = path;
#if defined(_WIN32)
      int fd = -1;
      if (_wsopen_s(&fd, path_.c_str(), _O_CREAT | _O_EXCL | _O_WRONLY | _O_BINARY | _O_NOINHERIT,
                    _SH_DENYWR, _S_IREAD | _S_IWRITE)) return false;
      created_ = true;
      handle_ = _fdopen(fd, "wb");
      if (!handle_) _close(fd);
#else
      const int fd = ::open(path_.c_str(), O_CREAT | O_EXCL | O_WRONLY | O_CLOEXEC, 0600);
      if (fd < 0) return false;
      created_ = true;
      handle_ = ::fdopen(fd, "wb");
      if (!handle_) ::close(fd);
#endif
      return handle_ != nullptr;
    }

    std::filesystem::path path_;
    std::FILE *handle_ = nullptr;
    bool created_ = false;
  };

}  // namespace vibe::stage
