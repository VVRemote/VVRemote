#!/usr/bin/env python3
"""Run the real service lifecycle against deterministic Windows API fakes.

No Windows SDK is needed: startup failures, graceful exit, delayed forced
termination, anti-same-UID process DACL hardening, 8s startup anti-brick
watchdog hooks, and Winlogon Agent crash self-healing (both service-launched
and manual-host modes without outer 3s double-sleep) must all preserve handle
and exclusive-log invariants.
Usage: python tools/tests/test_service_shutdown.py [path/to/sunshinesvc.cpp]
"""

import os
from pathlib import Path
import subprocess
import sys
import tempfile

source_path = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).resolve().parents[1] / "sunshinesvc.cpp"
source = source_path.read_text()
log_sec_path = source_path.parent / "service_log_security.h"
combined_source = source + (log_sec_path.read_text() if log_sec_path.exists() else "")

assert 'L"\\\\Vibepollo"' in combined_source and 'L"\\\\Logs"' in combined_source
assert 'L"O:SYG:SYD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"' in combined_source
assert "FILE_FLAG_OPEN_REPARSE_POINT" in combined_source
assert "CREATE_NEW" in combined_source
assert "GetTempPathW" not in combined_source
assert "open_null" in combined_source and "NUL" in combined_source
assert "sunshine-service-" in combined_source and "std::to_wstring(process_id)" in combined_source
assert "FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT" in combined_source
assert "const bool have_log_handle = log_file_handle != INVALID_HANDLE_VALUE;" in source
assert "if (log_file_handle == INVALID_HANDLE_VALUE)" not in source
assert "SetSecurityInfo(" not in combined_source
assert "SeTakeOwnershipPrivilege" not in combined_source
assert "Never take ownership of or rewrite an untrusted directory's DACL" in combined_source
assert "opened before such a rewrite retain their granted rename/mutation access" in combined_source
assert "MoveFileExW" in combined_source and 'L".untrusted-"' in combined_source
assert "HardenSupervisedHostProcess(process_info.hProcess)" in source
assert "ScopedSupervisedHostAuthPipe" in source
assert "StartupRollbackWatchdog" in source
assert "NotifyWatchdogHostSpawned(" in source and "EvaluateWatchdogOnHostExit(" in source

start = source.find("void ReportServiceStopped(")
if start < 0:
    start = source.index("VOID WINAPI ServiceMain(")
production = source[start : source.index("// This will run in a child process")]

fakes = r"""
#include <cassert>
#include <cstdint>
#include <iostream>
#include <set>
#define WINAPI
#define _countof(a) (sizeof(a) / sizeof((a)[0]))
using DWORD = unsigned long;
using ULONGLONG = unsigned long long;
using HANDLE = void *;
using LPPROC_THREAD_ATTRIBUTE_LIST = void *;
using LPWSTR = wchar_t *;
using LPTSTR = char *;
using VOID = void;
const auto INVALID_HANDLE_VALUE = reinterpret_cast<HANDLE>(static_cast<intptr_t>(-1));
constexpr DWORD NO_ERROR=0, TRUE=1, FALSE=0, INFINITE=0xffffffff,
 WAIT_OBJECT_0=0, WAIT_TIMEOUT=258, WAIT_FAILED=0xffffffff, SERVICE_STOPPED=1, SERVICE_START_PENDING=2,
 SERVICE_RUNNING=4, SERVICE_WIN32_OWN_PROCESS=16, SERVICE_ACCEPT_STOP=1,
 SERVICE_ACCEPT_PRESHUTDOWN=256, SERVICE_ACCEPT_SESSIONCHANGE=128,
 STARTF_USESTDHANDLES=256, PROC_THREAD_ATTRIBUTE_HANDLE_LIST=1,
 PROC_THREAD_ATTRIBUTE_JOB_LIST=2, CREATE_UNICODE_ENVIRONMENT=1024,
 CREATE_NO_WINDOW=0x08000000, EXTENDED_STARTUPINFO_PRESENT=0x80000,
 ERROR_PROCESS_ABORTED=1067, ERROR_SHUTDOWN_IN_PROGRESS=1115,
 FAST_EXIT_WINDOW_MS=60000, CRASH_LOOP_RESTART_DELAY_MS=30000,
 CRASH_LOOP_FAST_EXIT_THRESHOLD=3;
constexpr auto SERVICE_NAME="test";
namespace platf::service_launch { constexpr auto launched_by_service_env_var=L"test"; }
struct SERVICE_STATUS {
 DWORD dwServiceType=0, dwServiceSpecificExitCode=0, dwWin32ExitCode=0,
 dwWaitHint=0, dwControlsAccepted=0, dwCheckPoint=0, dwCurrentState=0;
} service_status;
struct STARTUPINFOW { DWORD cb; LPWSTR lpDesktop; DWORD dwFlags; HANDLE hStdInput, hStdOutput, hStdError; };
using LPSTARTUPINFOW = STARTUPINFOW *;
struct STARTUPINFOEXW { STARTUPINFOW StartupInfo; LPPROC_THREAD_ATTRIBUTE_LIST lpAttributeList; };
struct PROCESS_INFORMATION { HANDLE hProcess, hThread; DWORD dwProcessId; };
HANDLE service_status_handle, stop_event, session_change_event;
std::set<HANDLE> handles;
HANDLE handle(int n) { return reinterpret_cast<HANDLE>(static_cast<uintptr_t>(n)); }
HANDLE acquire(int n) { auto h=handle(n); assert(handles.insert(h).second); return h; }
int scenario, event_count, last_error, stopped_count, agent_respawn_calls, agent_stop_calls, multi_wait_iter;
int host_dacl_harden_calls, watchdog_spawn_calls, watchdog_exit_calls;
bool stopping, child_alive, killed, attributes_live, attributes_deleted;
void HandlerEx() {}
HANDLE RegisterServiceCtrlHandlerEx(...) { return handle(100); }
struct process_exit { DWORD code; };
[[noreturn]] void ExitProcess(DWORD code) { throw process_exit{code}; }
DWORD GetLastError() { return last_error; }
bool CloseHandle(HANDLE h) {
 assert(h!=stop_event && h!=session_change_event);
 assert(handles.erase(h)==1); last_error=999; return true;
}
bool EnsureWinlogonAgentForSession(DWORD, bool = false) { ++agent_respawn_calls; return true; }
HANDLE GetWinlogonAgentWaitHandle() { return (scenario == 12 || scenario == 13) ? handle(99) : nullptr; }
int dacl_self_heal_calls;
void StopWinlogonAgent() { ++agent_stop_calls; }
void SelfHealServiceStartDacl() noexcept { ++dacl_self_heal_calls; }
void HardenSupervisedHostProcess(HANDLE h) noexcept { assert(h == handle(7)); ++host_dacl_harden_calls; }
void NotifyWatchdogHostSpawned(ULONGLONG) noexcept { ++watchdog_spawn_calls; }
bool EvaluateWatchdogOnHostExit(ULONGLONG, bool, bool) noexcept { ++watchdog_exit_calls; return false; }
struct ScopedSupervisedHostAuthPipe {
 bool has_handle() const noexcept { return false; }
 HANDLE handle() const noexcept { return nullptr; }
};
bool SetServiceStatus(HANDLE, SERVICE_STATUS *s) {
 if (s->dwCurrentState==SERVICE_STOPPED) {
  assert(!handles.count(handle(3)) && "old service still owns the exclusive log");
  assert(!child_alive && "child still owns its inherited log handle");
  for (auto h : handles) assert(h==handle(1) || h==handle(2));
  assert(!attributes_live);
  assert(s->dwWin32ExitCode==((scenario==1 || scenario==2 || scenario==4) ? 123 : 0));
  assert(s->dwWaitHint==0 && s->dwCheckPoint==0 && s->dwControlsAccepted==0);
  assert(++stopped_count==1);
 }
 return true;
}
HANDLE CreateEventA(...) {
 ++event_count;
 if (scenario==event_count) { last_error=123; return nullptr; }
 return acquire(event_count);
}
HANDLE OpenLogFileHandle() {
 if (scenario==3) { last_error=123; return INVALID_HANDLE_VALUE; }
 return acquire(3);
}
LPPROC_THREAD_ATTRIBUTE_LIST AllocateProcThreadAttributeList(DWORD) {
 if (scenario==4) { last_error=123; return nullptr; }
 attributes_live=true; return handle(4);
}
void DeleteProcThreadAttributeList(void *) { assert(attributes_live); attributes_deleted=true; }
HANDLE GetProcessHeap() { return handle(101); }
bool HeapFree(HANDLE, DWORD, void *) { assert(attributes_deleted); attributes_live=false; return true; }
bool UpdateProcThreadAttribute(...) { return true; }
bool SetEnvironmentVariableW(...) { return true; }
DWORD WTSGetActiveConsoleSessionId() { return 1; }
HANDLE DuplicateTokenForSession(DWORD) {
 if (scenario==13) return nullptr; // Manual-host mode: user host already active!
 return acquire(5);
}
HANDLE CreateJobObjectForChildProcess() { return acquire(6); }
bool CreateProcessAsUserW(HANDLE, const wchar_t *, void *, void *, void *, bool inherit_handles,
 DWORD, void *, void *, LPSTARTUPINFOW, PROCESS_INFORMATION *p) {
 assert(inherit_handles==(scenario!=3));
 p->hProcess=acquire(7); p->hThread=acquire(8); p->dwProcessId=1;
 child_alive=true; return true;
}
ULONGLONG GetTickCount64() { return 1; }
DWORD WaitForSingleObject(HANDLE h, DWORD ms) {
 if (h==stop_event) {
  if (scenario==13) assert(ms == 0 && "Manual-host mode must NEVER suffer outer 3000ms double-sleep!");
  if (scenario==5) stopping=true;
  return stopping ? WAIT_OBJECT_0 : WAIT_TIMEOUT;
 }
 assert(h==handle(7));
 if (ms==20000 && scenario==7) return WAIT_TIMEOUT;
 if (ms==0) {
  last_error=999;
  return child_alive ? WAIT_TIMEOUT : WAIT_OBJECT_0;
 }
 if (ms==INFINITE) {
  assert(killed || !child_alive);
  if (scenario==11) { last_error=6; return WAIT_FAILED; }
 }
 child_alive=false; return WAIT_OBJECT_0;
}
DWORD WaitForMultipleObjects(DWORD count, const HANDLE *, DWORD, DWORD) {
 if (scenario == 12 && multi_wait_iter++ == 0) {
  assert(count == 4);
  return WAIT_OBJECT_0 + 3; // Winlogon Agent crashed -> immediate respawn without killing Sunshine!
 }
 if (scenario == 13 && multi_wait_iter++ == 0) {
  assert(count == 3);
  return WAIT_OBJECT_0 + 2; // Manual-host Winlogon Agent crashed -> instant respawn via WaitForMultipleObjects!
 }
 stopping=true; return WAIT_OBJECT_0;
}
bool RunTerminationHelper(HANDLE, DWORD) { return scenario<8 || scenario==12; }
bool TerminateProcess(HANDLE, DWORD) {
 if (scenario==9 || scenario==10) {
  last_error=5;
  if (scenario==10) child_alive=false;
  return false;
 }
 killed=true; return true;
}
bool GetExitCodeProcess(HANDLE, DWORD *code) { *code=0; return true; }
bool SetEvent(HANDLE) { stopping=true; return true; }
"""
main = r"""
int main(int, char **argv) {
 scenario=std::stoi(argv[1]);
 bool failed=false;
 try {
  ServiceMain(0, nullptr);
 } catch (const process_exit &exit) {
  failed=true;
  assert(scenario==9 || scenario==11);
  assert(exit.code==(scenario==9 ? 5 : 6));
  assert(child_alive && stopped_count==0);
 }
 assert(failed==(scenario==9 || scenario==11));
 if (!failed) {
  assert(stopped_count==1);
  assert(agent_stop_calls==1);
 }
 if (scenario==3 || (scenario>=6 && scenario<=12)) {
  assert(host_dacl_harden_calls==1 && watchdog_spawn_calls==1);
  if (!failed) assert(watchdog_exit_calls==1);
 }
 if (scenario==7 || scenario==8) assert(killed);
 if (scenario==12 || scenario==13) assert(agent_respawn_calls==1 && !killed);
 std::cout << "scenario " << scenario << " passed\n";
}
"""
with tempfile.TemporaryDirectory(prefix="vp_test_svc_shutdown_") as tmp:
    cpp = Path(tmp) / "lifecycle.cpp"
    exe = Path(tmp) / "lifecycle"
    cpp.write_text(fakes + production + main)
    subprocess.run(
        [os.environ.get("CXX", "c++"), "-std=c++23", "-O2", "-Wall", "-Wextra", "-Werror", str(cpp), "-o", str(exe)],
        check=True,
    )
    results = [subprocess.run([str(exe), str(i)]).returncode for i in range(1, 14)]
    if any(results):
        sys.exit(1)
print("All 13 service lifecycle & agent self-healing scenarios passed")
