#pragma once
#ifdef _WIN32
  #include <windows.h>
  #include <aclapi.h>
  #include <sddl.h>

// Session-local, one-shot instructions. Never persist an update lock in host settings.
namespace vv::update {
  constexpr wchar_t screen[] = L"Local\\VVRemote.Update.Screen";
  constexpr wchar_t curtain[] = L"Local\\VVRemote.Update.Curtain";
  constexpr wchar_t global_screen[] = L"Global\\VVRemote.Update.Screen";
  constexpr wchar_t global_curtain[] = L"Global\\VVRemote.Update.Curtain";
  enum class Mode {
    none,
    cover,
    lock
  };

  inline HANDLE create_event(const wchar_t *name, bool signalled = false) {
    PSECURITY_DESCRIPTOR sd = nullptr;
    if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(
          L"D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;OW)(A;;GA;;;IU)",
          SDDL_REVISION_1,
          &sd,
          nullptr
        )) {
      return nullptr;
    }
    SECURITY_ATTRIBUTES attrs {sizeof(attrs), sd, FALSE};
    HANDLE event = CreateEventW(&attrs, TRUE, signalled, name);
    if (event && GetLastError() == ERROR_ALREADY_EXISTS) {
      CloseHandle(event);
      event = nullptr;
    }
    LocalFree(sd);
    return event;
  }

  inline bool take(const wchar_t *name) {
    HANDLE e = OpenEventW(READ_CONTROL | SYNCHRONIZE | EVENT_MODIFY_STATE, FALSE, name);
    if (!e) {
      return false;
    }
    PSID owner = nullptr;
    PSECURITY_DESCRIPTOR sd = nullptr;
    bool ok = GetSecurityInfo(e, SE_KERNEL_OBJECT, OWNER_SECURITY_INFORMATION, &owner, nullptr, nullptr, nullptr, &sd) == ERROR_SUCCESS && owner;
    if (ok && !IsWellKnownSid(owner, WinBuiltinAdministratorsSid) && !IsWellKnownSid(owner, WinLocalSystemSid)) {
      HANDLE token = nullptr;
      alignas(TOKEN_USER) unsigned char user[sizeof(TOKEN_USER) + SECURITY_MAX_SID_SIZE] {};
      DWORD size = 0;
      ok = OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &token) && GetTokenInformation(token, TokenUser, user, sizeof(user), &size) && EqualSid(owner, reinterpret_cast<TOKEN_USER *>(user)->User.Sid);
      if (token) {
        CloseHandle(token);
      }
    }
    if (sd) {
      LocalFree(sd);
    }
    ok = ok && WaitForSingleObject(e, 0) == WAIT_OBJECT_0 && ResetEvent(e);
    CloseHandle(e);
    return ok;
  }

  inline Mode take_protection() {
    if (take(global_screen) || take(screen)) {
      return Mode::lock;
    }
    return (take(global_curtain) || take(curtain)) ? Mode::cover : Mode::none;
  }
}  // namespace vv::update
#endif
