/**
 * @file src/main.cpp
 * @brief Definitions for the main entry point for Vibepollo.
 */
#include <algorithm>
#include <atomic>
#include <cerrno>
#include <codecvt>
#include <condition_variable>
#include <csignal>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <mutex>
#include <system_error>
#include <thread>

#include "confighttp.h"
#include "easytier/easytier_runtime.h"
#include "entry_handler.h"
#include "globals.h"
#include "host_stats.h"
#include "httpcommon.h"
#include "logging.h"
#include "main.h"
#include "main_startup_helpers.h"
#include "main_win32_session_monitor.h"
#include "nvhttp.h"
#include "pairing_recovery.h"
#include "process.h"
#include "pyrowave_host.h"
#include "rtsp.h"
#include "session_history.h"
#include "shutdown_phase.h"
#include "shutdown_signal.h"
#include "state_storage.h"
#include "steam_auto_sync.h"
#include "system_tray.h"
#include "update.h"
#include "upnp.h"
#include "uuid.h"
#include "version_compare.h"
#include "video.h"
#include "vsp_host_coordinator.h"
#include "vsp_local_ipc_server.h"
#include "webrtc_stream.h"
#ifdef __linux__
  #include "lutris_auto_sync.h"
#endif
#ifdef _WIN32
  #include <shobjidl.h>
  #include "src/display_helper_integration.h"
  #include "src/platform/windows/frame_limiter_nvcp.h"
  #include "src/platform/windows/misc.h"
  #include "src/platform/windows/playnite_integration.h"
  #include "src/platform/windows/rtss_integration.h"
  #include "src/platform/windows/virtual_display.h"
  #include "src/platform/windows/winlogon_broker_client.h"
#elif defined(__linux__)
  #include <pthread.h>
  #include "src/platform/linux/capability_sanitizer.h"
  #include "src/platform/linux/display_backend.h"
  #include "src/platform/linux/maintenance_cli.h"
  #include "src/platform/linux/private_display.h"
#endif

extern "C" {
#include "rswrapper.h"
}

using namespace std::literals;

#ifndef __linux__
std::map<int, std::function<void()>> signal_handlers;

  #ifdef _WIN32
    #define WIDEN_STRING_LITERAL_IMPL(value) L##value
    #define WIDEN_STRING_LITERAL(value) WIDEN_STRING_LITERAL_IMPL(value)
  #endif

void on_signal_forwarder(int sig) {
  signal_handlers.at(sig)();
}

template<class FN>
void on_signal(int sig, FN &&fn) {
  signal_handlers.emplace(sig, std::forward<FN>(fn));
  std::signal(sig, on_signal_forwarder);
}
#endif

namespace {
  class shutdown_deadline_t {
  public:
    explicit shutdown_deadline_t(std::atomic_bool *signal_requested, bool supervised_machine_host, shutdown_phase::tracker_t &shutdown_phase):
        signal_requested_ {signal_requested},
        supervised_machine_host_ {supervised_machine_host},
        shutdown_phase_ {shutdown_phase} {
      try {
        worker_ = std::jthread([this](std::stop_token) {
          run();
        });
      } catch (const std::system_error &e) {
        BOOST_LOG(error) << "Unable to create the shutdown deadline watchdog: " << e.what();
      }
    }

    shutdown_deadline_t(const shutdown_deadline_t &) = delete;
    shutdown_deadline_t &operator=(const shutdown_deadline_t &) = delete;

    ~shutdown_deadline_t() {
      complete();
    }

    void arm() {
      if (!worker_.joinable()) {
        return;
      }
      std::lock_guard lock {mutex_};
      if (state_ == state_e::idle) {
        state_ = state_e::armed;
        cv_.notify_one();
      }
    }

    void complete() {
      {
        std::lock_guard lock {mutex_};
        if (state_ != state_e::firing) {
          state_ = state_e::completed;
        }
        cv_.notify_one();
      }

      if (worker_.joinable()) {
        worker_.join();
      }
    }

  private:
    enum class state_e {
      idle,
      armed,
      completed,
      firing,
    };

    void run() {
      std::unique_lock lock {mutex_};
      while (state_ == state_e::idle && (!signal_requested_ || !signal_requested_->load(std::memory_order_relaxed))) {
        cv_.wait_for(lock, std::chrono::milliseconds(50));
      }
      if (state_ == state_e::idle) {
        state_ = state_e::armed;
      }
      if (state_ != state_e::armed) {
        return;
      }

      const auto deadline = supervised_machine_host_ ? std::chrono::seconds(15) : std::chrono::seconds(10);
      if (cv_.wait_until(lock, std::chrono::steady_clock::now() + deadline, [this] {
            return state_ != state_e::armed;
          })) {
        return;
      }

      state_ = state_e::firing;
      lock.unlock();
      if (supervised_machine_host_) {
        std::_Exit(lifetime::desired_exit_code);
      }
      BOOST_LOG(fatal) << deadline.count() << " seconds passed, yet Vibepollo's still running: Forcing shutdown; active shutdown phase: "sv
                       << shutdown_phase_.current_name();
      lifetime::debug_trap();
    }

    std::mutex mutex_;
    std::condition_variable cv_;
    state_e state_ {state_e::idle};
    std::atomic_bool *signal_requested_ = nullptr;
    bool supervised_machine_host_ = false;
    shutdown_phase::tracker_t &shutdown_phase_;
    std::jthread worker_;
  };
}  // namespace

std::map<std::string_view, std::function<int(const char *name, int argc, char **argv)>> cmd_to_func {
  {"creds"sv, [](const char *name, int argc, char **argv) {
     return args::creds(name, argc, argv);
   }},
  {"help"sv, [](const char *name, int argc, char **argv) {
     return args::help(name);
   }},
  {"version"sv, [](const char *name, int argc, char **argv) {
     return args::version();
   }},
#ifdef _WIN32
  {"restore-nvprefs-undo"sv, [](const char *name, int argc, char **argv) {
     return args::restore_nvprefs_undo();
   }},
#endif
};

int main(int argc, char *argv[]) {
#ifdef __linux__
  #ifdef SUNSHINE_BUILD_STEAMOS
  if (platf::linux_cli::command(argc, argv)) {
    std::fputs("Vibepollo: native Linux maintenance commands are unavailable in the SteamOS user bundle.\n", stderr);
    return 2;
  }
  #else
  if (const auto result = platf::linux_cli::dispatch(argc, argv)) {
    return *result;
  }
  #endif
  if (!platf::linux_security::sanitize_startup_capabilities()) {
    const int error_number = errno ? errno : EPERM;
    std::fprintf(stderr, "Vibepollo: failed to sanitize Linux startup capabilities: %s\n",
                 std::strerror(error_number));
    return 1;
  }
  sigset_t termination_signal_set;
  sigemptyset(&termination_signal_set);
  sigaddset(&termination_signal_set, SIGINT);
  sigaddset(&termination_signal_set, SIGTERM);
  if (const int error_number = pthread_sigmask(SIG_BLOCK, &termination_signal_set, nullptr); error_number != 0) {
    std::fprintf(stderr, "Vibepollo: failed to block termination signals: %s\n", std::strerror(error_number));
    return 1;
  }
  const char *machine_host_environment = std::getenv("VIBEPOLLO_MACHINE_HOST");
  const bool supervised_machine_host =
    machine_host_environment && machine_host_environment[0] == '1' &&
    machine_host_environment[1] == '\0';
#else
  constexpr bool supervised_machine_host = false;
#endif

  lifetime::argv = argv;

  if (argc == 2 && argv[1] == "--version"sv) {
    std::printf("%s version: %s commit: %s\n", PROJECT_NAME, PROJECT_VERSION, PROJECT_VERSION_COMMIT);
    return 0;
  }

#ifdef SUNSHINE_BUILD_STEAMOS
  std::error_code bundle_error;
  const auto bundle_executable = std::filesystem::read_symlink("/proc/self/exe", bundle_error);
  if (!bundle_error) {
    std::filesystem::current_path(bundle_executable.parent_path().parent_path(), bundle_error);
  }
  if (bundle_error) {
    std::fprintf(stderr, "Vibepollo: cannot resolve SteamOS bundle: %s\n", bundle_error.message().c_str());
    return 1;
  }
#endif

#ifdef _WIN32
  SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_APPLICATION_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32);
  (void) platf::winlogon_broker::harden_current_process_dacl_against_same_uid_injection();
  (void) platf::winlogon_broker::WinlogonBrokerClient::instance().consume_inherited_auth_secret_pipe();
  platf::winlogon_broker::WinlogonBrokerClient::instance().register_active_unprivileged_host();
  setlocale(LC_ALL, "C");
#endif

  if (const auto result = pairing_recovery::dispatch_native(argc, argv, std::cout, std::cerr)) {
    return *result;
  }

#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wdeprecated-declarations"
  std::locale utf8_locale(std::locale(), new std::codecvt_utf8<wchar_t>);
  std::locale::global(utf8_locale);
  boost::filesystem::path::imbue(utf8_locale);
#pragma GCC diagnostic pop

  mail::man = std::make_shared<safe::mail_raw_t>();

  if (config::parse(argc, argv)) {
    return 0;
  }

  auto log_deinit_guard = logging::init(config::sunshine.min_log_level, config::sunshine.log_file);
  if (!log_deinit_guard) {
    BOOST_LOG(error) << "Logging failed to initialize"sv;
  }

#ifdef WIN32
  auto restore_nvprefs = []() noexcept {
    nvprefs_instance.shutdown();
  };
  auto nvprefs_shutdown_guard = util::fail_guard(restore_nvprefs);
#endif

#ifdef _WIN32
  const auto app_user_model_id_status =
    SetCurrentProcessExplicitAppUserModelID(WIDEN_STRING_LITERAL(PROJECT_APP_USER_MODEL_ID));
  if (FAILED(app_user_model_id_status)) {
    BOOST_LOG(warning) << "Failed to set explicit AppUserModelID; Windows may reuse legacy notification branding"sv;
  }
#endif

#ifndef SUNSHINE_EXTERNAL_PROCESS
  logging::setup_av_logging(config::sunshine.min_log_level);
  logging::setup_libdisplaydevice_logging(config::sunshine.min_log_level);
#endif

#ifdef __ANDROID__
  logging::setup_android_logging();
#endif

  BOOST_LOG(info) << PROJECT_NAME << " version: " << PROJECT_VERSION << " commit: " << PROJECT_VERSION_COMMIT;
#ifdef _WIN32
  const auto windows_version = platf::query_windows_version();
  BOOST_LOG(info) << "Windows version: product=" << windows_version.product_name
                  << ", display_version=" << windows_version.display_version
                  << ", build=" << windows_version.current_build;
  if (windows_version.build_number.has_value() && *windows_version.build_number < 22000) {
    BOOST_LOG(warning) << "Windows 10 detected; HDR will not work on the Vibepollo Virtual Display.";
  }
#endif
  if (version_compare::is_prerelease_channel(PROJECT_VERSION)) {
    BOOST_LOG(info) << "Prerelease build detected; default min_log_level is debug unless overridden.";
  }
  BOOST_LOG(info) << "Effective min_log_level=" << config::sunshine.min_log_level;

  log_publisher_data();
  config::log_config_settings(config::modified_config_settings, false);
  config::modified_config_settings.clear();

#ifdef _WIN32
  statefile::repair_config_permissions();
  platf::frame_limiter_nvcp::restore_pending_overrides();
  platf::rtss_restore_pending_overrides();
#endif

  if (!config::sunshine.cmd.name.empty()) {
    auto fn = cmd_to_func.find(config::sunshine.cmd.name);
    if (fn == std::end(cmd_to_func)) {
      BOOST_LOG(fatal) << "Unknown command: "sv << config::sunshine.cmd.name;

      BOOST_LOG(info) << "Possible commands:"sv;
      for (auto &[key, _] : cmd_to_func) {
        BOOST_LOG(info) << '\t' << key;
      }

      return 7;
    }

    return fn->second(argv[0], config::sunshine.cmd.argc, config::sunshine.cmd.argv);
  }

  // Display configuration is managed by the external Windows helper; no in-process init.

  auto shutdown_event = mail::man->event<bool>(mail::shutdown);
  auto &shutdown_signal_requested = lifetime::shutdown_signal_requested;
  shutdown_phase::tracker_t shutdown_phase_state;
  shutdown_deadline_t shutdown_deadline {&shutdown_signal_requested, supervised_machine_host, shutdown_phase_state};
  auto pyrowave_shutdown_guard = util::fail_guard([&shutdown_deadline]() {
    shutdown_deadline.arm();
    pyrowave::host::shutdown();
  });
  vibe::local_ipc::VspLocalIpcServer vsp_local_ipc_server {
    vibe::local_ipc::make_coordinator_local_ipc_backend()
  };
  auto vsp_local_ipc_shutdown_guard = util::fail_guard([&shutdown_deadline, &vsp_local_ipc_server]() {
    shutdown_deadline.arm();
    vsp_local_ipc_server.stop();
  });
  auto vsp_coordinator_shutdown_guard = util::fail_guard([&shutdown_deadline]() {
    shutdown_deadline.arm();
    vibe::coordinator::VspHostCoordinator::instance().stop();
  });
  auto easytier_shutdown_guard = util::fail_guard([&shutdown_deadline]() {
    shutdown_deadline.arm();
    vibe::easytier::EasyTierHostRuntime::instance().stop();
  });

#ifdef __linux__
  std::thread termination_signal_monitor;
  main_startup::LinuxTerminationSignalMonitor linux_sig_monitor;
  if (!linux_sig_monitor.start(termination_signal_monitor, termination_signal_set, supervised_machine_host, shutdown_signal_requested, shutdown_event)) {
    return 1;
  }
  auto stop_termination_signal_monitor = [&]() {
    linux_sig_monitor.stop(termination_signal_monitor);
  };
  auto termination_signal_monitor_guard = util::fail_guard(stop_termination_signal_monitor);
#endif

#ifdef WIN32
  // Modify relevant NVIDIA control panel settings if the system has corresponding gpu
  if (nvprefs_instance.load()) {
    // Restore global settings to the undo file left by improper termination of sunshine.exe
    nvprefs_instance.restore_from_and_delete_undo_file_if_exists();
    // Modify application settings for sunshine.exe
    nvprefs_instance.modify_application_profile();
    // Modify global settings, undo file is produced in the process to restore after improper termination
    nvprefs_instance.modify_global_profile();
    // Unload dynamic library to survive driver re-installation
    nvprefs_instance.unload();
  }

  // Wait as long as possible to terminate Sunshine.exe during logoff/shutdown
  SetProcessShutdownParameters(0x100, SHUTDOWN_NORETRY);

  main_win32::SessionMonitorController win32_session_monitor;
  auto shutdown_session_monitor = [&]() {
    win32_session_monitor.shutdown(shutdown_phase_state, [&]() {
      shutdown_deadline.arm();
    });
  };
  auto session_monitor_join_thread_guard = util::fail_guard([&]() {
    shutdown_session_monitor();
  });
#endif

  task_pool.start(1);

#if defined SUNSHINE_TRAY && SUNSHINE_TRAY >= 1
  if (config::sunshine.system_tray) {
    system_tray::run_tray();
  }
#ifdef _WIN32
  auto tray_shutdown_guard = util::fail_guard([&shutdown_deadline]() {
    shutdown_deadline.arm();
    system_tray::end_tray();
  });
#endif
  if (config::sunshine.update_check_interval_seconds > 0) {
    update::trigger_check(true);

    auto schedule_periodic = std::make_shared<std::function<void()>>();
    *schedule_periodic = [schedule_periodic]() {
      update::periodic();
      if (config::sunshine.update_check_interval_seconds > 0) {
        task_pool.pushDelayed(*schedule_periodic, std::chrono::seconds(config::sunshine.update_check_interval_seconds));
      }
    };
    task_pool.pushDelayed(*schedule_periodic, std::chrono::seconds(config::sunshine.update_check_interval_seconds));
  }
#endif

#ifndef __linux__
  on_signal(SIGINT, [&shutdown_signal_requested, shutdown_event]() {
    shutdown_signal_requested.store(true, std::memory_order_relaxed);
    BOOST_LOG(info) << "Interrupt handler called"sv;

    // Undo waits also observe the signal flag above. Keep eager cleanup before
    // waking main so its teardown cannot overlap this callback's termination.
    proc::proc.terminate();
    // Break out of the main loop
    shutdown_event->raise(true);
  #if defined SUNSHINE_TRAY && SUNSHINE_TRAY >= 1
    if (config::sunshine.system_tray) {
      system_tray::end_tray();
    }
  #endif
  });

  on_signal(SIGTERM, [&shutdown_signal_requested, shutdown_event]() {
    shutdown_signal_requested.store(true, std::memory_order_relaxed);
    BOOST_LOG(info) << "Terminate handler called"sv;

    // Break out of the main loop
    shutdown_event->raise(true);
  #if defined SUNSHINE_TRAY && SUNSHINE_TRAY >= 1
    if (config::sunshine.system_tray) {
      system_tray::end_tray();
    }
  #endif
  });
#endif

#ifdef _WIN32
  SetConsoleCtrlHandler(main_win32::ConsoleCtrlHandler, TRUE);
#endif

  proc::refresh(config::stream.file_apps);

  auto platf_deinit_guard = platf::init();
  if (!platf_deinit_guard) {
    BOOST_LOG(error) << "Platform failed to initialize"sv;
  }

#ifdef _WIN32
  display_helper_integration::start_orphan_recovery_monitor();
  auto orphan_recovery_monitor_guard = util::fail_guard([]() {
    display_helper_integration::shutdown_orphan_recovery_monitor();
  });
#endif

#ifdef __linux__
  (void) platf::linux_display::backend().initialize();
  auto linux_private_display_guard = util::fail_guard([supervised_machine_host]() {
    if (supervised_machine_host) {
      platf::linux_private_display::request_process_shutdown_preserve();
      platf::linux_private_display::shutdown_restore_worker(false);
      return;
    }
    (void) platf::linux_display::backend().revert();
    platf::linux_private_display::shutdown_restore_worker(true);
  });
#endif

  platf::steam::autosync::start();
  auto steam_autosync_guard = util::fail_guard([]() {
    platf::steam::autosync::stop();
  });
#ifdef __linux__
  platf::lutris::autosync::start();
  auto lutris_autosync_guard = util::fail_guard([]() {
    platf::lutris::autosync::stop();
  });
#endif

#ifdef _WIN32
  if (platf::is_running_as_system()) {
    platf::set_vulkan_hdr_layer_enabled(config::video.dd.vulkan_hdr_layer);
  }
#endif

  auto host_stats_deinit_guard = host_stats::start();

  if (shutdown_event->peek()) {
    return lifetime::desired_exit_code;
  }

  auto proc_deinit_guard = proc::init();
  if (!proc_deinit_guard) {
    BOOST_LOG(error) << "Proc failed to initialize"sv;
  }

  if (shutdown_event->peek()) {
    return lifetime::desired_exit_code;
  }

  reed_solomon_init();
  auto input_deinit_guard = input::init();

  if (input::probe_gamepads()) {
    BOOST_LOG(warning) << "No gamepad input is available"sv;
  }

#ifdef _WIN32
  bool startup_probe_succeeded = false;
#endif
  auto startup_probe = [&]() {
#ifdef _WIN32
    startup_probe_succeeded = main_startup::run_win32_startup_encoder_probe(shutdown_event);
#else
    if (!video::has_successful_encoder_probe() && video::probe_encoders()) {
      BOOST_LOG(error) << "Failed to probe encoders during startup.";
    }
#endif
  };

  main_startup::init_isolated_session_history();
  auto session_history_shutdown_guard = util::fail_guard([]() {
    session_history::shutdown();
  });

  if (http::init()) {
    BOOST_LOG(fatal) << "HTTP interface failed to initialize"sv;

#ifdef _WIN32
    BOOST_LOG(fatal) << "To relaunch Apollo successfully, use the shortcut in the Start Menu. Do not run sunshine.exe manually."sv;
    std::this_thread::sleep_for(10s);
#endif

    return -1;
  }

#ifdef _WIN32
  std::unique_ptr<platf::deinit_t> playnite_integration_guard;
  if (config::playnite.enabled) {
    playnite_integration_guard = platf::playnite::start();
  }
#endif

  std::thread configThread {confighttp::start};

  startup_probe();
  if (shutdown_event->peek()) {
    configThread.join();
    return lifetime::desired_exit_code;
  }

  std::unique_ptr<platf::deinit_t> mDNS;
  auto sync_mDNS = std::async(std::launch::async, [&mDNS]() {
    if (config::sunshine.enable_discovery) {
      mDNS = platf::publish::start();
    }
  });

  std::unique_ptr<platf::deinit_t> upnp_unmap;
  auto sync_upnp = std::async(std::launch::async, [&upnp_unmap]() {
    upnp_unmap = upnp::start();
  });

  if (shutdown_event->peek()) {
    configThread.join();
    return lifetime::desired_exit_code;
  }

  // Activate VSP/1 v1.2 QUIC runtime & non-TCP authenticated local IPC server (`L4` <-> `L2` VVRemote):
  (void) vibe::coordinator::VspHostCoordinator::instance().start_or_reload_from_host_config();
  if (!vsp_local_ipc_server.start()) {
    BOOST_LOG(warning) << "VSP non-TCP local IPC server could not bind endpoint "sv
                       << vsp_local_ipc_server.endpoint_path();
  }

  std::thread httpThread {nvhttp::start};
  std::thread rtspThread {rtsp_stream::start};

#ifdef _WIN32
  if (startup_probe_succeeded) {
    main_startup::run_win32_startup_display_recovery(shutdown_event);
  } else {
    BOOST_LOG(warning) << "Startup stale-display cleanup skipped because encoder validation did not produce a successful cache.";
  }

  if (config::sunshine.port == 47989 && is_gamestream_enabled()) {
    BOOST_LOG(fatal) << "GameStream is still enabled in GeForce Experience! This *will* cause streaming problems with Apollo!"sv;
    BOOST_LOG(fatal) << "Disable GameStream on the SHIELD tab in GeForce Experience or change the Port setting on the Advanced tab in the Apollo Web UI."sv;
  }
#endif

  // Wait for shutdown
  shutdown_phase_state.set(shutdown_phase::phase_e::waiting_for_shutdown_event);
  shutdown_event->view();
#ifdef __linux__
  if (supervised_machine_host) {
    shutdown_phase_state.set(shutdown_phase::phase_e::linux_private_display_preserve);
    platf::linux_private_display::request_process_shutdown_preserve();
  }
  shutdown_phase_state.set(shutdown_phase::phase_e::termination_signal_monitor_stop);
  stop_termination_signal_monitor();
  termination_signal_monitor_guard.disable();
#endif
  shutdown_deadline.arm();

#ifdef WIN32
  shutdown_session_monitor();
  session_monitor_join_thread_guard.disable();
#endif

#ifdef _WIN32
  shutdown_phase_state.set(shutdown_phase::phase_e::deferred_virtual_output_shutdown);
  config::request_deferred_virtual_output_reapply_shutdown();
  shutdown_phase_state.set(shutdown_phase::phase_e::orphan_recovery_monitor_shutdown);
  display_helper_integration::shutdown_orphan_recovery_monitor();
  orphan_recovery_monitor_guard.disable();
  shutdown_phase_state.set(shutdown_phase::phase_e::virtual_display_recovery_shutdown);
  VDISPLAY::request_virtual_display_recovery_shutdown();
  shutdown_phase_state.set(shutdown_phase::phase_e::deferred_virtual_output_worker_join);
  config::join_deferred_virtual_output_reapply_worker();
  shutdown_phase_state.set(shutdown_phase::phase_e::virtual_display_recovery_monitor_join);
  VDISPLAY::join_virtual_display_recovery_monitors();
#endif

  shutdown_phase_state.set(shutdown_phase::phase_e::http_thread_join);
  httpThread.join();
  shutdown_phase_state.set(shutdown_phase::phase_e::config_thread_join);
  configThread.join();
  shutdown_phase_state.set(shutdown_phase::phase_e::rtsp_thread_join);
  rtspThread.join();

#ifdef __linux__
  shutdown_phase_state.set(shutdown_phase::phase_e::lutris_autosync_stop);
  platf::lutris::autosync::stop();
  lutris_autosync_guard.disable();
#endif
  shutdown_phase_state.set(shutdown_phase::phase_e::steam_autosync_stop);
  platf::steam::autosync::stop();
  steam_autosync_guard.disable();

#ifdef _WIN32
  shutdown_phase_state.set(shutdown_phase::phase_e::display_helper_watchdog_stop);
  display_helper_integration::stop_watchdog(true);
  shutdown_phase_state.set(shutdown_phase::phase_e::retained_display_cleanup);
  VDISPLAY::cleanup_retained_ensure_display();
  shutdown_phase_state.set(shutdown_phase::phase_e::virtual_display_device_close);
  VDISPLAY::closeVDisplayDevice();
#endif

  shutdown_phase_state.set(shutdown_phase::phase_e::task_pool_stop);
  task_pool.stop();
  shutdown_phase_state.set(shutdown_phase::phase_e::task_pool_join);
  task_pool.join();

#if defined SUNSHINE_TRAY && SUNSHINE_TRAY >= 1
  shutdown_phase_state.set(shutdown_phase::phase_e::system_tray_stop);
  system_tray::end_tray();
#ifdef _WIN32
  tray_shutdown_guard.disable();
#endif
#endif

#ifdef WIN32
  // Restore global NVIDIA control panel settings
  shutdown_phase_state.set(shutdown_phase::phase_e::restore_nvprefs);
  restore_nvprefs();
  nvprefs_shutdown_guard.disable();
#endif

  vsp_local_ipc_server.stop();
  vsp_local_ipc_shutdown_guard.disable();
  vibe::coordinator::VspHostCoordinator::instance().stop();
  vsp_coordinator_shutdown_guard.disable();
  vibe::easytier::EasyTierHostRuntime::instance().stop();
  easytier_shutdown_guard.disable();
  shutdown_phase_state.set(shutdown_phase::phase_e::session_history_shutdown);
  session_history::shutdown();
  session_history_shutdown_guard.disable();

  shutdown_phase_state.set(shutdown_phase::phase_e::main_cleanup_return);
  return lifetime::desired_exit_code;
}
