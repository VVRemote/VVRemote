/**
 * @file desktop/stage-worker/src/host_win_service.h
 * @brief Windows Session-0 `VVRemoteHostService` supervisor, embedded `--winlogon-agent`
 *        (`winsta0\Winlogon` & UIPI broker), and service start-DACL self-healing helpers.
 */
#pragma once

#include <atomic>

namespace vibe::host_daemon::win_service {

  /// Runs the zero-network `NT AUTHORITY\SYSTEM` Winlogon/UIPI Dual-Pipe Agent (`--winlogon-agent`).
  int run_winlogon_agent_cli() noexcept;

  /// Applies `kInteractiveStartOnlyServiceSddlW` to `VVRemoteHostService` (`--grant-service-start-dacl`).
  int grant_service_user_start_dacl_cli() noexcept;

  /// Connects to the Windows Service Control Manager as `VVRemoteHostService` (`--service`).
  bool try_run_windows_host_service(std::atomic<bool> &daemon_stop_flag) noexcept;

  /// Consumes any one-time inherited `64-bit auth_secret` pipe and wakes `VVRemoteHostService` if needed.
  void register_host_daemon_with_winlogon_broker(bool self_test) noexcept;

}  // namespace vibe::host_daemon::win_service
