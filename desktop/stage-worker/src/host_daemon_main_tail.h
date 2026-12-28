int main(int argc, char **argv) {
#if defined(__APPLE__)
  ::umask(0077);
#endif
#if defined(VIBE_HAS_X11)
  extern void initialize_host_x11();
  initialize_host_x11();
#endif
#if defined(_WIN32)
  SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
#endif
  std::signal(SIGINT, &on_term_signal);
  std::signal(SIGTERM, &on_term_signal);

  bool self_test = false;
  bool allow_any_peer = false;
  bool run_as_service = false;
  bool run_as_winlogon_agent = false;
  bool grant_service_dacl = false;
  std::string custom_ipc_endpoint;

  for (int i = 1; i < argc; ++i) {
    const std::string_view arg(argv[i]);
    if (arg == "--version") {
      std::cout << "vv-host-daemon " VV_PRODUCT_VERSION "\n";
      return 0;
    }
    if (arg == "--service") {
      run_as_service = true;
    } else if (arg == "--winlogon-agent") {
      run_as_winlogon_agent = true;
    } else if (arg == "--grant-service-start-dacl") {
      grant_service_dacl = true;
    } else if (arg == "--self-test") {
      self_test = true;
      allow_any_peer = true;
    } else if (arg == "--allow-any-local-peer") {
      allow_any_peer = true;
    } else if (arg == "--ipc-endpoint" && i + 1 < argc) {
      custom_ipc_endpoint = argv[++i];
    }
  }

  if (run_as_winlogon_agent) {
    return vibe::host_daemon::win_service::run_winlogon_agent_cli();
  }
  if (grant_service_dacl) {
    return vibe::host_daemon::win_service::grant_service_user_start_dacl_cli();
  }
  if (run_as_service && vibe::host_daemon::win_service::try_run_windows_host_service(g_daemon_stop)) {
    return 0;
  }

  vibe::host_daemon::win_service::register_host_daemon_with_winlogon_broker(self_test);

  std::shared_ptr<vibe::host_daemon::LiveHostDaemonBackend> backend;
  try {
    backend = std::make_shared<vibe::host_daemon::LiveHostDaemonBackend>(self_test);
  } catch (const std::exception &) {
    std::cerr << "[FAIL] Could not initialize host or protect host state\n";
    return 1;
  }
  backend->set_shutdown_callback([]() noexcept {
    g_daemon_stop.store(true, std::memory_order_release);
  });
#if defined(_WIN32)
  HANDLE session_stop_ev = self_test ? nullptr : vibe::host_daemon::win_session::create_session_stop_event(vibe::host_daemon::win_session::current_session_id());
  std::thread stop_watcher;
  HANDLE update_ev = nullptr;
  if (session_stop_ev != nullptr) {
    update_ev = vibe::host_daemon::win_session::create_session_update_event(
      vibe::host_daemon::win_session::current_session_id()
    );
    stop_watcher = std::thread([session_stop_ev, update_ev, backend]() noexcept {
      vibe::host_daemon::win_session::DesktopEvents desktop(g_daemon_stop, g_refresh_display);
      const HANDLE events[] {session_stop_ev, update_ev};
      const DWORD count = update_ev ? 2 : 1;
      while (!g_daemon_stop.load(std::memory_order_acquire)) {
        const auto rc = MsgWaitForMultipleObjectsEx(count, events, 250, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        if (rc == WAIT_OBJECT_0 + count) {
          desktop.dispatch();
        } else if (update_ev && rc == WAIT_OBJECT_0 + 1) {
          (void) backend->prepare_update();
        } else if (rc == WAIT_OBJECT_0) {
          g_daemon_stop.store(true, std::memory_order_release);
          break;
        }
      }
    });
  }
#endif

  vibe::local_ipc::LocalIpcServerOptions ipc_opts {};
  if (!custom_ipc_endpoint.empty()) {
    ipc_opts.endpoint_path = custom_ipc_endpoint;
  }
#if defined(_WIN32)
  else if (self_test) {
    // A running installation already owns the well-known pipe.
    ipc_opts.endpoint_path = R"(\\.\pipe\vvremote-host-test-)" + std::to_string(GetCurrentProcessId());
  }
#endif
  ipc_opts.verify_windows_peer_image_name = !allow_any_peer;
  ipc_opts.allow_same_executable_peer_for_tests = allow_any_peer;

  vibe::local_ipc::VspLocalIpcServer ipc_server(backend, ipc_opts);
  if (!ipc_server.start()) {
    backend->stop_all();
    return self_test ? 1 : 0;
  }

  if (self_test) {
    const auto status = ipc_server.dispatch_json_rpc({{"jsonrpc", "2.0"}, {"id", 1}, {"method", "host.get_status"}});
    const auto diag = ipc_server.dispatch_json_rpc({{"jsonrpc", "2.0"}, {"id", 2}, {"method", "host.get_diagnostics"}});
    const auto prev = ipc_server.dispatch_json_rpc({{"jsonrpc", "2.0"}, {"id", 3}, {"method", "host.capture_preview"}});
    const bool ok = status.contains("result") &&
                    diag.contains("result") &&
                    prev.contains("result") &&
                    prev["result"].value("ok", false);
    ipc_server.stop();
    backend->stop_all();
    if (!ok) {
      std::cerr << "[FAIL] vv-host-daemon --self-test failed\n";
      return 1;
    }
    std::cout << "[PASS] vv-host-daemon --self-test passed (encoder="
              << diag["result"].value("hw_encoder", "none") << ")\n";
    return 0;
  }

#if defined(_WIN32)
  if (backend->is_session_network_owner()) {
    auto &coordinator = vibe::coordinator::VspHostCoordinator::instance();
    if (auto runtime = coordinator.current_runtime()) {
      const auto mode = vv::update::take_protection();
      if (mode == vv::update::Mode::lock) {
        (void) vibe_server_restore_update_privacy(runtime->raw_server_handle());
      } else if (mode == vv::update::Mode::cover) {
        coordinator.privacy_curtain().hold_for_update();
      }
    }
    if (!coordinator.is_privacy_screen_locked() &&
        vibe::host_daemon::win_session::is_current_session_wts_active()) {
      (void) platf::display_recovery::reconcile_console_session_display(true);
    }
  }
#endif
  std::thread media_worker([&backend]() {
    run_media_loop(*backend);
  });

#if defined(__APPLE__)
  std::atomic<bool> channels_done {false};
  std::thread channels([&] {
    run_sidechannels(*backend);
    channels_done.store(true, std::memory_order_release);
  });
  run_mac_host_events(channels_done, [&backend]() noexcept {
    backend->os_bridge().clear_held_inputs();
  });
  channels.join();
#else
  run_sidechannels(*backend);
#endif

  g_daemon_stop.store(true, std::memory_order_release);
#if defined(_WIN32)
  if (session_stop_ev != nullptr) {
    SetEvent(session_stop_ev);
  }
  if (stop_watcher.joinable()) {
    stop_watcher.join();
  }
  if (session_stop_ev != nullptr) {
    CloseHandle(session_stop_ev);
  }
  if (update_ev != nullptr) {
    CloseHandle(update_ev);
  }
#endif
  ipc_server.stop();
  if (media_worker.joinable()) {
    media_worker.join();
  }
  backend->stop_all();
#if defined(__linux__)
  if (restart_installed_host) {
    return installed_host.restart(argv);
  }
#endif
  return 0;
}
