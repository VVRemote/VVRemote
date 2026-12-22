/**
 * @file src/main_startup_helpers.h
 * @brief Startup encoder capability probe, stale virtual-display recovery, isolated `session_history`
 *        database migration, and Linux synchronous `sigwait` monitor extracted from `src/main.cpp` (< 280 lines).
 */
#pragma once

#include <algorithm>
#include <atomic>
#include <chrono>
#include <csignal>
#include <cstring>
#include <filesystem>
#include <optional>
#include <string>
#include <string_view>
#include <system_error>
#include <thread>

#include "config.h"
#include "globals.h"
#include "logging.h"
#include "rtsp.h"
#include "session_history.h"
#include "system_tray.h"
#include "utility.h"
#include "video.h"
#include "vsp_host_coordinator.h"
#include "webrtc_stream.h"

#ifdef _WIN32
  #include "src/platform/windows/misc.h"
  #include "src/platform/windows/startup_encoder_probe_policy.h"
  #include "src/platform/windows/virtual_display.h"
  #include "src/platform/windows/virtual_display_cleanup.h"
#elif defined(__linux__)
  #include <pthread.h>
  #include "src/platform/linux/private_display.h"
#endif

namespace main_startup {

#ifdef __linux__
  class LinuxTerminationSignalMonitor {
  public:
    bool start(
      std::thread &worker,
      const sigset_t &termination_signal_set,
      bool supervised_machine_host,
      std::atomic_bool &shutdown_signal_requested,
      safe::mail_raw_t::event_t<bool> &shutdown_event
    ) {
      using namespace std::literals;
      try {
        worker = std::thread([this, &termination_signal_set, supervised_machine_host, &shutdown_signal_requested, &shutdown_event]() {
          int signal_number = 0;
          const int wait_error = sigwait(&termination_signal_set, &signal_number);
          if (wait_error != 0) {
            BOOST_LOG(error) << "Termination signal wait failed: " << std::strerror(wait_error);
            shutdown_event->raise(true);
            finished_.store(true, std::memory_order_release);
            return;
          }
          if (stopping_.load(std::memory_order_acquire)) {
            finished_.store(true, std::memory_order_release);
            return;
          }
          shutdown_signal_requested.store(true, std::memory_order_relaxed);
          if (supervised_machine_host) {
            platf::linux_private_display::request_process_shutdown_preserve();
          }
          BOOST_LOG(info) << (signal_number == SIGINT ? "Interrupt handler called"sv : "Terminate handler called"sv);
          shutdown_event->raise(true);
  #if defined SUNSHINE_TRAY && SUNSHINE_TRAY >= 1
          if (config::sunshine.system_tray) {
            system_tray::end_tray();
          }
  #endif
          finished_.store(true, std::memory_order_release);
        });
        return true;
      } catch (const std::system_error &exception) {
        BOOST_LOG(error) << "Unable to create the termination signal monitor: " << exception.what();
        return false;
      }
    }

    void stop(std::thread &worker) {
      if (!worker.joinable()) {
        return;
      }
      stopping_.store(true, std::memory_order_release);
      if (!finished_.load(std::memory_order_acquire)) {
        const int wake_error = pthread_kill(worker.native_handle(), SIGTERM);
        if (wake_error != 0 && wake_error != ESRCH) {
          BOOST_LOG(error) << "Unable to wake the termination signal monitor: " << std::strerror(wake_error);
        }
      }
      worker.join();
    }

  private:
    std::atomic_bool stopping_ {false};
    std::atomic_bool finished_ {false};
  };
#endif

#ifdef _WIN32
  inline bool has_startup_stream_activity() {
    return rtsp_stream::has_pending_launch_or_startup() ||
           rtsp_stream::session_count() != 0 ||
           webrtc_stream::has_active_or_pending_sessions() ||
           vibe::coordinator::VspHostCoordinator::instance().is_client_connected();
  }

  inline bool run_win32_startup_encoder_probe(safe::mail_raw_t::event_t<bool> &shutdown_event) {
    using namespace std::literals;
    constexpr unsigned int max_startup_probe_attempts = 2;
    unsigned int attempts = 0;
    std::optional<LUID> required_adapter_luid;
    std::optional<video::encoder_probe_adapter_hint_lease_t> adapter_hint_lease;
    if (config::video.virtual_display_mode != config::video_t::virtual_display_mode_e::disabled) {
      const auto preferred_adapter = platf::resolve_preferred_render_adapter(
        config::video.adapter_name,
        config::video.adapter_pnp_id
      );
      if (preferred_adapter) {
        required_adapter_luid = *preferred_adapter.luid;
        adapter_hint_lease = video::set_pending_virtual_display_adapter_hint(*preferred_adapter.luid);
      }
    }
    auto clear_adapter_hint = util::fail_guard([&adapter_hint_lease]() {
      if (adapter_hint_lease) {
        (void) video::clear_pending_virtual_display_adapter_hint(*adapter_hint_lease);
      }
    });

    while (true) {
      const video::startup_encoder_probe_policy::state state {
        .cache_successful = video::has_successful_encoder_probe(),
        .stream_active = has_startup_stream_activity(),
        .shutting_down = shutdown_event->peek(),
        .attempts = attempts,
        .max_attempts = max_startup_probe_attempts,
      };
      if (state.cache_successful) {
        BOOST_LOG(debug) << "Startup encoder probe skipped; a successful adapter-scoped cache already exists.";
        return true;
      }
      if (!video::startup_encoder_probe_policy::should_probe(state)) {
        if (state.stream_active) {
          BOOST_LOG(debug) << "Startup encoder probe stopped; a streaming session owns the runtime lifecycle.";
        } else if (video::startup_encoder_probe_policy::terminal_failure(state)) {
          BOOST_LOG(error) << "Startup encoder probing reached its terminal retry limit without a successful cache.";
        }
        return false;
      }

      VDISPLAY::ensure_display_result encoder_probe_display_result {};
      if (config::video.virtual_display_mode != config::video_t::virtual_display_mode_e::disabled) {
        encoder_probe_display_result = VDISPLAY::ensure_display(required_adapter_luid);
      }
      auto cleanup_encoder_probe_display = util::fail_guard([&encoder_probe_display_result]() {
        VDISPLAY::cleanup_ensure_display(encoder_probe_display_result);
      });
      if (required_adapter_luid && !encoder_probe_display_result.owns_temporary_probe_request()) {
        BOOST_LOG(warning)
          << "Startup could not acquire the temporary virtual-display lease; continuing with exact-adapter synthetic encoder validation.";
      } else if (encoder_probe_display_result.owns_temporary_probe_request() &&
                 !encoder_probe_display_result.ready_for_capture()) {
        BOOST_LOG(info)
          << "Startup temporary display is not published to capture yet; synthetic encoder validation does not wait for it.";
      }

      ++attempts;
      if (!video::probe_encoders()) {
        BOOST_LOG(info) << "Startup encoder probe produced a successful adapter-scoped cache.";
        return true;
      }

      const video::startup_encoder_probe_policy::state failed_state {
        .cache_successful = video::has_successful_encoder_probe(),
        .stream_active = has_startup_stream_activity(),
        .shutting_down = shutdown_event->peek(),
        .attempts = attempts,
        .max_attempts = max_startup_probe_attempts,
      };
      if (video::startup_encoder_probe_policy::should_probe(failed_state)) {
        BOOST_LOG(warning) << "Startup encoder probe failed; retrying without waiting for desktop publication (attempt "
                           << (attempts + 1) << '/' << max_startup_probe_attempts << ").";
        std::this_thread::sleep_for(250ms);
      }
    }
  }

  inline void run_win32_startup_display_recovery(safe::mail_raw_t::event_t<bool> &shutdown_event) {
    if (shutdown_event->peek() || has_startup_stream_activity() || VDISPLAY::has_retained_ensure_display()) {
      return;
    }
    const auto virtual_displays = VDISPLAY::enumerateVirtualDisplays();
    const bool has_active_virtual_display = std::any_of(
      virtual_displays.begin(),
      virtual_displays.end(),
      [](const VDISPLAY::VirtualDisplayInfo &info) {
        return info.is_active;
      }
    );
    if (!has_active_virtual_display || shutdown_event->peek() || has_startup_stream_activity() ||
        VDISPLAY::has_retained_ensure_display()) {
      return;
    }
    BOOST_LOG(warning) << "Startup detected active virtual display(s) with no active stream session; running cleanup.";
    (void) platf::virtual_display_cleanup::run("startup_recovery", config::video.dd.config_revert_on_disconnect);
  }
#else
  inline void run_posix_startup_encoder_probe() {
    if (video::has_successful_encoder_probe()) {
      return;
    }
    if (video::probe_encoders()) {
      BOOST_LOG(error) << "Failed to probe encoders during startup.";
    }
  }
#endif

  inline void init_isolated_session_history() {
    std::filesystem::path state_path {config::nvhttp.file_state};
    const auto config_dir = state_path.parent_path();
    const auto history_dir = config_dir / "session_history";
    const auto history_db = history_dir / "session_history.db";
    const auto legacy_history_db = config_dir / "session_history.db";

    auto move_if_needed = [](const std::filesystem::path &from, const std::filesystem::path &to) -> bool {
      std::error_code ec;
      if (!std::filesystem::exists(from, ec) || ec) {
        return false;
      }
      ec.clear();
      if (std::filesystem::exists(to, ec) || ec) {
        return false;
      }
      ec.clear();
      std::filesystem::create_directories(to.parent_path(), ec);
      if (ec) {
        BOOST_LOG(warning) << "session_history: failed to create isolated history directory "
                           << to.parent_path().string() << ": " << ec.message();
        return false;
      }
      std::filesystem::rename(from, to, ec);
      if (ec) {
        BOOST_LOG(warning) << "session_history: failed to move legacy database file "
                           << from.string() << " to " << to.string() << ": " << ec.message();
        return false;
      }
      return true;
    };

    if (move_if_needed(legacy_history_db, history_db)) {
      move_if_needed(legacy_history_db.string() + "-wal", history_db.string() + "-wal");
      move_if_needed(legacy_history_db.string() + "-shm", history_db.string() + "-shm");
    }
    session_history::init(history_db.string());
  }

}  // namespace main_startup
