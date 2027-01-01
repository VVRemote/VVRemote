/**
 * @file desktop/stage-worker/src/host_window_ipc.h
 * @brief JSON config normalization and `host.list_windows` serialization helpers
 *        for single-window WGC capture in `vv-host-daemon`.
 */
#pragma once

#include <atomic>
#include <cstdint>
#include <mutex>
#include <string>

#include <nlohmann/json.hpp>

#include "capture_policy.h"
#include "host_window_capture.h"

namespace vibe::host_daemon {

  inline uint64_t extract_window_hwnd_json(const nlohmann::json &config) noexcept {
    if (!config.contains("capture_window_hwnd")) return 0U;
    const auto &raw = config["capture_window_hwnd"];
    if (raw.is_number_unsigned()) return raw.get<uint64_t>();
    if (raw.is_number_integer()) {
      const auto signed_val = raw.get<int64_t>();
      return signed_val > 0 ? static_cast<uint64_t>(signed_val) : 0U;
    }
    if (raw.is_string()) return parse_window_hwnd_value(raw.get<std::string>());
    return 0U;
  }

  inline void normalize_window_capture_config(nlohmann::json &config) {
    const std::string mode = config.value("capture_target_mode", std::string("monitor"));
    config["capture_target_mode"] = mode == "window" ? "window" : "monitor";
    config["capture_window_hwnd"] = extract_window_hwnd_json(config);
    if (!config.contains("capture_window_title") || !config["capture_window_title"].is_string()) {
      config["capture_window_title"] = "";
    }
  }

  class WindowCaptureConfigState {
  public:
    void apply(const nlohmann::json &config) {
      mode_.store(parse_capture_target_mode(config.value("capture_target_mode", std::string("monitor"))),
                  std::memory_order_release);
      hwnd_.store(extract_window_hwnd_json(config), std::memory_order_release);
      std::lock_guard<std::mutex> lock(mtx_);
      title_ = config.value("capture_window_title", std::string {});
    }

    void fill(StreamCaptureOptions &opts) const {
      opts.target_mode = mode_.load(std::memory_order_acquire);
      opts.target_window_hwnd = hwnd_.load(std::memory_order_acquire);
      std::lock_guard<std::mutex> lock(mtx_);
      opts.target_window_title = title_;
    }

  private:
    std::atomic<CaptureTargetMode> mode_ {CaptureTargetMode::Monitor};
    std::atomic<uint64_t> hwnd_ {0};
    mutable std::mutex mtx_;
    std::string title_;
  };

  inline nlohmann::json list_capturable_windows_rpc() {
    nlohmann::json arr = nlohmann::json::array();
    for (const auto &w : enumerate_capturable_windows()) {
      arr.push_back({
        {"hwnd", w.hwnd},
        {"hwnd_hex", format_window_hwnd_hex(w.hwnd)},
        {"title", w.title},
        {"class_name", w.class_name},
        {"process_name", w.process_name},
        {"pid", w.pid},
        {"x", w.x},
        {"y", w.y},
        {"width", w.width},
        {"height", w.height},
      });
    }
    return nlohmann::json {{"ok", true}, {"windows", std::move(arr)}};
  }

}  // namespace vibe::host_daemon
