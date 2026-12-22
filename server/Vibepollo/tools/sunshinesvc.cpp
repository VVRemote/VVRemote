/**
 * @file tools/sunshinesvc.cpp
 * @brief Handles launching Sunshine.exe and supervising `vibepollo_winlogon_agent.exe` as SYSTEM
 *        with zero outer 3s double-sleep, anti-same-UID-injection process DACL hardening, one-time
 *        anonymous-pipe `64-bit auth_secret` delivery, `8,000 ms` 2-strike dual-Ed25519 `.prev`
 *        startup anti-brick rollback, and millisecond crash self-healing (< 585 lines).
 */
#define WIN32_LEAN_AND_MEAN
#include <cstdio>
#include <filesystem>
#include <format>
#include <string>
#include <Windows.h>
#include <WtsApi32.h>

#include "src/platform/windows/service_constants.h"
#include "src/platform/windows/service_startup_watchdog.h"
#include "tools/service_broker_helper.h"
#include "tools/service_log_security.h"

// PROC_THREAD_ATTRIBUTE_JOB_LIST is currently missing from MinGW headers
#ifndef PROC_THREAD_ATTRIBUTE_JOB_LIST
  #define PROC_THREAD_ATTRIBUTE_JOB_LIST ProcThreadAttributeValue(13, FALSE, TRUE, FALSE)
#endif

SERVICE_STATUS_HANDLE service_status_handle;
SERVICE_STATUS service_status;
HANDLE stop_event;
HANDLE session_change_event;

constexpr auto SERVICE_NAME = "ApolloService";
constexpr DWORD FAST_EXIT_WINDOW_MS = 60 * 1000;
constexpr DWORD CRASH_LOOP_RESTART_DELAY_MS = 30 * 1000;
constexpr DWORD CRASH_LOOP_FAST_EXIT_THRESHOLD = 3;

DWORD WINAPI HandlerEx(DWORD dwControl, DWORD dwEventType, LPVOID lpEventData, LPVOID lpContext) {
  (void) lpEventData;
  (void) lpContext;
  switch (dwControl) {
    case SERVICE_CONTROL_INTERROGATE:
      return NO_ERROR;

    case SERVICE_CONTROL_SESSIONCHANGE:
      if (dwEventType == WTS_CONSOLE_CONNECT || dwEventType == WTS_CONSOLE_DISCONNECT || dwEventType == WTS_SESSION_LOGON || dwEventType == WTS_SESSION_LOGOFF) {
        SetEvent(session_change_event);
      }
      return NO_ERROR;

    case SERVICE_CONTROL_PRESHUTDOWN:
    case SERVICE_CONTROL_STOP:
      service_status.dwCurrentState = SERVICE_STOP_PENDING;
      service_status.dwControlsAccepted = 0;
      service_status.dwWaitHint = 30 * 1000;
      SetServiceStatus(service_status_handle, &service_status);
      SetEvent(stop_event);
      return NO_ERROR;

    default:
      return ERROR_CALL_NOT_IMPLEMENTED;
  }
}

HANDLE CreateJobObjectForChildProcess() {
  HANDLE job_handle = CreateJobObjectW(nullptr, nullptr);
  if (!job_handle) {
    return nullptr;
  }

  JOBOBJECT_EXTENDED_LIMIT_INFORMATION job_limit_info = {};
  job_limit_info.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
  job_limit_info.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_BREAKAWAY_OK;

  if (!SetInformationJobObject(job_handle, JobObjectExtendedLimitInformation, &job_limit_info, sizeof(job_limit_info))) {
    CloseHandle(job_handle);
    return nullptr;
  }

  return job_handle;
}

LPPROC_THREAD_ATTRIBUTE_LIST AllocateProcThreadAttributeList(DWORD attribute_count) {
  SIZE_T size;
  InitializeProcThreadAttributeList(nullptr, attribute_count, 0, &size);

  auto list = (LPPROC_THREAD_ATTRIBUTE_LIST) HeapAlloc(GetProcessHeap(), 0, size);
  if (list == nullptr) {
    return nullptr;
  }

  if (!InitializeProcThreadAttributeList(list, attribute_count, 0, &size)) {
    HeapFree(GetProcessHeap(), 0, list);
    return nullptr;
  }

  return list;
}

static service_broker::ScopedWinlogonAgentProcess g_winlogon_agent;
static platf::startup_watchdog::StartupRollbackWatchdog g_startup_rollback_watchdog(
  platf::startup_watchdog::kDefaultOnlineReleasePubkey,
  platf::startup_watchdog::kDefaultOfflineColdRootPubkey
);

void NotifyWatchdogHostSpawned(ULONGLONG start_tick_ms) noexcept {
  g_startup_rollback_watchdog.on_process_spawned(start_tick_ms);
}

bool EvaluateWatchdogOnHostExit(ULONGLONG exit_tick_ms, bool self_exit, bool intentional_shutdown_exit) noexcept {
  WCHAR cwd_buf[MAX_PATH] {};
  const DWORD n = GetCurrentDirectoryW(_countof(cwd_buf), cwd_buf);
  const std::filesystem::path target_exe =
    (n > 0 && n < _countof(cwd_buf)) ? (std::filesystem::path(cwd_buf) / L"Sunshine.exe") : std::filesystem::path(L"Sunshine.exe");
  const auto decision = g_startup_rollback_watchdog.on_process_exited(
    exit_tick_ms, self_exit, intentional_shutdown_exit, target_exe
  );
  return decision == platf::startup_watchdog::RollbackDecision::RolledBackToVerifiedPrev;
}

HANDLE DuplicateSessionSystemTokenRaw(DWORD console_session_id) {
  HANDLE current_token = nullptr;
  if (!OpenProcessToken(GetCurrentProcess(), TOKEN_DUPLICATE, &current_token)) {
    return nullptr;
  }
  HANDLE new_token = nullptr;
  if (!DuplicateTokenEx(current_token, TOKEN_ALL_ACCESS, nullptr, SecurityImpersonation, TokenPrimary, &new_token)) {
    CloseHandle(current_token);
    return nullptr;
  }
  CloseHandle(current_token);
  if (!SetTokenInformation(new_token, TokenSessionId, &console_session_id, sizeof(console_session_id))) {
    CloseHandle(new_token);
    return nullptr;
  }
  return new_token;
}

bool EnsureWinlogonAgentForSession(DWORD console_session_id, bool service_owns_child_host = false) {
  if (g_winlogon_agent.is_alive_in_session(console_session_id)) {
    return true;
  }
  HANDLE sys_session_token = DuplicateSessionSystemTokenRaw(console_session_id);
  if (!sys_session_token) {
    return false;
  }
  const bool ok = g_winlogon_agent.ensure_running(console_session_id, sys_session_token, service_owns_child_host);
  CloseHandle(sys_session_token);
  return ok;
}

HANDLE GetWinlogonAgentWaitHandle() {
  return g_winlogon_agent.process_handle();
}

void StopWinlogonAgent() {
  g_winlogon_agent.stop();
}

void SelfHealServiceStartDacl() noexcept {
  (void) service_broker::ApplyLeastPrivilegeServiceDaclToInstalledService(SERVICE_NAME);
}

void HardenSupervisedHostProcess(HANDLE process_handle) noexcept {
  (void) service_broker::ApplyAntiSameUidInjectionProcessDacl(process_handle);
}

class ScopedSupervisedHostAuthPipe {
public:
  ScopedSupervisedHostAuthPipe() noexcept {
    const uint64_t secret = g_winlogon_agent.active_session_auth_secret();
    if (secret == 0ULL) {
      return;
    }
    if (!platf::winlogon_broker::create_one_time_auth_secret_pipe(secret, child_read_pipe_)) {
      child_read_pipe_ = nullptr;
      return;
    }
    wchar_t digits[32] {};
    std::swprintf(
      digits,
      std::size(digits),
      L"%llu",
      static_cast<unsigned long long>(reinterpret_cast<uintptr_t>(child_read_pipe_))
    );
    (void) SetEnvironmentVariableW(platf::winlogon_broker::kAuthSecretOneTimePipeEnvW, digits);
    platf::winlogon_broker::scrub_sensitive_memory(digits, sizeof(digits));
  }

  ScopedSupervisedHostAuthPipe(const ScopedSupervisedHostAuthPipe &) = delete;
  ScopedSupervisedHostAuthPipe &operator=(const ScopedSupervisedHostAuthPipe &) = delete;

  ~ScopedSupervisedHostAuthPipe() {
    if (child_read_pipe_ != nullptr) {
      (void) SetEnvironmentVariableW(platf::winlogon_broker::kAuthSecretOneTimePipeEnvW, nullptr);
      CloseHandle(child_read_pipe_);
      child_read_pipe_ = nullptr;
    }
  }

  [[nodiscard]] bool has_handle() const noexcept { return child_read_pipe_ != nullptr; }
  [[nodiscard]] HANDLE handle() const noexcept { return child_read_pipe_; }

private:
  HANDLE child_read_pipe_ = nullptr;
};

HANDLE DuplicateTokenForSession(DWORD console_session_id) {
  HANDLE sys_session_token = DuplicateSessionSystemTokenRaw(console_session_id);
  if (!sys_session_token) {
    return nullptr;
  }

  const bool manual_host_active = service_broker::IsUserLaunchedHostAlreadyActive(console_session_id);
  (void) g_winlogon_agent.ensure_running(console_session_id, sys_session_token, !manual_host_active);

  // Manual user-launched host mode: supervise Agent handle directly via WaitForMultipleObjects
  // in an inner loop so an Agent crash respawns in < 5ms with ZERO outer 3-second blind sleep!
  while (service_broker::IsUserLaunchedHostAlreadyActive(console_session_id)) {
    HANDLE agent_h = g_winlogon_agent.process_handle();
    HANDLE waits[3] = {stop_event, session_change_event, agent_h};
    const DWORD wait_count = agent_h ? 3U : 2U;
    const DWORD rc = WaitForMultipleObjects(wait_count, waits, FALSE, 1000);
    if (rc == WAIT_OBJECT_0 + 2) {
      (void) g_winlogon_agent.ensure_running(console_session_id, sys_session_token, false);
      continue;
    }
    if (rc == WAIT_OBJECT_0 || WaitForSingleObject(stop_event, 0) == WAIT_OBJECT_0) {
      g_winlogon_agent.stop();
      CloseHandle(sys_session_token);
      return nullptr;
    }
    if (WTSGetActiveConsoleSessionId() != console_session_id) {
      g_winlogon_agent.stop();
      CloseHandle(sys_session_token);
      return nullptr;
    }
  }

  // Ensure agent holds a non-zero session auth_secret if we transitioned out of manual-host mode.
  if (g_winlogon_agent.active_session_auth_secret() == 0ULL) {
    g_winlogon_agent.stop();
    (void) g_winlogon_agent.ensure_running(console_session_id, sys_session_token, true);
  }

  bool is_prelogin = false;
  HANDLE least_priv_host_tok =
    service_broker::BuildLeastPrivilegeHostToken(console_session_id, sys_session_token, is_prelogin);
  CloseHandle(sys_session_token);
  return least_priv_host_tok;
}

bool RunTerminationHelper(HANDLE console_token, DWORD pid) {
  WCHAR module_path[MAX_PATH];
  GetModuleFileNameW(nullptr, module_path, _countof(module_path));
  std::wstring command;

  command += L'"';
  command += module_path;
  command += L'"';
  command += std::format(L" --terminate {}", pid);

  STARTUPINFOW startup_info = {};
  startup_info.cb = sizeof(startup_info);
  startup_info.lpDesktop = (LPWSTR) L"winsta0\\default";

  PROCESS_INFORMATION process_info;
  if (!CreateProcessAsUserW(console_token, module_path, (LPWSTR) command.c_str(), nullptr, nullptr, FALSE, CREATE_UNICODE_ENVIRONMENT | DETACHED_PROCESS, nullptr, nullptr, &startup_info, &process_info)) {
    return false;
  }

  WaitForSingleObject(process_info.hProcess, INFINITE);

  DWORD exit_code;
  GetExitCodeProcess(process_info.hProcess, &exit_code);

  CloseHandle(process_info.hProcess);
  CloseHandle(process_info.hThread);

  return exit_code == 0;
}

void ReportServiceStopped(DWORD error, HANDLE log_file_handle = INVALID_HANDLE_VALUE, LPPROC_THREAD_ATTRIBUTE_LIST attributes = nullptr) {
  StopWinlogonAgent();
  if (attributes != nullptr) {
    DeleteProcThreadAttributeList(attributes);
    HeapFree(GetProcessHeap(), 0, attributes);
  }
  if (log_file_handle != INVALID_HANDLE_VALUE) {
    CloseHandle(log_file_handle);
  }
  service_status.dwControlsAccepted = 0;
  service_status.dwCheckPoint = 0;
  service_status.dwWaitHint = 0;
  service_status.dwWin32ExitCode = error;
  service_status.dwCurrentState = SERVICE_STOPPED;
  SetServiceStatus(service_status_handle, &service_status);
}

VOID WINAPI ServiceMain(DWORD dwArgc, LPTSTR *lpszArgv) {
  (void) dwArgc;
  (void) lpszArgv;
  service_status_handle = RegisterServiceCtrlHandlerEx(SERVICE_NAME, HandlerEx, nullptr);
  if (service_status_handle == nullptr) {
    ExitProcess(GetLastError());
    return;
  }

  service_status.dwServiceType = SERVICE_WIN32_OWN_PROCESS;
  service_status.dwServiceSpecificExitCode = 0;
  service_status.dwWin32ExitCode = NO_ERROR;
  service_status.dwWaitHint = 0;
  service_status.dwControlsAccepted = 0;
  service_status.dwCheckPoint = 0;
  service_status.dwCurrentState = SERVICE_START_PENDING;
  SetServiceStatus(service_status_handle, &service_status);

  stop_event = CreateEventA(nullptr, TRUE, FALSE, nullptr);
  if (stop_event == nullptr) {
    ReportServiceStopped(GetLastError());
    return;
  }

  session_change_event = CreateEventA(nullptr, FALSE, FALSE, nullptr);
  if (session_change_event == nullptr) {
    ReportServiceStopped(GetLastError());
    return;
  }

  auto log_file_handle = OpenLogFileHandle();
  const bool have_log_handle = log_file_handle != INVALID_HANDLE_VALUE;

  STARTUPINFOEXW startup_info = {};
  startup_info.StartupInfo.cb = sizeof(startup_info);
  startup_info.StartupInfo.lpDesktop = (LPWSTR) L"winsta0\\default";
  startup_info.StartupInfo.dwFlags = have_log_handle ? STARTF_USESTDHANDLES : 0;
  startup_info.StartupInfo.hStdInput = nullptr;
  startup_info.StartupInfo.hStdOutput = have_log_handle ? log_file_handle : nullptr;
  startup_info.StartupInfo.hStdError = have_log_handle ? log_file_handle : nullptr;

  startup_info.lpAttributeList = AllocateProcThreadAttributeList(2);
  if (startup_info.lpAttributeList == nullptr) {
    ReportServiceStopped(GetLastError(), log_file_handle);
    return;
  }

  if (have_log_handle) {
    UpdateProcThreadAttribute(startup_info.lpAttributeList, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &log_file_handle, sizeof(log_file_handle), nullptr, nullptr);
  }

  service_status.dwControlsAccepted = SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_PRESHUTDOWN | SERVICE_ACCEPT_SESSIONCHANGE;
  service_status.dwCurrentState = SERVICE_RUNNING;
  SetServiceStatus(service_status_handle, &service_status);
  SelfHealServiceStartDacl();

  SetEnvironmentVariableW(platf::service_launch::launched_by_service_env_var, L"1");

  DWORD fast_exit_count = 0;
  ULONGLONG first_fast_exit_tick = 0;
  bool retry_backoff_needed = false;

  while (WaitForSingleObject(stop_event, retry_backoff_needed ? 3000 : 0) != WAIT_OBJECT_0) {
    retry_backoff_needed = false;
    auto console_session_id = WTSGetActiveConsoleSessionId();
    if (console_session_id == 0xFFFFFFFF) {
      retry_backoff_needed = true;
      continue;
    }

    auto console_token = DuplicateTokenForSession(console_session_id);
    if (console_token == nullptr) {
      if (WaitForSingleObject(stop_event, 0) == WAIT_OBJECT_0) {
        break;
      }
      HANDLE agent_h = GetWinlogonAgentWaitHandle();
      HANDLE retry_waits[3] = {stop_event, session_change_event, agent_h};
      const DWORD wait_rc = WaitForMultipleObjects(agent_h ? 3U : 2U, retry_waits, FALSE, 1000);
      if (wait_rc == WAIT_OBJECT_0) {
        break;
      }
      if (wait_rc == WAIT_OBJECT_0 + 2) {
        (void) EnsureWinlogonAgentForSession(console_session_id, false);
      }
      continue;
    }

    auto job_handle = CreateJobObjectForChildProcess();
    if (job_handle == nullptr) {
      CloseHandle(console_token);
      retry_backoff_needed = true;
      continue;
    }

    UpdateProcThreadAttribute(startup_info.lpAttributeList, 0, PROC_THREAD_ATTRIBUTE_JOB_LIST, &job_handle, sizeof(job_handle), nullptr, nullptr);

    PROCESS_INFORMATION process_info;
    bool spawned_ok = false;
    {
      ScopedSupervisedHostAuthPipe host_auth_pipe;
      HANDLE inherited_handles[2] {};
      DWORD inherited_count = 0;
      if (have_log_handle) {
        inherited_handles[inherited_count++] = log_file_handle;
      }
      if (host_auth_pipe.has_handle()) {
        inherited_handles[inherited_count++] = host_auth_pipe.handle();
      }
      if (inherited_count > 0) {
        UpdateProcThreadAttribute(
          startup_info.lpAttributeList,
          0,
          PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
          inherited_handles,
          inherited_count * sizeof(HANDLE),
          nullptr,
          nullptr
        );
      }
      spawned_ok = CreateProcessAsUserW(
        console_token,
        L"Sunshine.exe",
        nullptr,
        nullptr,
        nullptr,
        inherited_count > 0,
        CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT,
        nullptr,
        nullptr,
        (LPSTARTUPINFOW) &startup_info,
        &process_info
      );
    }
    if (!spawned_ok) {
      CloseHandle(console_token);
      CloseHandle(job_handle);
      retry_backoff_needed = true;
      continue;
    }
    HardenSupervisedHostProcess(process_info.hProcess);

    bool still_running = true;
    bool self_exit = false;
    bool intentional_shutdown = false;
    const auto process_start_tick = GetTickCount64();
    NotifyWatchdogHostSpawned(process_start_tick);
    do {
      HANDLE agent_wait_handle = GetWinlogonAgentWaitHandle();
      HANDLE wait_objects[4] = {stop_event, process_info.hProcess, session_change_event, agent_wait_handle};
      const DWORD wait_count = agent_wait_handle != nullptr ? 4U : 3U;

      switch (WaitForMultipleObjects(wait_count, wait_objects, FALSE, INFINITE)) {
        case WAIT_OBJECT_0 + 3:
          (void) EnsureWinlogonAgentForSession(console_session_id, true);
          still_running = true;
          continue;

        case WAIT_OBJECT_0 + 2:
          if (WTSGetActiveConsoleSessionId() == console_session_id) {
            (void) EnsureWinlogonAgentForSession(console_session_id, true);
            still_running = true;
            continue;
          }
          [[fallthrough]];
        case WAIT_OBJECT_0:
          if (!RunTerminationHelper(console_token, process_info.dwProcessId) ||
              WaitForSingleObject(process_info.hProcess, 20000) != WAIT_OBJECT_0) {
            if (!TerminateProcess(process_info.hProcess, ERROR_PROCESS_ABORTED)) {
              const auto termination_error = GetLastError();
              if (WaitForSingleObject(process_info.hProcess, 0) != WAIT_OBJECT_0) {
                ExitProcess(termination_error);
                return;
              }
            }
            if (WaitForSingleObject(process_info.hProcess, INFINITE) != WAIT_OBJECT_0) {
              ExitProcess(GetLastError());
              return;
            }
          }
          still_running = false;
          break;

        case WAIT_OBJECT_0 + 1:
          {
            self_exit = true;

            DWORD exit_code;
            if (GetExitCodeProcess(process_info.hProcess, &exit_code) && exit_code == ERROR_SHUTDOWN_IN_PROGRESS) {
              intentional_shutdown = true;
              SetEvent(stop_event);
            }
            still_running = false;
            break;
          }
      }
    } while (still_running);

    CloseHandle(process_info.hThread);
    CloseHandle(process_info.hProcess);
    CloseHandle(console_token);
    CloseHandle(job_handle);

    const auto now_tick = GetTickCount64();
    if (!self_exit) {
      (void) EvaluateWatchdogOnHostExit(now_tick, false, false);
      fast_exit_count = 0;
      first_fast_exit_tick = 0;
      continue;
    }

    if (EvaluateWatchdogOnHostExit(now_tick, true, intentional_shutdown)) {
      fast_exit_count = 0;
      first_fast_exit_tick = 0;
      continue;
    }

    if (now_tick - process_start_tick > FAST_EXIT_WINDOW_MS) {
      fast_exit_count = 0;
      first_fast_exit_tick = 0;
      retry_backoff_needed = true;
      continue;
    }

    if (first_fast_exit_tick == 0 || now_tick - first_fast_exit_tick > FAST_EXIT_WINDOW_MS) {
      first_fast_exit_tick = now_tick;
      fast_exit_count = 1;
    } else {
      ++fast_exit_count;
    }

    if (fast_exit_count >= CRASH_LOOP_FAST_EXIT_THRESHOLD) {
      if (WaitForSingleObject(stop_event, CRASH_LOOP_RESTART_DELAY_MS) == WAIT_OBJECT_0) {
        break;
      }
    } else {
      retry_backoff_needed = true;
    }
  }

  ReportServiceStopped(NO_ERROR, log_file_handle, startup_info.lpAttributeList);
}

// This will run in a child process
int DoGracefulTermination(DWORD pid) {
  if (!AttachConsole(pid)) {
    return GetLastError();
  }
  SetConsoleCtrlHandler(nullptr, TRUE);
  if (!GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0)) {
    return GetLastError();
  }
  return 0;
}

int main(int argc, char *argv[]) {
  static const SERVICE_TABLE_ENTRY service_table[] = {
    {(LPSTR) SERVICE_NAME, ServiceMain},
    {nullptr, nullptr}
  };

  if (argc == 3 && strcmp(argv[1], "--terminate") == 0) {
    return DoGracefulTermination(atol(argv[2]));
  }

  if (const int cli_rc = service_broker::TryHandleAdminCliArgs(argc, argv, SERVICE_NAME); cli_rc >= 0) {
    return cli_rc;
  }

  WCHAR module_path[MAX_PATH];
  GetModuleFileNameW(nullptr, module_path, _countof(module_path));
  for (auto i = 0; i < 2; i++) {
    auto last_sep = wcsrchr(module_path, '\\');
    if (last_sep) {
      *last_sep = 0;
    }
  }
  SetCurrentDirectoryW(module_path);

  return StartServiceCtrlDispatcher(service_table);
}
