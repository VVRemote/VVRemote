/**
 * Select and secure the Windows machine store before reading any host state.
 * The supervisor alone can switch a service-owned store to another user.
 */
#pragma once

#if defined(_WIN32)
  #include "src/platform/windows/host_state_files.h"

  #include <shlobj.h>

namespace vibe::host_storage {

  inline Path machine_directory() {
    wchar_t path[MAX_PATH] {};
    if (FAILED(SHGetFolderPathW(nullptr, CSIDL_COMMON_APPDATA, nullptr, SHGFP_TYPE_CURRENT, path))) {
      throw std::runtime_error("Cannot locate host data");
    }
    return Path(path) / L"VVRemote";
  }

  inline bool prepare_directory(const Path &dir, const std::wstring &sid, bool service = false, bool *secured_parent = nullptr) {
    if (dir.empty() || !dir.is_absolute() || dir == dir.root_path()) {
      return false;
    }
    const Permissions folder(sid, true), file(sid);
    auto attrs = folder.attributes();
    if (!CreateDirectoryW(dir.c_str(), &attrs) && GetLastError() != ERROR_ALREADY_EXISTS) {
      return false;
    }

    // Pin the directory against renames, reject junctions, and use a
    // MAXIMUM_ALLOWED handle so SetSecurityInfo does not propagate to unrelated
    // existing files (e.g. previously received downloads).
    Handle parent(CreateFileW(dir.c_str(), MAXIMUM_ALLOWED, FILE_SHARE_READ | FILE_SHARE_WRITE, nullptr, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT, nullptr));
    if (!parent || !ordinary_object(parent.value, true)) {
      return false;
    }
    BYTE system_sid[SECURITY_MAX_SID_SIZE] {};
    DWORD cb = sizeof(system_sid);
    if (service && !CreateWellKnownSid(WinLocalSystemSid, nullptr, system_sid, &cb)) {
      return false;
    }
    PSID owner = service ? system_sid : nullptr;
    if (!folder.protect(parent.value, owner)) {
      return false;
    }
    if (secured_parent) {
      *secured_parent = true;
    }
    bool secured = true;
    for (auto name : {L"host_identity.pkcs8", L"host_daemon_state.json"}) {
      // Old releases protected each file separately and used a predictable
      // .tmp. Inheritance alone cannot repair these on upgrade.
      for (auto suffix : {L"", L".tmp", L".new"}) {
        if (!protect_existing_file(dir / (std::wstring(name) + suffix), file, owner)) {
          secured = false;
        }
      }
    }
    // The display broker shares the parent, and needs the active user to
    // retain access when a session is handed over.
    for (auto name : {L"physical_display_topology.bin", L"privacy_display_state.bin"}) {
      if (!protect_existing_file(dir / name, file, owner)) {
        secured = false;
      }
    }
    return secured;
  }

  inline bool prepare_service_directory(HANDLE host_token = nullptr) noexcept {
    try {
      return prepare_directory(machine_directory(), user_sid(host_token), true);
    } catch (...) {
      return false;
    }
  }

  inline bool present(const Path &path) {
    if (GetFileAttributesW(path.c_str()) != INVALID_FILE_ATTRIBUTES) {
      return true;
    }
    const DWORD error = GetLastError();
    if (error == ERROR_FILE_NOT_FOUND || error == ERROR_PATH_NOT_FOUND) {
      return false;
    }
    throw std::runtime_error("Cannot check host data");
  }

  inline void migrate_profile(const Path &shared, const Path &profile) {
    // Never scan other users' profiles or take a pairing list from a different
    // identity. An interrupted copy may finish only with the identical key.
    const auto key = shared / L"host_identity.pkcs8", state = shared / L"host_daemon_state.json";
    if (profile.empty() || shared == profile || present(state)) {
      return;
    }
    const auto old_key = profile / key.filename(), old_state = profile / state.filename();
    if (!present(old_key)) {
      return;
    }
    if (!prepare_directory(profile, user_sid())) {
      throw std::runtime_error("Cannot protect old host data");
    }
    const auto source_key = read_file(old_key), saved_key = read_file(key);
    if (!source_key || (saved_key && *saved_key != *source_key)) {
      return;
    }
    const auto source_state = read_file(old_state);
    if ((!saved_key && !write_atomic(key, *source_key, false)) ||
        (source_state && !write_atomic(state, *source_state, false))) {
      throw std::runtime_error("Cannot import old host data");
    }
  }

  inline Path private_directory(const Path &dir, bool custom = false) {
    const auto absolute = std::filesystem::absolute(dir).lexically_normal();
    // An override names a dedicated store. Never apply a host ACL to a
    // nonempty, unrelated parent such as the user's entire temporary folder.
    if (custom && present(absolute) && !std::filesystem::is_empty(absolute) &&
        !present(absolute / L"host_identity.pkcs8") && !present(absolute / L"host_daemon_state.json")) {
      throw std::runtime_error("Host override is not a dedicated directory");
    }
    std::filesystem::create_directories(absolute.parent_path());
    if (!prepare_directory(absolute, user_sid())) {
      throw std::runtime_error("Cannot protect host directory");
    }
    return absolute;
  }

  inline Path select_directory(const Path &profile, bool self_test) {
    if (const auto *override_dir = _wgetenv(L"VIBE_HOST_CONFIG_DIR"); override_dir && *override_dir) {
      return private_directory(override_dir, true);
    }
    if (self_test) {
      const auto test_dir = std::filesystem::temp_directory_path() /
                            (L"vv-host-test-" + std::to_wstring(GetCurrentProcessId()) + L"-" + std::to_wstring(GetTickCount64()));
      if (present(test_dir)) {
        throw std::runtime_error("Host test directory already exists");
      }
      auto dir = private_directory(test_dir);
      if (_wputenv_s(L"VIBE_HOST_CONFIG_DIR", dir.c_str()) != 0) {
        throw std::runtime_error("Cannot isolate host test directory");
      }
      return dir;
    }
    const auto shared = machine_directory();
    const auto sid = user_sid();
    bool secured_parent = false;
    if (prepare_directory(shared, sid, false, &secured_parent)) {
      if (sid != L"S-1-5-18") {
        migrate_profile(shared, profile);
      }
      return shared;
    }
    // A standalone, non-elevated installation may have no access to the
    // machine store. Never silently change an installed service's identity.
    if (!secured_parent && sid != L"S-1-5-18") {
      const auto scm = OpenSCManagerW(nullptr, nullptr, SC_MANAGER_CONNECT);
      if (scm) {
        const auto svc = OpenServiceW(scm, L"VVRemoteHostService", SERVICE_QUERY_STATUS);
        const bool standalone = !svc && GetLastError() == ERROR_SERVICE_DOES_NOT_EXIST;
        if (svc) {
          CloseServiceHandle(svc);
        }
        CloseServiceHandle(scm);
        if (standalone) {
          return private_directory(profile);
        }
      }
    }
    throw std::runtime_error("Cannot protect machine host directory");
  }

}  // namespace vibe::host_storage
#endif
