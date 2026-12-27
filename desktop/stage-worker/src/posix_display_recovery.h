/**
 * @file desktop/stage-worker/src/posix_display_recovery.h
 * @brief Crash-recovery persistence and exact-mode selection helpers for POSIX
 *        physical display mode overrides (Linux XRandR & macOS CoreGraphics).
 */
#pragma once

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <limits>
#include <sstream>
#include <string>
#include <vector>

#if !defined(_WIN32)
  #include <cerrno>
  #include <signal.h>
  #include <unistd.h>
#endif

namespace vibe::host_daemon {

  struct PosixDisplayModeCandidate {
    uint64_t id = 0;
    uint32_t width = 0;
    uint32_t height = 0;
    uint32_t refresh_x100 = 0;
  };

  /// Selects an exact `(width, height)` match whose refresh rate is closest to `target_fps`.
  /// If `target_fps == 0`, selects the highest refresh rate among exact matches.
  /// Returns `candidates.size()` if no exact dimension match exists.
  inline std::size_t select_exact_posix_display_mode(
    const std::vector<PosixDisplayModeCandidate> &candidates,
    uint32_t width,
    uint32_t height,
    uint32_t target_fps
  ) noexcept {
    std::size_t best_idx = candidates.size();
    uint32_t best_diff = std::numeric_limits<uint32_t>::max();
    uint32_t best_rate = 0;
    const uint32_t target_x100 = target_fps * 100U;

    for (std::size_t i = 0; i < candidates.size(); ++i) {
      const auto &c = candidates[i];
      if (c.width != width || c.height != height) {
        continue;
      }
      if (target_x100 == 0U) {
        if (best_idx == candidates.size() || c.refresh_x100 > best_rate) {
          best_idx = i;
          best_rate = c.refresh_x100;
        }
        continue;
      }
      const uint32_t diff = c.refresh_x100 >= target_x100
        ? (c.refresh_x100 - target_x100)
        : (target_x100 - c.refresh_x100);
      if (best_idx == candidates.size() || diff < best_diff ||
          (diff == best_diff && c.refresh_x100 > best_rate)) {
        best_idx = i;
        best_diff = diff;
        best_rate = c.refresh_x100;
      }
    }
    return best_idx;
  }

  /// Persistent crash-recovery record for a POSIX physical display mode override.
  struct PosixDisplayRecoveryRecord {
    int64_t pid = 0;
    // X11 fields (unused on macOS)
    uint64_t crtc = 0;
    uint64_t mode_id = 0;
    int32_t x = 0;
    int32_t y = 0;
    uint32_t rotation = 0;
    int32_t screen_w = 0;
    int32_t screen_h = 0;
    int32_t screen_mm_w = 0;
    int32_t screen_mm_h = 0;
    std::vector<uint64_t> outputs;
    // macOS fields (unused on X11)
    uint32_t display_id = 0;
    uint32_t pixel_w = 0;
    uint32_t pixel_h = 0;
    uint32_t refresh_x100 = 0;

    bool valid() const noexcept {
      return pid > 0 && ((crtc != 0 && mode_id != 0 && !outputs.empty()) ||
                         (display_id != 0 && pixel_w > 0 && pixel_h > 0));
    }
  };

#if !defined(_WIN32)
  inline std::filesystem::path posix_display_recovery_path() {
    if (const char *xdg = std::getenv("XDG_RUNTIME_DIR"); xdg != nullptr && xdg[0] != '\0') {
      return std::filesystem::path(xdg) / "vvremote-display-recovery.state";
    }
    const char *tmp = std::getenv("TMPDIR");
    const std::filesystem::path base = (tmp != nullptr && tmp[0] != '\0')
      ? std::filesystem::path(tmp)
      : std::filesystem::path("/tmp");
    return base / ("vvremote-display-recovery-" + std::to_string(static_cast<unsigned long>(::geteuid())) + ".state");
  }

  inline bool posix_recovery_owner_exited(int64_t pid) noexcept {
    if (pid <= 0) return false;
    if (::kill(static_cast<pid_t>(pid), 0) == 0) return false;
    return errno == ESRCH;
  }

  inline bool save_posix_display_recovery(
    const PosixDisplayRecoveryRecord &rec,
    const std::filesystem::path &path = posix_display_recovery_path()
  ) noexcept {
    try {
      const auto tmp_path = path.string() + ".tmp";
      std::ofstream out(tmp_path, std::ios::trunc);
      if (!out.is_open()) return false;
      out << "pid=" << rec.pid << "\n"
          << "crtc=" << rec.crtc << "\n"
          << "mode_id=" << rec.mode_id << "\n"
          << "x=" << rec.x << "\n"
          << "y=" << rec.y << "\n"
          << "rotation=" << rec.rotation << "\n"
          << "screen_w=" << rec.screen_w << "\n"
          << "screen_h=" << rec.screen_h << "\n"
          << "screen_mm_w=" << rec.screen_mm_w << "\n"
          << "screen_mm_h=" << rec.screen_mm_h << "\n"
          << "outputs=";
      for (std::size_t i = 0; i < rec.outputs.size(); ++i) {
        if (i > 0) out << ",";
        out << rec.outputs[i];
      }
      out << "\n"
          << "display_id=" << rec.display_id << "\n"
          << "pixel_w=" << rec.pixel_w << "\n"
          << "pixel_h=" << rec.pixel_h << "\n"
          << "refresh_x100=" << rec.refresh_x100 << "\n";
      out.flush();
      out.close();
      std::error_code ec;
      std::filesystem::rename(tmp_path, path, ec);
      return !ec;
    } catch (...) {
      return false;
    }
  }

  inline bool load_posix_display_recovery(
    PosixDisplayRecoveryRecord &rec,
    const std::filesystem::path &path = posix_display_recovery_path()
  ) noexcept {
    rec = {};
    try {
      std::ifstream in(path);
      if (!in.is_open()) return false;
      std::string line;
      while (std::getline(in, line)) {
        const auto eq = line.find('=');
        if (eq == std::string::npos) continue;
        const std::string key = line.substr(0, eq);
        const std::string val = line.substr(eq + 1);
        if (key == "pid") rec.pid = std::stoll(val);
        else if (key == "crtc") rec.crtc = std::stoull(val);
        else if (key == "mode_id") rec.mode_id = std::stoull(val);
        else if (key == "x") rec.x = std::stoi(val);
        else if (key == "y") rec.y = std::stoi(val);
        else if (key == "rotation") rec.rotation = static_cast<uint32_t>(std::stoul(val));
        else if (key == "screen_w") rec.screen_w = std::stoi(val);
        else if (key == "screen_h") rec.screen_h = std::stoi(val);
        else if (key == "screen_mm_w") rec.screen_mm_w = std::stoi(val);
        else if (key == "screen_mm_h") rec.screen_mm_h = std::stoi(val);
        else if (key == "display_id") rec.display_id = static_cast<uint32_t>(std::stoul(val));
        else if (key == "pixel_w") rec.pixel_w = static_cast<uint32_t>(std::stoul(val));
        else if (key == "pixel_h") rec.pixel_h = static_cast<uint32_t>(std::stoul(val));
        else if (key == "refresh_x100") rec.refresh_x100 = static_cast<uint32_t>(std::stoul(val));
        else if (key == "outputs" && !val.empty()) {
          std::stringstream ss(val);
          std::string item;
          while (std::getline(ss, item, ',')) {
            if (!item.empty()) rec.outputs.push_back(std::stoull(item));
          }
        }
      }
      return rec.valid();
    } catch (...) {
      rec = {};
      return false;
    }
  }

  inline void clear_posix_display_recovery(
    const std::filesystem::path &path = posix_display_recovery_path()
  ) noexcept {
    std::error_code ec;
    std::filesystem::remove(path, ec);
  }
#endif

}  // namespace vibe::host_daemon
