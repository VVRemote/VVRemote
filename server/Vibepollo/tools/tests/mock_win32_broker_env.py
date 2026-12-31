"""Deterministic Win32 / D3D11 / DXGI C++23 mock headers for `test_winlogon_uipi_broker.py` (< 580 lines)."""

MOCK_WIN_HEADERS = {
    "windows.h": r'''#pragma once
#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <cwchar>

#define WINAPI
#define CALLBACK
using VOID = void;
using PVOID = void *;
using SIZE_T = std::size_t;
using BOOL = int;
using WINBOOL = int;
using BOOLEAN = uint8_t;
using BYTE = uint8_t;
using UCHAR = uint8_t;
using WORD = uint16_t;
using USHORT = uint16_t;
using UINT = uint32_t;
using UINT32 = uint32_t;
using DWORD = uint32_t;
using ULONG = uint32_t;
using LONG = int32_t;
using ULONGLONG = uint64_t;
struct FILETIME { DWORD dwLowDateTime, dwHighDateTime; };
BOOL GetProcessTimes(void *, FILETIME *, FILETIME *, FILETIME *, FILETIME *);
using HRESULT = int32_t;
using WCHAR = wchar_t;
using LPWSTR = wchar_t *;
using LPCWSTR = const wchar_t *;
using HANDLE = void *;
using HMODULE = void *;
using HWND = void *;
using HDESK = void *;
using HKL = void *;
using SC_HANDLE = void *;
using PSID = void *;
using PSECURITY_DESCRIPTOR = void *;
using SECURITY_INFORMATION = DWORD;
using HSYNTHETICPOINTERDEVICE = void *;
using WPARAM = uintptr_t;
using LPARAM = intptr_t;
using WNDENUMPROC = BOOL(CALLBACK *)(HWND, LPARAM);

inline constexpr BOOL TRUE = 1;
inline constexpr BOOL FALSE = 0;
inline constexpr DWORD MAX_PATH = 260;
inline constexpr DWORD INFINITE = 0xFFFFFFFFU;
inline constexpr HRESULT S_OK = 0;
inline constexpr HRESULT E_FAIL = static_cast<HRESULT>(0x80004005U);
inline constexpr DWORD WAIT_OBJECT_0 = 0;
inline constexpr DWORD WAIT_TIMEOUT = 258;
inline constexpr DWORD WAIT_ABANDONED = 0x00000080U;
inline constexpr DWORD STILL_ACTIVE = 259;
inline constexpr DWORD ERROR_SUCCESS = 0;
inline constexpr DWORD ERROR_ACCESS_DENIED = 5;
inline constexpr DWORD ERROR_INVALID_DATA = 13;
inline constexpr DWORD ERROR_GEN_FAILURE = 31;
inline constexpr DWORD ERROR_INSUFFICIENT_BUFFER = 122;
inline constexpr DWORD ERROR_PIPE_BUSY = 231;
inline constexpr DWORD ERROR_PIPE_CONNECTED = 535;
inline constexpr DWORD ERROR_OPERATION_ABORTED = 995;
inline constexpr DWORD ERROR_IO_PENDING = 997;
inline constexpr DWORD ERROR_SERVICE_ALREADY_RUNNING = 1056;
inline constexpr DWORD ERROR_SERVICE_DOES_NOT_EXIST = 1060;
inline constexpr DWORD ERROR_CANCELLED = 1223;
inline constexpr DWORD INVALID_FILE_ATTRIBUTES = 0xFFFFFFFFU;
inline const HANDLE INVALID_HANDLE_VALUE = reinterpret_cast<HANDLE>(static_cast<intptr_t>(-1));

inline constexpr DWORD GENERIC_READ = 0x80000000U;
inline constexpr DWORD GENERIC_WRITE = 0x40000000U;
inline constexpr DWORD GENERIC_ALL = 0x10000000U;
inline constexpr DWORD SYNCHRONIZE = 0x00100000U;
inline constexpr DWORD EVENT_MODIFY_STATE = 0x0002U;
inline constexpr DWORD TIMER_ALL_ACCESS = 0x1F0003U;
inline constexpr DWORD CREATE_WAITABLE_TIMER_HIGH_RESOLUTION = 0x00000002U;
inline constexpr DWORD READ_CONTROL = 0x00020000U;
inline constexpr DWORD WRITE_DAC = 0x00040000U;
inline constexpr DWORD DELETE = 0x00010000U;
inline constexpr DWORD FILE_SHARE_READ = 0x00000001U;
inline constexpr DWORD FILE_SHARE_WRITE = 0x00000002U;
inline constexpr DWORD FILE_SHARE_DELETE = 0x00000004U;
inline constexpr DWORD OPEN_EXISTING = 3;
inline constexpr DWORD PIPE_ACCESS_DUPLEX = 0x00000003U;
inline constexpr DWORD FILE_FLAG_FIRST_PIPE_INSTANCE = 0x00080000U;
inline constexpr DWORD FILE_FLAG_BACKUP_SEMANTICS = 0x02000000U;
inline constexpr DWORD FILE_FLAG_OVERLAPPED = 0x40000000U;
inline constexpr DWORD PIPE_TYPE_BYTE = 0x00000000U;
inline constexpr DWORD PIPE_READMODE_BYTE = 0x00000000U;
inline constexpr DWORD PIPE_WAIT = 0x00000000U;
inline constexpr DWORD PIPE_REJECT_REMOTE_CLIENTS = 0x00000008U;
inline constexpr DWORD SECURITY_SQOS_PRESENT = 0x00100000U;
inline constexpr DWORD SECURITY_IDENTIFICATION = 0x00010000U;
inline constexpr DWORD OWNER_SECURITY_INFORMATION = 0x00000001U;
inline constexpr DWORD DACL_SECURITY_INFORMATION = 0x00000004U;
inline constexpr DWORD DESKTOP_READOBJECTS = 0x0001U;
inline constexpr DWORD DF_ALLOWOTHERACCOUNTHOOK = 0x0001U;

inline constexpr DWORD SC_MANAGER_CONNECT = 0x0001U;
inline constexpr DWORD SC_MANAGER_CREATE_SERVICE = 0x0002U;
inline constexpr DWORD SERVICE_QUERY_CONFIG = 0x0001U;
inline constexpr DWORD SERVICE_CHANGE_CONFIG = 0x0002U;
inline constexpr DWORD SERVICE_QUERY_STATUS = 0x0004U;
inline constexpr DWORD SERVICE_START = 0x0010U;
inline constexpr DWORD SERVICE_STOP = 0x0020U;
inline constexpr DWORD SERVICE_ALL_ACCESS = 0xF01FFU;
inline constexpr DWORD SERVICE_WIN32_OWN_PROCESS = 0x0010U;
inline constexpr DWORD SERVICE_AUTO_START = 2;
inline constexpr DWORD SERVICE_DEMAND_START = 3;
inline constexpr DWORD SERVICE_NO_CHANGE = 0xFFFFFFFFU;
inline constexpr DWORD SERVICE_ERROR_NORMAL = 1;
inline constexpr DWORD SERVICE_STOPPED = 1;
inline constexpr DWORD SERVICE_START_PENDING = 2;
inline constexpr DWORD SERVICE_RUNNING = 4;
inline constexpr DWORD SERVICE_CONTROL_STOP = 1;

inline constexpr DWORD TOKEN_QUERY = 0x0008U;
inline constexpr DWORD TOKEN_DUPLICATE = 0x0002U;
inline constexpr DWORD TOKEN_ALL_ACCESS = 0xF01FFU;
inline constexpr DWORD PROCESS_TERMINATE = 0x0001U;
inline constexpr DWORD PROCESS_QUERY_LIMITED_INFORMATION = 0x1000U;
inline constexpr DWORD PROCESS_DUP_HANDLE = 0x0040U;
inline constexpr DWORD DUPLICATE_CLOSE_SOURCE = 0x00000001U;
inline constexpr DWORD DUPLICATE_SAME_ACCESS = 0x00000002U;
inline constexpr DWORD DISABLE_MAX_PRIVILEGE = 0x1U;
inline constexpr DWORD LUA_TOKEN = 0x4U;
inline constexpr DWORD SE_GROUP_INTEGRITY = 0x00000020U;
inline constexpr DWORD SECURITY_MAX_SID_SIZE = 68;
inline constexpr DWORD CREATE_UNICODE_ENVIRONMENT = 0x00000400U;
inline constexpr DWORD CREATE_NO_WINDOW = 0x08000000U;
inline constexpr DWORD CREATE_SUSPENDED = 0x00000004U;
inline constexpr DWORD JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE = 0x00002000U;
inline constexpr int SW_HIDE = 0;

inline constexpr DWORD INPUT_MOUSE = 0;
inline constexpr DWORD INPUT_KEYBOARD = 1;
inline constexpr DWORD MOUSEEVENTF_MOVE = 0x0001U;
inline constexpr DWORD MOUSEEVENTF_LEFTDOWN = 0x0002U;
inline constexpr DWORD MOUSEEVENTF_LEFTUP = 0x0004U;
inline constexpr DWORD MOUSEEVENTF_RIGHTDOWN = 0x0008U;
inline constexpr DWORD MOUSEEVENTF_RIGHTUP = 0x0010U;
inline constexpr DWORD MOUSEEVENTF_MIDDLEDOWN = 0x0020U;
inline constexpr DWORD MOUSEEVENTF_MIDDLEUP = 0x0040U;
inline constexpr DWORD MOUSEEVENTF_XDOWN = 0x0080U;
inline constexpr DWORD MOUSEEVENTF_XUP = 0x0100U;
inline constexpr DWORD MOUSEEVENTF_WHEEL = 0x0800U;
inline constexpr DWORD MOUSEEVENTF_HWHEEL = 0x1000U;
inline constexpr DWORD MOUSEEVENTF_VIRTUALDESK = 0x4000U;
inline constexpr DWORD MOUSEEVENTF_ABSOLUTE = 0x8000U;
inline constexpr DWORD XBUTTON1 = 0x0001U;
inline constexpr DWORD XBUTTON2 = 0x0002U;
inline constexpr DWORD KEYEVENTF_EXTENDEDKEY = 0x0001U;
inline constexpr DWORD KEYEVENTF_KEYUP = 0x0002U;
inline constexpr DWORD KEYEVENTF_UNICODE = 0x0004U;
inline constexpr DWORD KEYEVENTF_SCANCODE = 0x0008U;
inline constexpr WORD VK_ESCAPE = 0x1BU;
inline constexpr UINT WM_CLOSE = 0x0010U;

inline constexpr UINT32 POINTER_FLAG_NONE = 0x00000000U;
inline constexpr UINT32 POINTER_FLAG_INRANGE = 0x00000002U;
inline constexpr UINT32 POINTER_FLAG_INCONTACT = 0x00000004U;
inline constexpr UINT32 POINTER_FLAG_DOWN = 0x00010000U;
inline constexpr UINT32 POINTER_FLAG_UPDATE = 0x00020000U;
inline constexpr UINT32 POINTER_FLAG_UP = 0x00040000U;
inline constexpr UINT32 POINTER_FLAG_CANCELED = 0x00008000U;
inline constexpr UINT32 TOUCH_MASK_NONE = 0x0000U;
inline constexpr UINT32 TOUCH_MASK_CONTACTAREA = 0x0001U;
inline constexpr UINT32 TOUCH_MASK_ORIENTATION = 0x0002U;
inline constexpr UINT32 TOUCH_MASK_PRESSURE = 0x0004U;
inline constexpr UINT32 PEN_MASK_NONE = 0x0000U;
inline constexpr UINT32 PEN_MASK_PRESSURE = 0x0001U;
inline constexpr UINT32 PEN_MASK_ROTATION = 0x0002U;
inline constexpr UINT32 PEN_MASK_TILT_X = 0x0004U;
inline constexpr UINT32 PEN_MASK_TILT_Y = 0x0008U;
inline constexpr int UOI_NAME = 2;

inline constexpr UINT GA_ROOT = 2;
inline constexpr int SM_CXSCREEN = 0;
inline constexpr int SM_CYSCREEN = 1;
inline constexpr int SM_XVIRTUALSCREEN = 76;
inline constexpr int SM_YVIRTUALSCREEN = 77;
inline constexpr int SM_CXVIRTUALSCREEN = 78;
inline constexpr int SM_CYVIRTUALSCREEN = 79;

inline bool SUCCEEDED(HRESULT hr) { return hr >= 0; }
inline bool FAILED(HRESULT hr) { return hr < 0; }

union LARGE_INTEGER {
  struct { DWORD LowPart; LONG HighPart; };
  int64_t QuadPart;
};
struct OVERLAPPED {
  uintptr_t Internal;
  uintptr_t InternalHigh;
  DWORD Offset;
  DWORD OffsetHigh;
  HANDLE hEvent;
};
struct LUID { DWORD LowPart; LONG HighPart; };
struct LUID_AND_ATTRIBUTES { LUID Luid; DWORD Attributes; };
struct POINT { LONG x; LONG y; };
struct RECT { LONG left; LONG top; LONG right; LONG bottom; };
struct SECURITY_ATTRIBUTES { DWORD nLength; void *lpSecurityDescriptor; BOOL bInheritHandle; };
struct SERVICE_STATUS { DWORD dwCurrentState; };
struct QUERY_SERVICE_CONFIGW { DWORD dwStartType; };

enum TOKEN_INFORMATION_CLASS {
  TokenSessionId = 12,
  TokenElevationType = 18,
  TokenLinkedToken = 19,
  TokenIntegrityLevel = 25,
  TokenUIAccess = 26,
};
enum TOKEN_ELEVATION_TYPE {
  TokenElevationTypeDefault = 1,
  TokenElevationTypeFull = 2,
  TokenElevationTypeLimited = 3,
};
enum SECURITY_IMPERSONATION_LEVEL { SecurityImpersonation = 2 };
enum TOKEN_TYPE { TokenPrimary = 1 };
enum WELL_KNOWN_SID_TYPE { WinBuiltinAdministratorsSid = 26 };

struct SID_AND_ATTRIBUTES { PSID Sid; DWORD Attributes; };
struct TOKEN_MANDATORY_LABEL { SID_AND_ATTRIBUTES Label; };
struct TOKEN_LINKED_TOKEN { HANDLE LinkedToken; };

struct MOUSEINPUT { LONG dx; LONG dy; DWORD mouseData; DWORD dwFlags; DWORD time; uintptr_t dwExtraInfo; };
struct KEYBDINPUT { WORD wVk; WORD wScan; DWORD dwFlags; DWORD time; uintptr_t dwExtraInfo; };
struct INPUT {
  DWORD type;
  union { MOUSEINPUT mi; KEYBDINPUT ki; };
};

enum POINTER_INPUT_TYPE : DWORD { PT_TOUCH = 2, PT_PEN = 3 };
enum POINTER_FEEDBACK_MODE : DWORD { POINTER_FEEDBACK_DEFAULT = 1 };
using POINTER_FLAGS = UINT32;
struct POINTER_INFO { POINTER_INPUT_TYPE pointerType; UINT32 pointerId; POINTER_FLAGS pointerFlags; POINT ptPixelLocation; };
struct POINTER_TOUCH_INFO { POINTER_INFO pointerInfo; UINT32 touchFlags, touchMask; RECT rcContact; UINT32 orientation, pressure; };
struct POINTER_PEN_INFO { POINTER_INFO pointerInfo; UINT32 penFlags, penMask, pressure, rotation; int32_t tiltX, tiltY; };
struct POINTER_TYPE_INFO { POINTER_INPUT_TYPE type; union { POINTER_TOUCH_INFO touchInfo; POINTER_PEN_INFO penInfo; }; };

struct JOBOBJECT_BASIC_LIMIT_INFORMATION { DWORD LimitFlags; };
struct JOBOBJECT_EXTENDED_LIMIT_INFORMATION { JOBOBJECT_BASIC_LIMIT_INFORMATION BasicLimitInformation; };
enum JOBOBJECTINFOCLASS { JobObjectExtendedLimitInformation = 9 };
struct STARTUPINFOW { DWORD cb; LPWSTR lpDesktop; };
struct PROCESS_INFORMATION { HANDLE hProcess; HANDLE hThread; DWORD dwProcessId; DWORD dwThreadId; };

#ifndef _TRUNCATE
inline constexpr std::size_t _TRUNCATE = static_cast<std::size_t>(-1);
#endif
inline int _wcsicmp(const wchar_t *a, const wchar_t *b) {
  while (*a && *b) {
    wchar_t ca = (*a >= L'A' && *a <= L'Z') ? static_cast<wchar_t>(*a - L'A' + L'a') : *a;
    wchar_t cb = (*b >= L'A' && *b <= L'Z') ? static_cast<wchar_t>(*b - L'A' + L'a') : *b;
    if (ca != cb) return static_cast<int>(ca) - static_cast<int>(cb);
    ++a; ++b;
  }
  return static_cast<int>(*a) - static_cast<int>(*b);
}
#ifndef __MINGW32__
template <std::size_t N>
inline int wcsncpy_s(wchar_t (&dst)[N], const wchar_t *src, std::size_t) {
  std::size_t i = 0;
  for (; i + 1 < N && src && src[i] != L'\0'; ++i) dst[i] = src[i];
  dst[i] = L'\0';
  return 0;
}
#endif

DWORD GetLastError();
ULONGLONG GetTickCount64();
BOOL QueryPerformanceCounter(LARGE_INTEGER *out);
void Sleep(DWORD);
DWORD GetCurrentProcessId();
HANDLE GetCurrentProcess();
BOOL ProcessIdToSessionId(DWORD, DWORD *out);
DWORD WTSGetActiveConsoleSessionId();
BOOL CloseHandle(HANDLE);
BOOL DuplicateHandle(HANDLE, HANDLE, HANDLE, HANDLE *, DWORD, BOOL, DWORD);
void LocalFree(void *);
DWORD GetModuleFileNameW(HMODULE, LPWSTR buf, DWORD cap);
DWORD GetFullPathNameW(LPCWSTR, DWORD, LPWSTR, LPWSTR *);
DWORD GetLongPathNameW(LPCWSTR, LPWSTR, DWORD);
DWORD GetFinalPathNameByHandleW(HANDLE, LPWSTR, DWORD, DWORD);
HMODULE GetModuleHandleW(LPCWSTR);
void *GetProcAddress(HMODULE, const char *);
DWORD GetFileAttributesW(LPCWSTR);
DWORD WaitForSingleObject(HANDLE, DWORD);
DWORD WaitForMultipleObjects(DWORD, const HANDLE *, BOOL, DWORD);
BOOL GetExitCodeProcess(HANDLE, DWORD *out);
HANDLE CreateEventW(SECURITY_ATTRIBUTES *, BOOL, BOOL, LPCWSTR);
HANDLE OpenEventW(DWORD, BOOL, LPCWSTR);
BOOL SetEvent(HANDLE);
BOOL ResetEvent(HANDLE);
BOOL SetKernelObjectSecurity(HANDLE, SECURITY_INFORMATION, PSECURITY_DESCRIPTOR);
BOOL CreatePipe(HANDLE *hReadPipe, HANDLE *hWritePipe, SECURITY_ATTRIBUTES *lpPipeAttributes, DWORD nSize);
DWORD GetEnvironmentVariableW(LPCWSTR lpName, LPWSTR lpBuffer, DWORD nSize);
BOOL SetEnvironmentVariableW(LPCWSTR lpName, LPCWSTR lpValue);

SC_HANDLE OpenSCManagerW(LPCWSTR, LPCWSTR, DWORD access);
SC_HANDLE OpenServiceW(SC_HANDLE, LPCWSTR, DWORD access);
SC_HANDLE CreateServiceW(SC_HANDLE, LPCWSTR, LPCWSTR, DWORD, DWORD, DWORD start_type, DWORD, LPCWSTR, LPCWSTR, DWORD *, LPCWSTR, LPCWSTR, LPCWSTR);
BOOL CloseServiceHandle(SC_HANDLE);
BOOL QueryServiceStatus(SC_HANDLE, SERVICE_STATUS *st);
BOOL StartServiceW(SC_HANDLE, DWORD, LPCWSTR *);
BOOL ControlService(SC_HANDLE, DWORD, SERVICE_STATUS *);
BOOL DeleteService(SC_HANDLE);
BOOL QueryServiceConfigW(SC_HANDLE, QUERY_SERVICE_CONFIGW *cfg, DWORD cb, DWORD *needed);
BOOL ChangeServiceConfigW(SC_HANDLE, DWORD, DWORD start_type, DWORD, LPCWSTR, LPCWSTR, DWORD *, LPCWSTR, LPCWSTR, LPCWSTR, LPCWSTR);
BOOL SetServiceObjectSecurity(SC_HANDLE, SECURITY_INFORMATION, PSECURITY_DESCRIPTOR);

BOOL OpenProcessToken(HANDLE proc, DWORD, HANDLE *tok);
HANDLE OpenProcess(DWORD, BOOL, DWORD pid);
BOOL GetTokenInformation(HANDLE tok, TOKEN_INFORMATION_CLASS cls, void *buf, DWORD len, DWORD *ret_len);
BOOL SetTokenInformation(HANDLE tok, TOKEN_INFORMATION_CLASS cls, void *buf, DWORD len);
BOOL DuplicateTokenEx(HANDLE, DWORD, SECURITY_ATTRIBUTES *, SECURITY_IMPERSONATION_LEVEL, TOKEN_TYPE, HANDLE *out);
BOOL CreateRestrictedToken(HANDLE, DWORD flags, DWORD dis_cnt, SID_AND_ATTRIBUTES *, DWORD priv_cnt, LUID_AND_ATTRIBUTES *, DWORD, SID_AND_ATTRIBUTES *, HANDLE *out);
BOOL CreateWellKnownSid(WELL_KNOWN_SID_TYPE, PSID, PSID, DWORD *);
BOOL LookupPrivilegeValueW(LPCWSTR, LPCWSTR, LUID *out);
BOOL IsValidSid(PSID);
UCHAR *GetSidSubAuthorityCount(PSID);
DWORD *GetSidSubAuthority(PSID, DWORD);
DWORD GetLengthSid(PSID);
BOOL ImpersonateLoggedOnUser(HANDLE);
BOOL RevertToSelf();

HANDLE CreateJobObjectW(SECURITY_ATTRIBUTES *, LPCWSTR);
BOOL SetInformationJobObject(HANDLE, JOBOBJECTINFOCLASS, void *, DWORD);
BOOL CreateProcessAsUserW(HANDLE, LPCWSTR, LPWSTR, SECURITY_ATTRIBUTES *, SECURITY_ATTRIBUTES *, BOOL, DWORD, void *, LPCWSTR, STARTUPINFOW *, PROCESS_INFORMATION *pi);
BOOL AssignProcessToJobObject(HANDLE, HANDLE);
DWORD ResumeThread(HANDLE);
BOOL TerminateProcess(HANDLE, UINT);

HANDLE CreateNamedPipeW(LPCWSTR, DWORD, DWORD, DWORD, DWORD, DWORD, DWORD, SECURITY_ATTRIBUTES *);
BOOL ConnectNamedPipe(HANDLE, OVERLAPPED *);
BOOL DisconnectNamedPipe(HANDLE);
BOOL GetNamedPipeClientProcessId(HANDLE, ULONG *);
BOOL QueryFullProcessImageNameW(HANDLE, DWORD, LPWSTR, DWORD *);
HANDLE CreateFileW(LPCWSTR, DWORD, DWORD, SECURITY_ATTRIBUTES *, DWORD, DWORD, HANDLE);
BOOL WaitNamedPipeW(LPCWSTR, DWORD);
BOOL WriteFile(HANDLE, const void *, DWORD, DWORD *written, OVERLAPPED *);
BOOL ReadFile(HANDLE, void *, DWORD, DWORD *got, OVERLAPPED *);
BOOL CancelIoEx(HANDLE, OVERLAPPED *);
BOOL GetOverlappedResult(HANDLE, OVERLAPPED *, DWORD *, BOOL);

HWND GetForegroundWindow();
HWND WindowFromPoint(POINT);
HWND GetAncestor(HWND h, UINT);
DWORD GetWindowThreadProcessId(HWND h, DWORD *pid);
int GetSystemMetrics(int idx);
BOOL GetCursorPos(POINT *pt);
UINT SendInput(UINT c, INPUT *, int);
HKL GetKeyboardLayout(DWORD);
UINT MapVirtualKeyExW(UINT, UINT, HKL);
HDESK OpenInputDesktop(DWORD, BOOL, DWORD);
BOOL SetThreadDesktop(HDESK);
BOOL CloseDesktop(HDESK);
BOOL GetUserObjectInformationW(HANDLE, int, void *, DWORD, DWORD *);
BOOL OpenClipboard(HWND);
UINT GetSystemDirectoryW(LPWSTR, UINT);
BOOL PostMessageW(HWND, UINT, WPARAM, LPARAM);
BOOL EnumDesktopWindows(HDESK, WNDENUMPROC, LPARAM);
''',
    "tlhelp32.h": r'''#pragma once
#include "windows.h"
inline constexpr DWORD TH32CS_SNAPPROCESS = 0x00000002U;
struct PROCESSENTRY32W {
  DWORD dwSize;
  DWORD th32ProcessID;
  WCHAR szExeFile[MAX_PATH];
};
HANDLE CreateToolhelp32Snapshot(DWORD, DWORD);
BOOL Process32FirstW(HANDLE, PROCESSENTRY32W *);
BOOL Process32NextW(HANDLE, PROCESSENTRY32W *);
''',
    "Windows.h": '#pragma once\n#include "windows.h"\n',
    "WtsApi32.h": '#pragma once\n#include "windows.h"\nBOOL WTSQueryUserToken(ULONG session_id, HANDLE *phToken);\n',
    "sddl.h": r'''#pragma once
#include "windows.h"
inline constexpr DWORD SDDL_REVISION_1 = 1;
BOOL ConvertStringSecurityDescriptorToSecurityDescriptorW(LPCWSTR, DWORD, PSECURITY_DESCRIPTOR *out, ULONG *);
BOOL ConvertStringSidToSidW(LPCWSTR, PSID *out);
''',
    "shellapi.h": r'''#pragma once
#include "windows.h"
inline constexpr ULONG SEE_MASK_NOCLOSEPROCESS = 0x00000040U;
inline constexpr ULONG SEE_MASK_NOASYNC = 0x00000100U;
struct SHELLEXECUTEINFOW {
  DWORD cbSize; ULONG fMask; HWND hwnd; LPCWSTR lpVerb; LPCWSTR lpFile;
  LPCWSTR lpParameters; LPCWSTR lpDirectory; int nShow; HANDLE hProcess;
};
BOOL ShellExecuteExW(SHELLEXECUTEINFOW *sei);
''',
    "dxgi1_2.h": r'''#pragma once
#include "windows.h"
enum DXGI_FORMAT : uint32_t { DXGI_FORMAT_B8G8R8A8_UNORM = 87 };
inline constexpr HRESULT DXGI_ERROR_INVALID_CALL = static_cast<HRESULT>(0x887A0001U);
inline constexpr HRESULT DXGI_ERROR_NOT_FOUND = static_cast<HRESULT>(0x887A0002U);
inline constexpr HRESULT DXGI_ERROR_ACCESS_LOST = static_cast<HRESULT>(0x887A0026U);
inline constexpr HRESULT DXGI_ERROR_WAIT_TIMEOUT = static_cast<HRESULT>(0x887A0027U);
inline constexpr HRESULT DXGI_ERROR_ACCESS_DENIED = static_cast<HRESULT>(0x887A002BU);
inline constexpr DWORD DXGI_SHARED_RESOURCE_READ = 0x80000000U;

struct DXGI_OUTDUPL_FRAME_INFO { LARGE_INTEGER LastPresentTime; };
struct DXGI_ADAPTER_DESC1 { LUID AdapterLuid; };
struct IDXGIKeyedMutex {
  virtual ~IDXGIKeyedMutex() = default;
  virtual HRESULT AcquireSync(uint64_t, DWORD) { return S_OK; }
  virtual HRESULT ReleaseSync(uint64_t) { return S_OK; }
};
struct IDXGIResource : IDXGIKeyedMutex {};
struct IDXGIResource1 : IDXGIResource {
  virtual HRESULT CreateSharedHandle(SECURITY_ATTRIBUTES *, DWORD, LPCWSTR, HANDLE *out) {
    *out = reinterpret_cast<HANDLE>(0x5501);
    return S_OK;
  }
};
''',
    "d3d11_1.h": r'''#pragma once
#include "dxgi1_2.h"
struct GUID { uint32_t a; };
#define IID_PPV_ARGS(pp) (GUID{1}), reinterpret_cast<void **>(pp)

enum D3D_FEATURE_LEVEL { D3D_FEATURE_LEVEL_11_0 = 0xb000, D3D_FEATURE_LEVEL_11_1 = 0xb100 };
enum D3D_DRIVER_TYPE { D3D_DRIVER_TYPE_UNKNOWN = 0 };
enum D3D11_USAGE { D3D11_USAGE_DEFAULT = 0 };
inline constexpr UINT D3D11_CREATE_DEVICE_BGRA_SUPPORT = 0x20U;
inline constexpr UINT D3D11_SDK_VERSION = 7;
inline constexpr UINT D3D11_BIND_SHADER_RESOURCE = 0x8U;
inline constexpr UINT D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX = 0x100U;
inline constexpr UINT D3D11_RESOURCE_MISC_SHARED_NTHANDLE = 0x800U;

struct D3D11_SAMPLE_DESC { UINT Count; UINT Quality; };
struct D3D11_TEXTURE2D_DESC {
  UINT Width, Height, MipLevels, ArraySize;
  DXGI_FORMAT Format;
  D3D11_SAMPLE_DESC SampleDesc;
  D3D11_USAGE Usage;
  UINT BindFlags, CPUAccessFlags, MiscFlags;
};

struct ID3D11Texture2D : IDXGIResource1 {
  UINT w = 2560, h = 1440;
  void GetDesc(D3D11_TEXTURE2D_DESC *d) const {
    *d = {}; d->Width = w; d->Height = h; d->Format = DXGI_FORMAT_B8G8R8A8_UNORM;
  }
};
struct ID3D11DeviceContext {
  virtual ~ID3D11DeviceContext() = default;
  void CopyResource(ID3D11Texture2D *, ID3D11Texture2D *) {}
  void Flush() {}
};
struct ID3D11Device1 {
  uint32_t open_shared_calls = 0;
  virtual ~ID3D11Device1() = default;
  virtual HRESULT OpenSharedResource1(HANDLE h, const GUID &, void **out) {
    if (!h) return E_FAIL;
    ++open_shared_calls;
    static ID3D11Texture2D s_tex;
    *out = &s_tex;
    return S_OK;
  }
};
struct ID3D11Device : ID3D11Device1 {
  virtual HRESULT QueryInterface(const GUID &, void **out) {
    *out = static_cast<ID3D11Device1 *>(this);
    return S_OK;
  }
  HRESULT CreateTexture2D(const D3D11_TEXTURE2D_DESC *td, const void *, ID3D11Texture2D **out) {
    static ID3D11Texture2D s_shared;
    s_shared.w = td->Width; s_shared.h = td->Height;
    *out = &s_shared;
    return S_OK;
  }
};
extern bool g_mock_pointer_only_frame;
extern uint32_t g_mock_duplicate_output_calls;
struct IDXGIOutputDuplication {
  HRESULT AcquireNextFrame(UINT, DXGI_OUTDUPL_FRAME_INFO *fi, IDXGIResource **res) {
    if (g_mock_pointer_only_frame) {
      fi->LastPresentTime.QuadPart = 0;
      *res = nullptr;
      return S_OK;
    }
    fi->LastPresentTime.QuadPart = 9999;
    static ID3D11Texture2D s_desk;
    *res = &s_desk;
    return S_OK;
  }
  HRESULT ReleaseFrame() { return S_OK; }
};
struct IDXGIOutput { virtual ~IDXGIOutput() = default; };
struct IDXGIOutput1 : IDXGIOutput {
  HRESULT DuplicateOutput(ID3D11Device *, IDXGIOutputDuplication **out) {
    ++g_mock_duplicate_output_calls;
    static IDXGIOutputDuplication s_dupl;
    *out = &s_dupl;
    return S_OK;
  }
};
extern uint32_t g_mock_dxgi_output_count;
struct IDXGIAdapter1 {
  HRESULT GetDesc1(DXGI_ADAPTER_DESC1 *d) { d->AdapterLuid = LUID{1, 0}; return S_OK; }
  HRESULT EnumOutputs(UINT idx, IDXGIOutput **out) {
    if (idx >= g_mock_dxgi_output_count) { *out = nullptr; return DXGI_ERROR_NOT_FOUND; }
    static IDXGIOutput1 s_out;
    *out = &s_out;
    return S_OK;
  }
};
struct IDXGIFactory1 {
  HRESULT EnumAdapters1(UINT idx, IDXGIAdapter1 **out) {
    if (idx > 0) return DXGI_ERROR_NOT_FOUND;
    static IDXGIAdapter1 s_ad;
    *out = &s_ad;
    return S_OK;
  }
};
inline HRESULT CreateDXGIFactory1(const GUID &, void **out) {
  static IDXGIFactory1 s_fac;
  *out = &s_fac;
  return S_OK;
}
inline HRESULT D3D11CreateDevice(IDXGIAdapter1 *, D3D_DRIVER_TYPE, HMODULE, UINT, const D3D_FEATURE_LEVEL *, UINT, UINT, ID3D11Device **dev, D3D_FEATURE_LEVEL *lvl, ID3D11DeviceContext **ctx) {
  static ID3D11Device s_dev;
  static ID3D11DeviceContext s_ctx;
  if (dev) *dev = &s_dev;
  if (lvl) *lvl = D3D_FEATURE_LEVEL_11_1;
  if (ctx) *ctx = &s_ctx;
  return S_OK;
}
''',
    "wrl/client.h": r'''#pragma once
#include "d3d11_1.h"
#include <memory>
namespace Microsoft::WRL {
  template <typename T>
  class ComPtr {
  public:
    ComPtr() = default;
    ~ComPtr() { Reset(); }
    ComPtr(const ComPtr &o) noexcept : p_(o.p_) {}
    ComPtr(ComPtr &&o) noexcept : p_(o.p_) { o.p_ = nullptr; }
    ComPtr &operator=(const ComPtr &o) noexcept {
      if (this != std::addressof(o)) p_ = o.p_;
      return *this;
    }
    ComPtr &operator=(ComPtr &&o) noexcept {
      if (this != std::addressof(o)) { p_ = o.p_; o.p_ = nullptr; }
      return *this;
    }
    T *Get() const noexcept { return p_; }
    T *operator->() const noexcept { return p_; }
    explicit operator bool() const noexcept { return p_ != nullptr; }
    T **GetAddressOf() noexcept { return &p_; }
    T **operator&() noexcept { Reset(); return &p_; }
    void Reset() noexcept { p_ = nullptr; }
    template <typename U>
    HRESULT As(ComPtr<U> *out) const noexcept {
      out->p_ = static_cast<U *>(p_);
      return p_ ? S_OK : E_FAIL;
    }
    template <typename U>
    HRESULT As(U **out) const noexcept {
      *out = static_cast<U *>(p_);
      return p_ ? S_OK : E_FAIL;
    }
    T *p_ = nullptr;
  };
}
''',
    "ipc/misc_utils.h": r'''#pragma once
#include "windows.h"
extern bool g_mock_secure_desktop;
namespace platf::dxgi {
  inline bool is_secure_desktop_active() { return g_mock_secure_desktop; }
}
''',
}
