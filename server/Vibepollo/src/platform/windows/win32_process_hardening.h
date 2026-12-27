/**
 * @file src/platform/windows/win32_process_hardening.h
 * @brief Windows Session-0 / Medium-IL EoP Defense-in-Depth Helpers (< 240 lines):
 *        1. Protected Process Kernel Object DACL (`D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x1000;;;OW)(A;;0x1000;;;IU)`)
 *           explicitly restricting BOTH `OWNER_RIGHTS` (`OW`, `S-1-3-4`) AND `Interactive Users` (`IU`)
 *           strictly to `PROCESS_QUERY_LIMITED_INFORMATION (0x1000)` ONLY — suppressing NT `SeAccessCheck`'s
 *           implicit Owner `WRITE_DAC | READ_CONTROL` grant while stripping `PROCESS_VM_READ (0x0010)`,
 *           `PROCESS_VM_WRITE`, `PROCESS_CREATE_THREAD`, `PROCESS_DUP_HANDLE`, `PROCESS_TERMINATE`,
 *           `PROCESS_SUSPEND_RESUME`, `WRITE_DAC`, and `WRITE_OWNER` from same-UID `Medium-IL` processes!
 *        2. Service-spawned `LocalSystem` Owner + Protected DACL helper (`O:SYD:P...`) for `sunshinesvc`.
 *        3. Dynamic `SetProcessMitigationPolicy` (`ProcessDynamicCodePolicy`, `ProcessStrictHandleCheckPolicy`,
 *           `ProcessSignaturePolicy`, and `ProcessImageLoadPolicy`) hardening at startup.
 *        4. One-time inherited anonymous-pipe `64-bit auth_secret` delivery with immediate
 *           `SecureZeroMemory` buffer scrubbing, PEB environment erasure, and read-handle closure.
 */
#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <cwchar>
#include <string_view>

#ifdef _WIN32
  #ifndef WIN32_LEAN_AND_MEAN
    #define WIN32_LEAN_AND_MEAN
  #endif
  #include <sddl.h>
  #include <windows.h>
#endif

namespace platf::winlogon_broker {

  /// Protected Process DACL including `OWNER_RIGHTS (S-1-3-4 / OW)` restricted to `0x1000` so the
  /// process Owner SID cannot exercise implicit `WRITE_DAC` (`OpenProcess(WRITE_DAC)`) to re-open the DACL!
  inline constexpr std::string_view kAntiSameUidInjectionProcessSddlUtf8 =
    "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x1000;;;OW)(A;;0x1000;;;IU)";
  inline constexpr std::wstring_view kAntiSameUidInjectionProcessSddlW =
    L"D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x1000;;;OW)(A;;0x1000;;;IU)";

  /// Full Security Descriptor used when `sunshinesvc` (`LocalSystem`) transfers kernel object ownership to `SY`.
  inline constexpr std::string_view kServiceOwnedHostProcessSddlUtf8 =
    "O:SYD:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x1000;;;OW)(A;;0x1000;;;IU)";
  inline constexpr std::wstring_view kServiceOwnedHostProcessSddlW =
    L"O:SYD:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x1000;;;OW)(A;;0x1000;;;IU)";

  inline constexpr const wchar_t *kAuthSecretOneTimePipeEnvW = L"VIBEPOLLO_BROKER_AUTH_PIPE_H";

  /// Compile-time & unit-test verifier guaranteeing BOTH `OW` (`OWNER_RIGHTS` `S-1-3-4`) and `IU`
  /// are restricted strictly to `0x1000` (`PROCESS_QUERY_LIMITED_INFORMATION`), blocking `WRITE_DAC`
  /// self-owner escalation, `PROCESS_VM_READ`, thread/VM injection, and handle duplication.
  [[nodiscard]] constexpr bool verify_anti_same_uid_process_sddl_invariants(std::string_view sddl) noexcept {
    if (!sddl.starts_with("D:P(") && !sddl.starts_with("O:SYD:P(")) {
      return false;
    }
    if (sddl.find("(A;;GA;;;SY)") == std::string_view::npos) {
      return false;
    }
    if (sddl.find("(A;;GA;;;BA)") == std::string_view::npos) {
      return false;
    }
    if (sddl.find(";;;WD)") != std::string_view::npos || sddl.find(";;;AU)") != std::string_view::npos) {
      return false;
    }

    for (std::string_view trustee : {std::string_view(";;;OW)"), std::string_view(";;;IU)")}) {
      const auto pos = sddl.find(trustee);
      if (pos == std::string_view::npos) {
        return false;
      }
      const auto ace_start = sddl.rfind('(', pos);
      if (ace_start == std::string_view::npos) {
        return false;
      }
      const auto ace = sddl.substr(ace_start, pos - ace_start + trustee.size());
      const bool ok = (trustee == ";;;OW)") ? (ace == "(A;;0x1000;;;OW)") : (ace == "(A;;0x1000;;;IU)");
      if (!ok) {
        return false;
      }
    }
    return true;
  }

  static_assert(verify_anti_same_uid_process_sddl_invariants(kAntiSameUidInjectionProcessSddlUtf8));
  static_assert(verify_anti_same_uid_process_sddl_invariants(kServiceOwnedHostProcessSddlUtf8));

  /// Portable volatile zeroing fallback when compiling cross-platform tests outside MSVC/MinGW WinSDK.
  inline void scrub_sensitive_memory(void *ptr, std::size_t len) noexcept {
    if (!ptr || len == 0) {
      return;
    }
#if defined(_WIN32) && defined(SecureZeroMemory)
    SecureZeroMemory(ptr, len);
#else
    volatile auto *vp = static_cast<volatile unsigned char *>(ptr);
    for (std::size_t i = 0; i < len; ++i) {
      vp[i] = 0U;
    }
#endif
  }

#ifdef _WIN32
  /// Applies `D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x1000;;;OW)(A;;0x1000;;;IU)` to `process_handle`.
  inline bool apply_anti_same_uid_injection_process_dacl(HANDLE process_handle) noexcept {
    if (!process_handle) {
      return false;
    }
    PSECURITY_DESCRIPTOR sd = nullptr;
    if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(
          kAntiSameUidInjectionProcessSddlW.data(),
          SDDL_REVISION_1,
          &sd,
          nullptr
        )) {
      return false;
    }
    const BOOL ok = SetKernelObjectSecurity(process_handle, DACL_SECURITY_INFORMATION, sd);
    LocalFree(sd);
    return ok != FALSE;
  }

  /// Invoked by `sunshinesvc` (`LocalSystem`) on spawned host process handles to transfer object
  /// ownership to `SY` in addition to installing the `OWNER_RIGHTS`-clamped protected DACL.
  inline bool apply_service_owned_anti_injection_security(HANDLE process_handle) noexcept {
    if (!process_handle) {
      return false;
    }
    PSECURITY_DESCRIPTOR sd = nullptr;
    if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(
          kServiceOwnedHostProcessSddlW.data(),
          SDDL_REVISION_1,
          &sd,
          nullptr
        )) {
      return false;
    }
    const BOOL ok = SetKernelObjectSecurity(
      process_handle,
      OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
      sd
    );
    LocalFree(sd);
    return (ok != FALSE) || apply_anti_same_uid_injection_process_dacl(process_handle);
  }

  /// Self-hardens the running process against same-UID `Medium-IL` Owner `WRITE_DAC` / VM-read / injection.
  inline bool harden_current_process_dacl_against_same_uid_injection() noexcept {
    const bool dacl_ok = apply_anti_same_uid_injection_process_dacl(GetCurrentProcess());

    using FnSetProcessMitigationPolicy = BOOL(WINAPI *)(int, PVOID, SIZE_T);
    if (HMODULE k32 = GetModuleHandleW(L"kernel32.dll")) {
      if (auto *set_mitigation = reinterpret_cast<FnSetProcessMitigationPolicy>(
            GetProcAddress(k32, "SetProcessMitigationPolicy")
          )) {
        // 2 = ProcessDynamicCodePolicy (`ProhibitDynamicCode = bit 0`)
        DWORD dynamic_code_flags = 0x1U;
        (void) set_mitigation(2, &dynamic_code_flags, sizeof(dynamic_code_flags));

        // 3 = ProcessStrictHandleCheckPolicy (`RaiseException... = bit 0 | PermanentlyEnabled = bit 1`)
        DWORD strict_handle_flags = 0x3U;
        (void) set_mitigation(3, &strict_handle_flags, sizeof(strict_handle_flags));

        // 8 = ProcessSignaturePolicy (`AuditMicrosoftSignedOnly = bit 3`)
        DWORD signature_flags = 0x8U;
        (void) set_mitigation(8, &signature_flags, sizeof(signature_flags));

        // 10 = ProcessImageLoadPolicy (`NoRemoteImages = bit 0 | NoLowMandatoryLabelImages = bit 1`)
        DWORD image_load_flags = 0x3U;
        (void) set_mitigation(10, &image_load_flags, sizeof(image_load_flags));
      }
    }
    return dacl_ok;
  }

  inline bool create_one_time_auth_secret_pipe(uint64_t secret, HANDLE &out_inheritable_read_pipe) noexcept {
    out_inheritable_read_pipe = nullptr;
    if (secret == 0ULL) {
      return false;
    }

    SECURITY_ATTRIBUTES sa {};
    sa.nLength = sizeof(sa);
    sa.lpSecurityDescriptor = nullptr;
    sa.bInheritHandle = TRUE;

    HANDLE read_pipe = nullptr;
    HANDLE write_pipe = nullptr;
    if (!CreatePipe(&read_pipe, &write_pipe, &sa, 64)) {
      return false;
    }

    uint64_t staging = secret;
    DWORD written = 0;
    const BOOL ok = WriteFile(write_pipe, &staging, sizeof(staging), &written, nullptr);
    scrub_sensitive_memory(&staging, sizeof(staging));
    CloseHandle(write_pipe);

    if (!ok || written != sizeof(uint64_t)) {
      CloseHandle(read_pipe);
      return false;
    }
    out_inheritable_read_pipe = read_pipe;
    return true;
  }

  inline bool consume_one_time_auth_secret_from_pipe_handle(HANDLE read_pipe, uint64_t &out_secret) noexcept {
    out_secret = 0ULL;
    if (!read_pipe || read_pipe == INVALID_HANDLE_VALUE) {
      return false;
    }

    std::array<uint8_t, sizeof(uint64_t)> staging {};
    DWORD total = 0;
    while (total < staging.size()) {
      DWORD got = 0;
      if (!ReadFile(read_pipe, staging.data() + total, static_cast<DWORD>(staging.size() - total), &got, nullptr) ||
          got == 0) {
        break;
      }
      total += got;
    }
    CloseHandle(read_pipe);

    if (total != sizeof(uint64_t)) {
      scrub_sensitive_memory(staging.data(), staging.size());
      return false;
    }
    uint64_t val = 0ULL;
    std::memcpy(&val, staging.data(), sizeof(val));
    scrub_sensitive_memory(staging.data(), staging.size());
    if (val == 0ULL) {
      return false;
    }
    out_secret = val;
    return true;
  }

  inline bool consume_inherited_one_time_auth_secret_env(uint64_t &out_secret) noexcept {
    out_secret = 0ULL;
    wchar_t raw_h[64] {};
    const DWORD n = GetEnvironmentVariableW(kAuthSecretOneTimePipeEnvW, raw_h, static_cast<DWORD>(std::size(raw_h)));
    (void) SetEnvironmentVariableW(kAuthSecretOneTimePipeEnvW, nullptr);
    if (n == 0 || n >= std::size(raw_h)) {
      scrub_sensitive_memory(raw_h, sizeof(raw_h));
      return false;
    }
    uintptr_t handle_val = 0;
    for (DWORD i = 0; i < n; ++i) {
      const wchar_t ch = raw_h[i];
      if (ch < L'0' || ch > L'9') {
        scrub_sensitive_memory(raw_h, sizeof(raw_h));
        return false;
      }
      handle_val = handle_val * 10U + static_cast<uintptr_t>(ch - L'0');
    }
    scrub_sensitive_memory(raw_h, sizeof(raw_h));
    if (handle_val == 0) {
      return false;
    }
    return consume_one_time_auth_secret_from_pipe_handle(reinterpret_cast<HANDLE>(handle_val), out_secret);
  }
#endif

}  // namespace platf::winlogon_broker
