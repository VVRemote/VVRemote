/**
 * @file desktop/stage-worker/src/host_os_bridge.h
 * @brief OS-level input injection (`SendInput` / `XTest` / Quartz), incoming file chunk assembler,
 *        app launcher, and user data/downloads path helpers for `vv-host-daemon`.
 */
#pragma once

#include <atomic>
#include <chrono>
#include <cstdint>
#include <filesystem>
#include <memory>
#include <mutex>
#include <string>
#include <string_view>
#include <unordered_map>
#include <vector>

#include "src/vsp_session_bridge.h"
#include "host_touch_input.h"
#include "host_gamepad.h"
#include "host_input_preferences.h"
#include "host_session_display.h"
#if defined(__APPLE__)
  #include "host_input_macos.h"
#endif

namespace vibe::host_daemon {

  struct ReceivedFileRecord {
    uint64_t transfer_id = 0;
    std::string file_name;
    std::string saved_path;
    uint64_t total_bytes = 0;
    uint64_t received_bytes = 0;
    bool completed = false;
  };

  class HostOsBridge {
  public:
    HostOsBridge();
    ~HostOsBridge();

    HostOsBridge(const HostOsBridge &) = delete;
    HostOsBridge &operator=(const HostOsBridge &) = delete;

    void set_input_paused(bool paused) noexcept;
    bool take_pointer_update() noexcept {
      return pointer_update_.exchange(false, std::memory_order_relaxed);
    }
    void configure_input(bool gamepad, bool native_touch, bool smooth_scroll);
    void pump_gamepads(uint64_t server, uint64_t session, bool input_authorized, bool session_changed) {
      bool enabled;
      {
        std::lock_guard guard(touch_mutex_);
        if (session_changed) preferences_.reset_scroll();
        enabled = input_authorized && preferences_.gamepad && !is_input_paused();
      }
      gamepads_.pump({server, session}, enabled);
    }
    void set_stream_viewport(const StreamViewport &viewport) noexcept;
    StreamViewport stream_viewport() {
      std::lock_guard<std::mutex> guard(viewport_mutex_);
      return viewport_;
    }

    [[nodiscard]] bool manually_paused() const noexcept {
      return input_paused_.load(std::memory_order_acquire);
    }

#if defined(_WIN32)
    bridge::DisplayInputGate display_input;
#endif
    [[nodiscard]] bool is_input_paused() const noexcept {
#if defined(_WIN32)
      if (display_input.blocked()) return true;
#endif
      return manually_paused();
    }

    void set_download_directory(const std::string &dir);
    [[nodiscard]] std::string download_directory() const;

    /// Builds `VspHostInputSinks` wired directly to real OS mouse/keyboard/scroll/Unicode injection.
    vibe::bridge::VspHostInputSinks make_live_input_sinks(
      std::function<void(const VibeCReconfigureEvent &)> on_reconfigure_cb
    );

    void inject_relative_mouse(int32_t dx, int32_t dy) noexcept;
    void inject_absolute_mouse(int32_t norm_x_65535, int32_t norm_y_65535) noexcept;
    void inject_mouse_button(int button_number, bool release) noexcept;
    void inject_vertical_scroll(int32_t wheel_delta_120) noexcept;
    void inject_horizontal_scroll(int32_t hwheel_delta_120) noexcept;
    void inject_keyboard_key(uint16_t modcode, bool release, uint8_t flags) noexcept;
    void inject_unicode_utf8(std::string_view utf8_text) noexcept;

    /// Pumps Windows stationary touch contact keepalives and OS-native typematic key auto-repeat.
    void tick_held_inputs() noexcept;

    /// Stop typematic repeat and release host input still owned by the session.
    void clear_held_inputs() noexcept;

    bool ingest_file_chunk(
      uint64_t transfer_id,
      uint32_t action,
      const std::string &raw_file_name,
      uint64_t total_bytes,
      uint64_t chunk_offset,
      const uint8_t *data,
      std::size_t len
    );

    [[nodiscard]] std::vector<ReceivedFileRecord> recent_received_files() const;

    static bool launch_app_command(const std::string &cmd, const std::string &working_dir);
    [[nodiscard]] static std::filesystem::path default_app_config_dir();
    [[nodiscard]] static std::filesystem::path default_downloads_dir();
    [[nodiscard]] static std::string detect_local_lan_ipv4();

  private:
    void cancel_touch() noexcept;
    bool emit_touch(const HostTouchInput::Contacts &contacts) noexcept;
    void emit_os_keyboard_key(uint16_t modcode, bool release, uint8_t flags) noexcept;
    HostTouchInput touch_;
    HostInputPreferences preferences_;  // protected by touch_mutex_
    HostGamepad gamepads_;
    StreamViewport viewport_;
    std::mutex viewport_mutex_;
    std::mutex touch_mutex_;
    std::mutex repeat_mutex_;
    uint16_t repeat_modcode_ = 0;
    uint8_t repeat_flags_ = 0;
    std::chrono::steady_clock::time_point next_repeat_tp_ {};
    std::chrono::milliseconds repeat_interval_ {33};
    std::atomic<bool> input_paused_ {false};
    std::atomic<bool> pointer_update_ {false};
    mutable std::mutex mtx_;
    std::filesystem::path download_dir_;
    std::unordered_map<uint64_t, ReceivedFileRecord> active_transfers_;
    std::vector<ReceivedFileRecord> completed_transfers_;
#if defined(__APPLE__)
    mac::Input mac_input_;
#elif !defined(_WIN32) && defined(VIBE_HAS_X11)
    std::unique_ptr<class HostX11Input> x_input_;
#endif
  };

}  // namespace vibe::host_daemon
