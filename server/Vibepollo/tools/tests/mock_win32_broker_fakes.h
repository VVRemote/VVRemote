/**
 * @file tools/tests/mock_win32_broker_fakes.h
 * @brief Deterministic Linux C++23 fake Win32/SCM/NPFS/UIPI kernel boundary for `test_winlogon_uipi_broker.py` (< 520 lines).
 */
#pragma once

#include <unordered_map>

bool g_mock_secure_desktop = false;
bool g_mock_pointer_only_frame = false;
uint32_t g_mock_duplicate_output_calls = 0;
uint32_t g_mock_dxgi_output_count = 1;

namespace {
  struct AnonPipeChannel {
    std::deque<uint8_t> bytes;
    bool read_closed = false;
    bool write_closed = false;
  };

  struct MockProcessRecord {
    DWORD pid = 0;
    DWORD session_id = 1;
    std::wstring exe_name;
    std::wstring full_path;
    bool alive = true;
    bool exits_on_close_or_esc = true;
    uint64_t created = 101;
  };

  struct MockState {
    DWORD last_err = 0;
    bool is_admin_caller = false, service_installed = true;
    DWORD service_start_type = SERVICE_DEMAND_START, service_state = SERVICE_STOPPED;
    uint32_t open_scm_calls = 0, start_service_calls = 0, runas_uac_calls = 0, dacl_applied_calls = 0;
    bool has_logged_in_user = true, logged_in_user_split_admin = true;
    bool deny_global_host_event = false, session1_local_host_event_created = false, impersonating_user = false;
    uint32_t impersonate_calls = 0, revert_calls = 0, system_stop_sddl_checks = 0;
    uint32_t anti_same_uid_sddl_checks = 0, service_owner_sddl_checks = 0, kernel_object_security_calls = 0, process_mitigation_calls = 0;
    uint32_t restricted_token_calls = 0, medium_il_clamped_calls = 0;
    uint32_t fg_pid = 100, hit_pid = 100;
    uint32_t pid_100_rid = 0x2000U, pid_200_rid = 0x3000U, pid_228_rid = 0x3000U;
    bool pid_100_uiaccess = false, pid_200_uiaccess = false, broker_pipe_available = true;
    uint8_t broker_resp_on_winlogon = 0;
    bool deny_stop_event_create = false, force_broker_dup_error = false, block_local_sendinput_uipi = false;
    bool deny_next_first_pipe_instance = false, caller_is_system_agent = false;
    uint32_t create_named_pipe_calls = 0, disconnect_named_pipe_calls = 0, agent_connect_budget = 0;
    uint32_t create_file_pipe_probes = 0;
    uint64_t expected_client_auth_secret = 0ULL;
    std::atomic<uint32_t> open_input_desktop_calls {0}, broker_injected_inputs {0}, broker_injected_pointers {0};
    std::atomic<uint32_t> direct_sendinput_calls {0}, window_from_point_calls {0}, open_process_calls {0};
    std::atomic<uint32_t> get_cursor_pos_calls {0}, get_window_tid_calls {0}, cancel_io_ex_calls {0};
    std::atomic<uint32_t> vram_sleep_ms {0};
    uint64_t server_tex_generation = 10;
    uint32_t duplicate_handle_emits = 0, duplicate_close_source_calls = 0;
    DWORD agent_exit_code = STILL_ACTIVE;
    bool agent_honors_graceful_stop = true;
    std::atomic<bool> graceful_stop_signaled {false};
    uint32_t agent_spawn_calls = 0, agent_terminate_calls = 0, clipboard_fail_budget = 0;
    std::wstring last_spawned_agent_auth_env;
    std::wstring last_spawned_agent_cmdline;
    std::wstring mock_agent_module_path = L"C:\\PROGRA~1\\Vibepollo\\tools\\vibepollo_winlogon_agent.exe";
    std::wstring mock_client_image_path = L"C:\\PROGRA~1\\Vibepollo\\vibepollo.exe";
    POINT cursor_pt {500, 500};
    std::mutex batch_rec_mu;
    std::vector<uint32_t> input_batch_sizes;
    std::vector<DWORD> wire_write_lengths;
    std::deque<uint8_t> loopback_wire_bytes;
    std::deque<uint8_t> loopback_resp_bytes;
    bool route_loopback_writes_to_resp = false;
    platf::winlogon_broker::WirePointerRecord last_pointer_rec {};
    std::vector<INPUT> captured_sendinputs;
    std::unordered_map<std::wstring, std::wstring> env_vars;
    uintptr_t next_anon_pipe_id = 0xA100U;
    std::unordered_map<uintptr_t, std::shared_ptr<AnonPipeChannel>> anon_read_handles;
    std::unordered_map<uintptr_t, std::shared_ptr<AnonPipeChannel>> anon_write_handles;
    std::vector<MockProcessRecord> uac_processes;
    std::size_t snapshot_cursor = 0;
    uint32_t uac_terminate_calls = 0;
    bool desktop_return_pending = false;
    bool deny_desktop_query = false;
    bool reject_process_times = false;
    bool broker_still_secure = false;
    bool lose_prompt_reply = false;
    uint32_t uac_wm_close_calls = 0;
    uint32_t delayed_pipe_ready_probes = 0;
  } g_mock;

  struct FakeSid { UCHAR count = 1; DWORD rid = 0x2000U; };
  FakeSid g_sid_self {1, 0x2000U}, g_sid_100 {1, 0x2000U}, g_sid_200 {1, 0x3000U}, g_sid_228 {1, 0x3000U};
  std::atomic<ULONGLONG> g_fake_tick {10000ULL};
  bool g_advance_tick_on_read = true;
  thread_local platf::winlogon_broker::BrokerRequestPacket tl_last_req {};
  const HANDLE kInputPipeHandle = reinterpret_cast<HANDLE>(701);
  const HANDLE kVramPipeHandle = reinterpret_cast<HANDLE>(702);
  const HANDLE kLoopbackPipeHandle = reinterpret_cast<HANDLE>(703);
  const HANDLE kPendingIdlePipeHandle = reinterpret_cast<HANDLE>(704);
  const HANDLE kFileMetaAgentHandle = reinterpret_cast<HANDLE>(705);
  const HANDLE kFileMetaClientHandle = reinterpret_cast<HANDLE>(706);
  const HANDLE kGracefulStopEventHandle = reinterpret_cast<HANDLE>(56);
  const HANDLE kOverlappedIoEventHandle = reinterpret_cast<HANDLE>(57);

  BOOL WINAPI FakeSetProcessMitigationPolicy(int, const void *, SIZE_T cb) {
    assert(cb == sizeof(DWORD));
    ++g_mock.process_mitigation_calls;
    return TRUE;
  }
  BOOLEAN WINAPI FakeRtlGenRandom(PVOID out, ULONG len) {
    auto *p = static_cast<uint8_t *>(out);
    for (ULONG i = 0; i < len; ++i) p[i] = static_cast<uint8_t>(0x5AU ^ (i * 19U));
    return 1;
  }
}

DWORD GetLastError() { return g_mock.last_err; }
ULONGLONG GetTickCount64() { return g_advance_tick_on_read ? (g_fake_tick.fetch_add(50ULL) + 50ULL) : g_fake_tick.load(); }
BOOL QueryPerformanceCounter(LARGE_INTEGER *out) { out->QuadPart = 123456; return TRUE; }
void Sleep(DWORD) {}
DWORD GetCurrentProcessId() { return 777; }
HANDLE GetCurrentProcess() { return reinterpret_cast<HANDLE>(777); }
BOOL ProcessIdToSessionId(DWORD pid, DWORD *out) {
  for (const auto &p : g_mock.uac_processes) {
    if (p.pid == pid) {
      *out = p.session_id;
      return TRUE;
    }
  }
  *out = 1;
  return TRUE;
}
DWORD WTSGetActiveConsoleSessionId() { return 1; }
BOOL CloseHandle(HANDLE h) {
  const uintptr_t id = reinterpret_cast<uintptr_t>(h);
  if (auto it = g_mock.anon_read_handles.find(id); it != g_mock.anon_read_handles.end()) {
    it->second->read_closed = true;
    g_mock.anon_read_handles.erase(it);
  } else if (auto wit = g_mock.anon_write_handles.find(id); wit != g_mock.anon_write_handles.end()) {
    wit->second->write_closed = true;
    g_mock.anon_write_handles.erase(wit);
  }
  return TRUE;
}
BOOL SetKernelObjectSecurity(HANDLE proc, SECURITY_INFORMATION info, PSECURITY_DESCRIPTOR sd) {
  assert(
    proc != nullptr && sd != nullptr &&
    (info == DACL_SECURITY_INFORMATION || info == (OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION))
  );
  ++g_mock.kernel_object_security_calls;
  return TRUE;
}
BOOL CreatePipe(HANDLE *hReadPipe, HANDLE *hWritePipe, SECURITY_ATTRIBUTES *sa, DWORD) {
  assert(hReadPipe != nullptr && hWritePipe != nullptr);
  assert(sa != nullptr && sa->bInheritHandle == TRUE);
  auto ch = std::make_shared<AnonPipeChannel>();
  const uintptr_t rid = g_mock.next_anon_pipe_id++;
  const uintptr_t wid = g_mock.next_anon_pipe_id++;
  g_mock.anon_read_handles[rid] = ch;
  g_mock.anon_write_handles[wid] = ch;
  *hReadPipe = reinterpret_cast<HANDLE>(rid);
  *hWritePipe = reinterpret_cast<HANDLE>(wid);
  return TRUE;
}
DWORD GetEnvironmentVariableW(LPCWSTR lpName, LPWSTR lpBuffer, DWORD nSize) {
  if (!lpName) return 0;
  auto it = g_mock.env_vars.find(lpName);
  if (it == g_mock.env_vars.end()) {
    g_mock.last_err = 203;
    return 0;
  }
  if (!lpBuffer || nSize <= it->second.size()) {
    return static_cast<DWORD>(it->second.size() + 1);
  }
  std::wcscpy(lpBuffer, it->second.c_str());
  return static_cast<DWORD>(it->second.size());
}
BOOL SetEnvironmentVariableW(LPCWSTR lpName, LPCWSTR lpValue) {
  if (!lpName) return FALSE;
  if (!lpValue) g_mock.env_vars.erase(lpName);
  else g_mock.env_vars[lpName] = lpValue;
  return TRUE;
}
BOOL DuplicateHandle(HANDLE, HANDLE src_h, HANDLE, HANDLE *out, DWORD, BOOL, DWORD opts) {
  if ((opts & DUPLICATE_CLOSE_SOURCE) != 0) { ++g_mock.duplicate_close_source_calls; return TRUE; }
  if (out) *out = src_h ? src_h : reinterpret_cast<HANDLE>(0x6601);
  return TRUE;
}
void LocalFree(void *) {}
DWORD GetModuleFileNameW(HMODULE, LPWSTR buf, DWORD) {
  std::wcscpy(buf, g_mock.mock_agent_module_path.c_str());
  return static_cast<DWORD>(std::wcslen(buf));
}
DWORD GetFullPathNameW(LPCWSTR raw, DWORD cap, LPWSTR buf, LPWSTR *) {
  const std::size_t n = std::wcslen(raw);
  if (n + 1 > cap) return 0;
  std::wcscpy(buf, raw);
  return static_cast<DWORD>(n);
}
DWORD GetLongPathNameW(LPCWSTR raw, LPWSTR buf, DWORD cap) {
  std::wstring s(raw ? raw : L"");
  if (const auto pos = s.find(L"PROGRA~1"); pos != std::wstring::npos) s.replace(pos, 8, L"Program Files");
  if (s.size() + 1 > cap) return 0;
  std::wcscpy(buf, s.c_str());
  return static_cast<DWORD>(s.size());
}
DWORD GetFinalPathNameByHandleW(HANDLE fh, LPWSTR buf, DWORD cap, DWORD) {
  std::wstring src = (fh == kFileMetaAgentHandle) ? g_mock.mock_agent_module_path
                   : (fh == kFileMetaClientHandle) ? g_mock.mock_client_image_path : L"";
  if (src.empty()) return 0;
  if (const auto pos = src.find(L"\\scoop\\apps\\vibepollo\\current\\"); pos != std::wstring::npos) {
    src.replace(pos, 30, L"\\scoop\\apps\\vibepollo\\0.3.0\\");
  }
  if (const auto p2 = src.find(L"PROGRA~1"); p2 != std::wstring::npos) src.replace(p2, 8, L"Program Files");
  const std::wstring verbatim = L"\\\\?\\" + src;
  if (verbatim.size() + 1 > cap) return 0;
  std::wcscpy(buf, verbatim.c_str());
  return static_cast<DWORD>(verbatim.size());
}
HMODULE GetModuleHandleW(LPCWSTR) { return reinterpret_cast<HMODULE>(1); }
void *GetProcAddress(HMODULE, const char *sym) {
  if (sym && std::strcmp(sym, "SetProcessMitigationPolicy") == 0) {
    return reinterpret_cast<void *>(&FakeSetProcessMitigationPolicy);
  }
  if (sym && std::strcmp(sym, "SystemFunction036") == 0) {
    return reinterpret_cast<void *>(&FakeRtlGenRandom);
  }
  return nullptr;
}
DWORD GetFileAttributesW(LPCWSTR) { return 0x20U; }
DWORD WaitForSingleObject(HANDLE h, DWORD) {
  if (h == kGracefulStopEventHandle) return g_mock.graceful_stop_signaled.load(std::memory_order_acquire) ? WAIT_OBJECT_0 : WAIT_TIMEOUT;
  if (h == reinterpret_cast<HANDLE>(901)) return (g_mock.agent_exit_code == STILL_ACTIVE) ? WAIT_TIMEOUT : WAIT_OBJECT_0;
  const uintptr_t hid = reinterpret_cast<uintptr_t>(h);
  for (const auto &p : g_mock.uac_processes) {
    if (p.pid == hid) return p.alive ? WAIT_TIMEOUT : WAIT_OBJECT_0;
  }
  return WAIT_OBJECT_0;
}
DWORD WaitForMultipleObjects(DWORD cnt, const HANDLE *hs, BOOL, DWORD) {
  while (true) {
    for (DWORD i = 0; i < cnt; ++i) {
      if (hs[i] == kGracefulStopEventHandle && g_mock.graceful_stop_signaled.load(std::memory_order_acquire)) {
        return WAIT_OBJECT_0 + i;
      }
    }
    std::this_thread::sleep_for(std::chrono::milliseconds(1));
  }
}
BOOL GetExitCodeProcess(HANDLE h, DWORD *out) { *out = (h == reinterpret_cast<HANDLE>(901)) ? g_mock.agent_exit_code : 0; return TRUE; }
HANDLE CreateEventW(SECURITY_ATTRIBUTES *sa, BOOL, BOOL init_state, LPCWSTR name) {
  if (!name) return kOverlappedIoEventHandle;
  if (std::wcsstr(name, L"VibepolloAgentGracefulStop_v3_") != nullptr) {
    if (g_mock.deny_stop_event_create) { g_mock.last_err = ERROR_ACCESS_DENIED; return nullptr; }
    assert(sa != nullptr && sa->lpSecurityDescriptor != nullptr);
    g_mock.graceful_stop_signaled.store(init_state != FALSE, std::memory_order_release);
    return kGracefulStopEventHandle;
  }
  if (std::wcsncmp(name, L"Global\\VibepolloActiveUserHost_", 31) == 0 && g_mock.deny_global_host_event) {
    g_mock.last_err = ERROR_ACCESS_DENIED;
    return nullptr;
  }
  if (std::wcsncmp(name, L"Local\\VibepolloActiveUserHost_S1", 32) == 0) {
    g_mock.session1_local_host_event_created = true;
  }
  return reinterpret_cast<HANDLE>(55);
}
HANDLE OpenEventW(DWORD, BOOL, LPCWSTR name) {
  if (!name) return nullptr;
  if (std::wcscmp(name, L"Local\\VibepolloActiveUserHost_S1") == 0 &&
      g_mock.session1_local_host_event_created && g_mock.impersonating_user) {
    return reinterpret_cast<HANDLE>(58);
  }
  return nullptr;
}
BOOL SetEvent(HANDLE h) {
  if (h == kGracefulStopEventHandle) {
    g_mock.graceful_stop_signaled.store(true, std::memory_order_release);
    if (g_mock.agent_honors_graceful_stop) g_mock.agent_exit_code = 0;
  }
  return TRUE;
}
BOOL ResetEvent(HANDLE h) {
  if (h == kGracefulStopEventHandle) g_mock.graceful_stop_signaled.store(false, std::memory_order_release);
  return TRUE;
}
BOOL ImpersonateLoggedOnUser(HANDLE) { ++g_mock.impersonate_calls; g_mock.impersonating_user = true; return TRUE; }
BOOL RevertToSelf() { ++g_mock.revert_calls; g_mock.impersonating_user = false; return TRUE; }

SC_HANDLE OpenSCManagerW(LPCWSTR, LPCWSTR, DWORD access) {
  ++g_mock.open_scm_calls;
  if ((access & SC_MANAGER_CREATE_SERVICE) != 0 && !g_mock.is_admin_caller) { g_mock.last_err = ERROR_ACCESS_DENIED; return nullptr; }
  return reinterpret_cast<SC_HANDLE>(1);
}
SC_HANDLE OpenServiceW(SC_HANDLE, LPCWSTR, DWORD access) {
  if (!g_mock.service_installed) { g_mock.last_err = ERROR_SERVICE_DOES_NOT_EXIST; return nullptr; }
  if ((access & (SERVICE_CHANGE_CONFIG | WRITE_DAC | DELETE)) != 0 && !g_mock.is_admin_caller) { g_mock.last_err = ERROR_ACCESS_DENIED; return nullptr; }
  return reinterpret_cast<SC_HANDLE>(2);
}
SC_HANDLE CreateServiceW(SC_HANDLE, LPCWSTR, LPCWSTR, DWORD, DWORD, DWORD st, DWORD, LPCWSTR, LPCWSTR, DWORD *, LPCWSTR, LPCWSTR, LPCWSTR) {
  g_mock.service_installed = true; g_mock.service_start_type = st; return reinterpret_cast<SC_HANDLE>(2);
}
BOOL CloseServiceHandle(SC_HANDLE) { return TRUE; }
BOOL QueryServiceStatus(SC_HANDLE, SERVICE_STATUS *st) { st->dwCurrentState = g_mock.service_state; return TRUE; }
BOOL StartServiceW(SC_HANDLE, DWORD, LPCWSTR *) { ++g_mock.start_service_calls; g_mock.service_state = SERVICE_RUNNING; return TRUE; }
BOOL ControlService(SC_HANDLE, DWORD, SERVICE_STATUS *) { g_mock.service_state = SERVICE_STOPPED; return TRUE; }
BOOL DeleteService(SC_HANDLE) { g_mock.service_installed = false; return TRUE; }
BOOL QueryServiceConfigW(SC_HANDLE, QUERY_SERVICE_CONFIGW *cfg, DWORD cb, DWORD *needed) {
  *needed = sizeof(QUERY_SERVICE_CONFIGW);
  if (!cfg || cb < sizeof(QUERY_SERVICE_CONFIGW)) { g_mock.last_err = ERROR_INSUFFICIENT_BUFFER; return FALSE; }
  cfg->dwStartType = g_mock.service_start_type;
  return TRUE;
}
BOOL ChangeServiceConfigW(SC_HANDLE, DWORD, DWORD st, DWORD, LPCWSTR, LPCWSTR, DWORD *, LPCWSTR, LPCWSTR, LPCWSTR, LPCWSTR) {
  g_mock.service_start_type = st; return TRUE;
}
BOOL SetServiceObjectSecurity(SC_HANDLE, SECURITY_INFORMATION, PSECURITY_DESCRIPTOR) { ++g_mock.dacl_applied_calls; return TRUE; }

BOOL ShellExecuteExW(SHELLEXECUTEINFOW *sei) {
  assert(std::wcscmp(sei->lpVerb, L"runas") == 0);
  ++g_mock.runas_uac_calls;
  const bool prev = g_mock.is_admin_caller;
  g_mock.is_admin_caller = true;
  char arg_buf[64] {};
  std::strcpy(arg_buf, (std::wcsstr(sei->lpParameters, L"=auto") != nullptr) ? "--set-autostart=auto" : "--set-autostart=manual");
  char exe_name[] = "sunshinesvc.exe";
  char *argv[] = {exe_name, arg_buf};
  assert(service_broker::TryHandleAdminCliArgs(2, argv, "ApolloService") == 0);
  g_mock.is_admin_caller = prev;
  sei->hProcess = reinterpret_cast<HANDLE>(99);
  return TRUE;
}

HANDLE OpenProcess(DWORD, BOOL, DWORD pid) { ++g_mock.open_process_calls; return reinterpret_cast<HANDLE>(static_cast<uintptr_t>(pid)); }
BOOL OpenProcessToken(HANDLE proc, DWORD, HANDLE *tok) { *tok = proc; return TRUE; }
BOOL WTSQueryUserToken(ULONG, HANDLE *phToken) {
  if (!g_mock.has_logged_in_user) { g_mock.last_err = 1008; return FALSE; }
  *phToken = reinterpret_cast<HANDLE>(801);
  return TRUE;
}
BOOL GetTokenInformation(HANDLE tok, TOKEN_INFORMATION_CLASS cls, void *buf, DWORD, DWORD *ret_len) {
  const uintptr_t id = reinterpret_cast<uintptr_t>(tok);
  if (cls == TokenElevationType) {
    *static_cast<TOKEN_ELEVATION_TYPE *>(buf) = g_mock.logged_in_user_split_admin ? TokenElevationTypeFull : TokenElevationTypeDefault;
    *ret_len = sizeof(TOKEN_ELEVATION_TYPE); return TRUE;
  }
  if (cls == TokenLinkedToken) {
    static_cast<TOKEN_LINKED_TOKEN *>(buf)->LinkedToken = reinterpret_cast<HANDLE>(802);
    *ret_len = sizeof(TOKEN_LINKED_TOKEN); return TRUE;
  }
  if (cls == TokenIntegrityLevel) {
    auto *tml = static_cast<TOKEN_MANDATORY_LABEL *>(buf);
    g_sid_100.rid = g_mock.pid_100_rid; g_sid_200.rid = g_mock.pid_200_rid; g_sid_228.rid = g_mock.pid_228_rid;
    tml->Label.Sid = (id == 777) ? static_cast<PSID>(&g_sid_self)
                   : (id == 200) ? static_cast<PSID>(&g_sid_200)
                   : (id == 228) ? static_cast<PSID>(&g_sid_228) : static_cast<PSID>(&g_sid_100);
    *ret_len = sizeof(TOKEN_MANDATORY_LABEL); return TRUE;
  }
  if (cls == TokenUIAccess) {
    *static_cast<DWORD *>(buf) = (id == 200) ? (g_mock.pid_200_uiaccess ? 1U : 0U) : (id == 100) ? (g_mock.pid_100_uiaccess ? 1U : 0U) : 0U;
    *ret_len = sizeof(DWORD); return TRUE;
  }
  return FALSE;
}
BOOL SetTokenInformation(HANDLE, TOKEN_INFORMATION_CLASS cls, void *, DWORD) { if (cls == TokenIntegrityLevel) ++g_mock.medium_il_clamped_calls; return TRUE; }
BOOL DuplicateTokenEx(HANDLE src, DWORD, SECURITY_ATTRIBUTES *, SECURITY_IMPERSONATION_LEVEL, TOKEN_TYPE, HANDLE *out) { *out = src; return TRUE; }
BOOL CreateRestrictedToken(HANDLE, DWORD, DWORD, SID_AND_ATTRIBUTES *, DWORD priv_cnt, LUID_AND_ATTRIBUTES *, DWORD, SID_AND_ATTRIBUTES *, HANDLE *out) {
  ++g_mock.restricted_token_calls;
  assert(priv_cnt == platf::winlogon_broker::kStrippedHostPrivilegesW.size());
  *out = reinterpret_cast<HANDLE>(803); return TRUE;
}
BOOL CreateWellKnownSid(WELL_KNOWN_SID_TYPE, PSID, PSID, DWORD *) { return TRUE; }
BOOL LookupPrivilegeValueW(LPCWSTR, LPCWSTR, LUID *out) { out->LowPart = 1; out->HighPart = 0; return TRUE; }
BOOL IsValidSid(PSID s) { return s != nullptr; }
UCHAR *GetSidSubAuthorityCount(PSID s) { return &static_cast<FakeSid *>(s)->count; }
DWORD *GetSidSubAuthority(PSID s, DWORD) { return &static_cast<FakeSid *>(s)->rid; }
DWORD GetLengthSid(PSID) { return sizeof(FakeSid); }
BOOL ConvertStringSecurityDescriptorToSecurityDescriptorW(LPCWSTR sddl, DWORD, PSECURITY_DESCRIPTOR *out, ULONG *) {
  if (sddl && std::wcscmp(sddl, L"O:SYG:SYD:P(A;;GA;;;SY)") == 0) ++g_mock.system_stop_sddl_checks;
  if (sddl && std::wcscmp(sddl, L"D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x1000;;;OW)(A;;0x1000;;;IU)") == 0) ++g_mock.anti_same_uid_sddl_checks;
  if (sddl && std::wcscmp(sddl, L"O:SYD:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x1000;;;OW)(A;;0x1000;;;IU)") == 0) ++g_mock.service_owner_sddl_checks;
  *out = reinterpret_cast<PSECURITY_DESCRIPTOR>(1);
  return TRUE;
}
BOOL ConvertStringSidToSidW(LPCWSTR, PSID *out) { *out = &g_sid_self; return TRUE; }

HANDLE CreateJobObjectW(SECURITY_ATTRIBUTES *, LPCWSTR) { return reinterpret_cast<HANDLE>(900); }
BOOL SetInformationJobObject(HANDLE, JOBOBJECTINFOCLASS, void *, DWORD) { return TRUE; }
BOOL CreateProcessAsUserW(HANDLE, LPCWSTR, LPWSTR cmdline, SECURITY_ATTRIBUTES *, SECURITY_ATTRIBUTES *, BOOL inherit, DWORD, void *, LPCWSTR, STARTUPINFOW *, PROCESS_INFORMATION *pi) {
  ++g_mock.agent_spawn_calls; g_mock.agent_exit_code = STILL_ACTIVE;
  g_mock.last_spawned_agent_cmdline = cmdline ? cmdline : L"";
  auto it = g_mock.env_vars.find(platf::winlogon_broker::kAuthSecretOneTimePipeEnvW);
  if (it != g_mock.env_vars.end()) {
    assert(inherit == TRUE && "One-time anonymous auth pipe spawn MUST enable bInheritHandles!");
    g_mock.last_spawned_agent_auth_env = it->second;
  } else {
    g_mock.last_spawned_agent_auth_env.clear();
  }
  pi->hProcess = reinterpret_cast<HANDLE>(901); pi->hThread = reinterpret_cast<HANDLE>(902); pi->dwProcessId = 901;
  return TRUE;
}
BOOL AssignProcessToJobObject(HANDLE, HANDLE) { return TRUE; }
DWORD ResumeThread(HANDLE) { return 1; }
BOOL TerminateProcess(HANDLE h, UINT code) {
  const uintptr_t hid = reinterpret_cast<uintptr_t>(h);
  for (auto &p : g_mock.uac_processes) {
    if (p.pid == hid) {
      assert(code == ERROR_CANCELLED);
      p.alive = false;
      ++g_mock.uac_terminate_calls;
      g_mock_secure_desktop = false;
      return TRUE;
    }
  }
  ++g_mock.agent_terminate_calls;
  g_mock.agent_exit_code = 0;
  return TRUE;
}

HANDLE CreateNamedPipeW(LPCWSTR, DWORD open_mode, DWORD, DWORD, DWORD, DWORD, DWORD, SECURITY_ATTRIBUTES *) {
  assert((open_mode & FILE_FLAG_FIRST_PIPE_INSTANCE) != 0 && (open_mode & FILE_FLAG_OVERLAPPED) != 0);
  ++g_mock.create_named_pipe_calls;
  if (g_mock.deny_next_first_pipe_instance) {
    g_mock.deny_next_first_pipe_instance = false;
    g_mock.last_err = ERROR_ACCESS_DENIED;
    return INVALID_HANDLE_VALUE;
  }
  return kLoopbackPipeHandle;
}
BOOL ConnectNamedPipe(HANDLE, OVERLAPPED *ov) {
  assert(ov != nullptr && ov->hEvent != nullptr);
  if (g_mock.agent_connect_budget > 0) {
    --g_mock.agent_connect_budget;
    if (g_mock.agent_connect_budget == 0) SetEvent(kGracefulStopEventHandle);
    g_mock.last_err = ERROR_PIPE_CONNECTED;
    return FALSE;
  }
  g_mock.last_err = ERROR_ACCESS_DENIED;
  return FALSE;
}
BOOL DisconnectNamedPipe(HANDLE) { ++g_mock.disconnect_named_pipe_calls; return TRUE; }
BOOL GetNamedPipeClientProcessId(HANDLE, ULONG *pid) { *pid = 777; return TRUE; }
BOOL QueryFullProcessImageNameW(HANDLE h, DWORD, LPWSTR buf, DWORD *len) {
  const uintptr_t hid = reinterpret_cast<uintptr_t>(h);
  for (const auto &p : g_mock.uac_processes) {
    if (p.pid == hid) {
      std::wcscpy(buf, p.full_path.c_str());
      *len = static_cast<DWORD>(std::wcslen(buf));
      return TRUE;
    }
  }
  std::wcscpy(buf, g_mock.mock_client_image_path.c_str()); *len = static_cast<DWORD>(std::wcslen(buf)); return TRUE;
}
HANDLE CreateFileW(LPCWSTR path, DWORD access, DWORD, SECURITY_ATTRIBUTES *, DWORD, DWORD flags, HANDLE) {
  if (access == 0 && (flags & FILE_FLAG_BACKUP_SEMANTICS) != 0) {
    if (std::wcscmp(path, g_mock.mock_agent_module_path.c_str()) == 0) return kFileMetaAgentHandle;
    if (std::wcscmp(path, g_mock.mock_client_image_path.c_str()) == 0) return kFileMetaClientHandle;
    return INVALID_HANDLE_VALUE;
  }
  ++g_mock.create_file_pipe_probes;
  if (g_mock.delayed_pipe_ready_probes > 0 && g_mock.service_state == SERVICE_RUNNING) {
    --g_mock.delayed_pipe_ready_probes;
    if (g_mock.delayed_pipe_ready_probes == 0) g_mock.broker_pipe_available = true;
  }
  if (!g_mock.broker_pipe_available) { g_mock.last_err = 2; return INVALID_HANDLE_VALUE; }
  wchar_t in_s1[96] {}, vr_s1[96] {};
  platf::winlogon_broker::format_broker_input_pipe_path(1, in_s1);
  platf::winlogon_broker::format_broker_vram_pipe_path(1, vr_s1);
  if (std::wcscmp(path, in_s1) == 0) return kInputPipeHandle;
  if (std::wcscmp(path, vr_s1) == 0) return kVramPipeHandle;
  return INVALID_HANDLE_VALUE;
}
BOOL WaitNamedPipeW(LPCWSTR, DWORD) { return g_mock.broker_pipe_available ? TRUE : FALSE; }
BOOL CancelIoEx(HANDLE, OVERLAPPED *) { g_mock.cancel_io_ex_calls.fetch_add(1); return TRUE; }
BOOL GetOverlappedResult(HANDLE, OVERLAPPED *ov, DWORD *transferred, BOOL) {
  if (ov && ov->Internal == 0 && ov->InternalHigh > 0) {
    if (transferred) *transferred = static_cast<DWORD>(ov->InternalHigh);
    return TRUE;
  }
  if (transferred) *transferred = 0;
  g_mock.last_err = ERROR_OPERATION_ABORTED;
  return FALSE;
}

BOOL WriteFile(HANDLE h, const void *buf, DWORD len, DWORD *written, OVERLAPPED *ov) {
  const uintptr_t hid = reinterpret_cast<uintptr_t>(h);
  if (auto wit = g_mock.anon_write_handles.find(hid); wit != g_mock.anon_write_handles.end()) {
    assert(ov == nullptr && written != nullptr);
    const auto *p = static_cast<const uint8_t *>(buf);
    wit->second->bytes.insert(wit->second->bytes.end(), p, p + len);
    *written = len;
    return TRUE;
  }
  if (h == kLoopbackPipeHandle) {
    assert(((ov == nullptr && written != nullptr) || (ov != nullptr && ov->hEvent != nullptr && written == nullptr)) &&
           "WriteFile must pass either (sync: written!=null, ov==null) or (OVERLAPPED: written==null, ov!=null)!");
    const auto *p = static_cast<const uint8_t *>(buf);
    auto &dst_q = g_mock.route_loopback_writes_to_resp ? g_mock.loopback_resp_bytes : g_mock.loopback_wire_bytes;
    dst_q.insert(dst_q.end(), p, p + len);
    if (written) *written = len;
    if (ov) { ov->Internal = 0; ov->InternalHigh = len; }
    return TRUE;
  }
  assert(ov == nullptr && "Client sync pipe MUST use lpOverlapped == nullptr!");
  assert(len >= platf::winlogon_broker::kBrokerRequestHeaderBytes && len <= sizeof(platf::winlogon_broker::BrokerRequestPacket));
  tl_last_req = {};
  std::memcpy(&tl_last_req, buf, len);
  std::size_t expected_payload = 0;
  assert(platf::winlogon_broker::wire_payload_byte_size(tl_last_req.op, tl_last_req.input_count, expected_payload));
  assert(len == platf::winlogon_broker::kBrokerRequestHeaderBytes + expected_payload);
  assert(tl_last_req.version == 3 &&
         tl_last_req.auth_tag == platf::winlogon_broker::compute_request_auth_tag(tl_last_req, 1, g_mock.expected_client_auth_secret));
  { std::lock_guard<std::mutex> lk(g_mock.batch_rec_mu); g_mock.wire_write_lengths.push_back(len); }
  if (tl_last_req.op == static_cast<uint16_t>(platf::winlogon_broker::BrokerOp::InjectInputBatch)) {
    assert(h == kInputPipeHandle);
    g_mock.broker_injected_inputs.fetch_add(tl_last_req.input_count);
    std::lock_guard<std::mutex> lk(g_mock.batch_rec_mu); g_mock.input_batch_sizes.push_back(tl_last_req.input_count);
  } else if (tl_last_req.op == static_cast<uint16_t>(platf::winlogon_broker::BrokerOp::InjectPointerBatch)) {
    assert(h == kInputPipeHandle);
    g_mock.broker_injected_pointers.fetch_add(tl_last_req.input_count);
    std::lock_guard<std::mutex> lk(g_mock.batch_rec_mu); g_mock.last_pointer_rec = tl_last_req.payload.pointers[0];
  } else if (tl_last_req.op == static_cast<uint16_t>(platf::winlogon_broker::BrokerOp::AcquireSharedFrame)) {
    assert(h == kVramPipeHandle);
  }
  *written = len; return TRUE;
}
BOOL ReadFile(HANDLE h, void *buf, DWORD len, DWORD *got, OVERLAPPED *ov) {
  const uintptr_t hid = reinterpret_cast<uintptr_t>(h);
  if (auto rit = g_mock.anon_read_handles.find(hid); rit != g_mock.anon_read_handles.end()) {
    assert(ov == nullptr && got != nullptr);
    const DWORD n = static_cast<DWORD>(std::min<std::size_t>(len, rit->second->bytes.size()));
    auto *dst = static_cast<uint8_t *>(buf);
    for (DWORD i = 0; i < n; ++i) {
      dst[i] = rit->second->bytes.front();
      rit->second->bytes.pop_front();
    }
    *got = n;
    return TRUE;
  }
  if (h == kPendingIdlePipeHandle) {
    assert(got == nullptr && ov != nullptr);
    ov->Internal = ERROR_IO_PENDING;
    ov->InternalHigh = 0;
    g_mock.last_err = ERROR_IO_PENDING;
    return FALSE;
  }
  if (h == kLoopbackPipeHandle) {
    assert(((ov == nullptr && got != nullptr) || (ov != nullptr && ov->hEvent != nullptr && got == nullptr)) &&
           "ReadFile must pass either (sync: got!=null, ov==null) or (OVERLAPPED: got==null, ov!=null)!");
    if (g_mock.loopback_wire_bytes.size() < len) {
      if (ov) { ov->Internal = ERROR_OPERATION_ABORTED; ov->InternalHigh = 0; }
      return FALSE;
    }
    auto *dst = static_cast<uint8_t *>(buf);
    for (DWORD i = 0; i < len; ++i) { dst[i] = g_mock.loopback_wire_bytes.front(); g_mock.loopback_wire_bytes.pop_front(); }
    if (got) *got = len;
    if (ov) { ov->Internal = 0; ov->InternalHigh = len; }
    return TRUE;
  }
  assert(len == sizeof(platf::winlogon_broker::BrokerResponsePacket));
  if (h == kVramPipeHandle && g_mock.vram_sleep_ms.load() > 0) {
    std::this_thread::sleep_for(std::chrono::milliseconds(g_mock.vram_sleep_ms.load()));
  }
  platf::winlogon_broker::BrokerResponsePacket resp {};
  resp.status = static_cast<uint16_t>(g_mock.force_broker_dup_error ? platf::winlogon_broker::BrokerStatus::DeviceOrDuplicationError : platf::winlogon_broker::BrokerStatus::Ok);
  resp.on_winlogon_desktop = g_mock_secure_desktop ? 1 : g_mock.broker_resp_on_winlogon;
  resp.cursor_x = resp.on_winlogon_desktop ? static_cast<int16_t>(g_mock.cursor_pt.x) : platf::winlogon_broker::kInvalidWinlogonCursorCoord;
  resp.cursor_y = resp.on_winlogon_desktop ? static_cast<int16_t>(g_mock.cursor_pt.y) : platf::winlogon_broker::kInvalidWinlogonCursorCoord;
  resp.injected_count = g_mock.force_broker_dup_error ? 0U : static_cast<uint16_t>(tl_last_req.input_count);
  if (tl_last_req.op == static_cast<uint16_t>(platf::winlogon_broker::BrokerOp::CancelUacPrompt)) {
    assert(tl_last_req.input_count == 0U);
    if (g_mock.lose_prompt_reply) {
      g_mock.lose_prompt_reply = false;
      return FALSE;
    }
    if (!g_mock.force_broker_dup_error) {
      g_mock_secure_desktop = false;
      resp.on_winlogon_desktop = 0;
      resp.injected_count = 0U;
    }
  }
  if (tl_last_req.op == static_cast<uint16_t>(platf::winlogon_broker::BrokerOp::InspectUacPrompt)) {
    resp.texture_generation = 530;
    resp.frame_id = 101;
  }
  if (g_mock.broker_still_secure) {
    resp.on_winlogon_desktop = 1;
    g_mock_secure_desktop = true;
  }
  resp.width = 2560; resp.height = 1440; resp.dxgi_format = DXGI_FORMAT_B8G8R8A8_UNORM;
  if (tl_last_req.op == static_cast<uint16_t>(platf::winlogon_broker::BrokerOp::AcquireSharedFrame)) {
    resp.texture_generation = static_cast<uint32_t>(g_mock.server_tex_generation);
    if (tl_last_req.client_known_generation != g_mock.server_tex_generation || tl_last_req.client_known_generation == 0) {
      ++g_mock.duplicate_handle_emits;
      resp.duplicated_nt_texture_handle = 0xCAFEULL + g_mock.duplicate_handle_emits;
    }
  }
  std::memcpy(buf, &resp, sizeof(resp)); *got = len; return TRUE;
}

HWND GetForegroundWindow() { return reinterpret_cast<HWND>(static_cast<uintptr_t>(g_mock.fg_pid)); }
HWND WindowFromPoint(POINT) { ++g_mock.window_from_point_calls; return reinterpret_cast<HWND>(static_cast<uintptr_t>(g_mock.hit_pid)); }
HWND GetAncestor(HWND h, UINT) { return h; }
DWORD GetWindowThreadProcessId(HWND h, DWORD *pid) {
  g_mock.get_window_tid_calls.fetch_add(1);
  if (pid) *pid = static_cast<DWORD>(reinterpret_cast<uintptr_t>(h));
  return 1;
}
int GetSystemMetrics(int idx) {
  if (idx == SM_CXSCREEN || idx == SM_CXVIRTUALSCREEN) return 1920;
  if (idx == SM_CYSCREEN || idx == SM_CYVIRTUALSCREEN) return 1080;
  return 0;
}
BOOL GetCursorPos(POINT *pt) { g_mock.get_cursor_pos_calls.fetch_add(1); *pt = g_mock.cursor_pt; return TRUE; }
UINT SendInput(UINT c, INPUT *ins, int) {
  if (!g_mock.caller_is_system_agent && (g_mock_secure_desktop || g_mock.block_local_sendinput_uipi)) return 0;
  g_mock.direct_sendinput_calls.fetch_add(c);
  std::lock_guard<std::mutex> lk(g_mock.batch_rec_mu);
  for (UINT i = 0; i < c; ++i) g_mock.captured_sendinputs.push_back(ins[i]);
  return c;
}
HKL GetKeyboardLayout(DWORD) { return nullptr; }
UINT MapVirtualKeyExW(UINT, UINT, HKL) { return 0; }
HDESK OpenInputDesktop(DWORD, BOOL, DWORD) { g_mock.open_input_desktop_calls.fetch_add(1); return (!g_mock.caller_is_system_agent && g_mock_secure_desktop) ? nullptr : reinterpret_cast<HDESK>(1); }
BOOL SetThreadDesktop(HDESK) { return TRUE; }
BOOL CloseDesktop(HDESK) { return TRUE; }
BOOL GetUserObjectInformationW(HANDLE, int, void *buf, DWORD, DWORD *) {
  if (g_mock.deny_desktop_query) return FALSE;
  std::wcscpy(static_cast<wchar_t *>(buf), g_mock_secure_desktop ? L"Winlogon" : L"Default"); return TRUE;
}
BOOL OpenClipboard(HWND) {
  if (g_mock.clipboard_fail_budget > 0) { --g_mock.clipboard_fail_budget; return FALSE; }
  return TRUE;
}
UINT GetSystemDirectoryW(LPWSTR buf, UINT cap) {
  constexpr wchar_t kSys[] = L"C:\\Windows\\System32";
  if (!buf || cap <= std::wcslen(kSys)) return 0;
  std::wcscpy(buf, kSys);
  return static_cast<UINT>(std::wcslen(kSys));
}
BOOL GetProcessTimes(HANDLE h, FILETIME *birth, FILETIME *, FILETIME *, FILETIME *) {
  if (g_mock.reject_process_times) return FALSE;
  for (const auto &p : g_mock.uac_processes) {
    if (p.pid != reinterpret_cast<uintptr_t>(h)) continue;
    *birth = {static_cast<DWORD>(p.created), static_cast<DWORD>(p.created >> 32)};
    return TRUE;
  }
  return FALSE;
}
BOOL PostMessageW(HWND h, UINT msg, WPARAM, LPARAM) {
  if (msg == WM_CLOSE) {
    ++g_mock.uac_wm_close_calls;
    const auto pid = static_cast<DWORD>(reinterpret_cast<uintptr_t>(h));
    for (auto &p : g_mock.uac_processes) {
      if (p.pid == pid && p.exits_on_close_or_esc) {
        p.alive = false;
        if (!g_mock.desktop_return_pending) g_mock_secure_desktop = false;
      }
    }
  }
  return TRUE;
}
BOOL EnumDesktopWindows(HDESK, WNDENUMPROC fn, LPARAM lp) {
  for (const auto &p : g_mock.uac_processes) {
    if (p.alive && !fn(reinterpret_cast<HWND>(static_cast<uintptr_t>(p.pid)), lp)) break;
  }
  return TRUE;
}
HANDLE CreateToolhelp32Snapshot(DWORD, DWORD) {
  g_mock.snapshot_cursor = 0;
  return reinterpret_cast<HANDLE>(0x7700);
}
BOOL Process32FirstW(HANDLE, PROCESSENTRY32W *pe) {
  if (!pe || g_mock.uac_processes.empty()) return FALSE;
  const auto &p = g_mock.uac_processes[0];
  pe->th32ProcessID = p.pid;
  wcsncpy_s(pe->szExeFile, p.exe_name.c_str(), _TRUNCATE);
  g_mock.snapshot_cursor = 1;
  return TRUE;
}
BOOL Process32NextW(HANDLE, PROCESSENTRY32W *pe) {
  if (!pe || g_mock.snapshot_cursor >= g_mock.uac_processes.size()) return FALSE;
  const auto &p = g_mock.uac_processes[g_mock.snapshot_cursor++];
  pe->th32ProcessID = p.pid;
  wcsncpy_s(pe->szExeFile, p.exe_name.c_str(), _TRUNCATE);
  return TRUE;
}
