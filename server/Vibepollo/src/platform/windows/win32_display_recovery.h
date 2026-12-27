/**
 * @file src/platform/windows/win32_display_recovery.h
 * @brief Cross-session physical monitor topology persistence (`physical_display_topology.bin`),
 *        SudoVDA virtual target filtering, post-unplug multi-tier physical restore cascade, and
 *        active-console Privacy Screen isolation/recovery sync (`privacy_display_state.bin`).
 */
#pragma once

#if defined(_WIN32)
  #ifndef WIN32_LEAN_AND_MEAN
    #define WIN32_LEAN_AND_MEAN
  #endif
  #ifndef NOMINMAX
    #define NOMINMAX
  #endif
  #include <windows.h>
  #include <aclapi.h>
  #include <cfgmgr32.h>
  #include <sddl.h>
  #include <winioctl.h>

  #include <cstddef>
  #include <cstdint>
  #include <cstdlib>
  #include <cstring>
  #include <cwchar>
  #include <filesystem>
  #include <fstream>
  #include <vector>

namespace platf::display_recovery {

  inline constexpr uint32_t kSavedTopologyMagic = 0x56564454U;  // "VVDT"
  inline constexpr uint32_t kCrossSessionStateMagic = 0x56565053U;  // "VVPS"
  inline constexpr GUID kSudoVdaInterfaceGuid {
    0xe5bcc234, 0x1e0c, 0x418a, {0xa0, 0xd4, 0xef, 0x8b, 0x75, 0x01, 0x41, 0x4d}
  };

  enum class CrossSessionDisplayMode : uint32_t {
    Clean = 0,
    RestorePhysicalNeeded = 1,
    IsolateVirtual = 2,
    EmergencyUnlockRequested = 3,
  };

  struct SavedTopologyHeader {
    uint32_t magic = kSavedTopologyMagic;
    uint32_t path_struct_bytes = sizeof(DISPLAYCONFIG_PATH_INFO);
    uint32_t mode_struct_bytes = sizeof(DISPLAYCONFIG_MODE_INFO);
    uint32_t path_count = 0;
    uint32_t mode_count = 0;
  };

  struct CrossSessionDisplayState {
    uint32_t magic = kCrossSessionStateMagic;
    uint32_t mode = static_cast<uint32_t>(CrossSessionDisplayMode::Clean);
    LUID adapter {};
    UINT32 target_id = 0;
    GUID guid {};
    uint32_t owner_pid = 0;
  };

  inline bool is_owner_process_alive(uint32_t pid) noexcept {
    if (pid == 0U) return true;
    HANDLE proc = OpenProcess(SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
    if (proc == nullptr) {
      return GetLastError() == ERROR_ACCESS_DENIED;
    }
    const bool alive = (WaitForSingleObject(proc, 0) == WAIT_TIMEOUT);
    CloseHandle(proc);
    return alive;
  }

  inline void apply_shared_file_acl(const std::filesystem::path &target) noexcept {
    std::error_code ec;
    if (!std::filesystem::exists(target, ec)) return;
    PSECURITY_DESCRIPTOR sd = nullptr;
    if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(
          L"D:P(A;OICI;GA;;;SY)(A;OICI;GA;;;BA)(A;OICI;GRGWGXSD;;;AU)",
          SDDL_REVISION_1, &sd, nullptr)) {
      return;
    }
    BOOL present = FALSE, defaulted = FALSE;
    PACL dacl = nullptr;
    if (GetSecurityDescriptorDacl(sd, &present, &dacl, &defaulted) && present && dacl != nullptr) {
      std::wstring wide = target.wstring();
      (void) SetNamedSecurityInfoW(
        wide.data(), SE_FILE_OBJECT,
        DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
        nullptr, nullptr, dacl, nullptr
      );
    }
    LocalFree(sd);
  }

  inline std::filesystem::path shared_display_state_dir() noexcept {
    if (const char *override_dir = std::getenv("VIBE_HOST_CONFIG_DIR");
        override_dir != nullptr && override_dir[0] != '\0') {
      std::error_code ec;
      std::filesystem::path p(override_dir);
      std::filesystem::create_directories(p, ec);
      return p;
    }
    wchar_t prog_data[MAX_PATH] {};
    const DWORD n = GetEnvironmentVariableW(L"PROGRAMDATA", prog_data, MAX_PATH);
    std::filesystem::path dir = (n > 0 && n < MAX_PATH)
      ? (std::filesystem::path(prog_data) / "VVRemote")
      : std::filesystem::path(L"C:\\ProgramData\\VVRemote");
    std::error_code ec;
    std::filesystem::create_directories(dir, ec);
    apply_shared_file_acl(dir);
    return dir;
  }

  inline bool wcs_icontains_ascii(const wchar_t *haystack, const wchar_t *needle_lower) noexcept {
    if (!haystack || !needle_lower || needle_lower[0] == L'\0') return false;
    for (std::size_t i = 0; haystack[i] != L'\0'; ++i) {
      std::size_t j = 0;
      while (needle_lower[j] != L'\0' && haystack[i + j] != L'\0') {
        wchar_t c = haystack[i + j];
        if (c >= L'A' && c <= L'Z') c = static_cast<wchar_t>(c - L'A' + L'a');
        if (c != needle_lower[j]) break;
        ++j;
      }
      if (needle_lower[j] == L'\0') return true;
    }
    return false;
  }

  inline bool is_sudovda_target(LUID adapter, UINT32 target_id) noexcept {
    DISPLAYCONFIG_TARGET_DEVICE_NAME tname {};
    tname.header.type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
    tname.header.size = sizeof(tname);
    tname.header.adapterId = adapter;
    tname.header.id = target_id;
    if (DisplayConfigGetDeviceInfo(&tname.header) != ERROR_SUCCESS) {
      return false;
    }
    return wcs_icontains_ascii(tname.monitorDevicePath, L"sudovda") ||
           _wcsicmp(tname.monitorFriendlyDeviceName, L"VV Remote") == 0;
  }

  inline bool has_non_virtual_target(const DISPLAYCONFIG_PATH_INFO *paths, std::size_t count) noexcept {
    if (!paths || count == 0) return false;
    for (std::size_t i = 0; i < count; ++i) {
      if (!is_sudovda_target(paths[i].targetInfo.adapterId, paths[i].targetInfo.id)) {
        return true;
      }
    }
    return false;
  }

  inline bool snapshot_active_topology(
    std::vector<DISPLAYCONFIG_PATH_INFO> &paths,
    std::vector<DISPLAYCONFIG_MODE_INFO> &modes
  ) noexcept {
    for (int attempt = 0; attempt < 3; ++attempt) {
      UINT32 n = 0, m = 0;
      if (GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &n, &m) != ERROR_SUCCESS || n == 0) {
        return false;
      }
      paths.resize(n);
      modes.resize(m);
      const LONG rc = QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &n, paths.data(), &m, modes.data(), nullptr);
      if (rc == ERROR_INSUFFICIENT_BUFFER) continue;
      if (rc != ERROR_SUCCESS || n == 0) return false;
      paths.resize(n);
      modes.resize(m);
      return true;
    }
    return false;
  }

  inline bool has_active_physical_display() noexcept {
    std::vector<DISPLAYCONFIG_PATH_INFO> paths;
    std::vector<DISPLAYCONFIG_MODE_INFO> modes;
    return snapshot_active_topology(paths, modes) && has_non_virtual_target(paths.data(), paths.size());
  }

  inline bool apply_topology(
    std::vector<DISPLAYCONFIG_PATH_INFO> &paths,
    std::vector<DISPLAYCONFIG_MODE_INFO> &modes
  ) noexcept {
    return !paths.empty() &&
           SetDisplayConfig(
             static_cast<UINT32>(paths.size()), paths.data(),
             static_cast<UINT32>(modes.size()), modes.data(),
             SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES
           ) == ERROR_SUCCESS;
  }

  inline void save_physical_topology(
    const std::vector<DISPLAYCONFIG_PATH_INFO> &paths,
    const std::vector<DISPLAYCONFIG_MODE_INFO> &modes
  ) noexcept {
    if (paths.empty() || paths.size() > 64U || modes.size() > 256U) return;
    if (!has_non_virtual_target(paths.data(), paths.size())) return;

    const auto dir = shared_display_state_dir();
    const auto dst = dir / "physical_display_topology.bin";
    const auto tmp = dir / ("physical_display_topology.bin." + std::to_string(GetCurrentProcessId()) + ".tmp");
    SavedTopologyHeader hdr {};
    hdr.path_count = static_cast<uint32_t>(paths.size());
    hdr.mode_count = static_cast<uint32_t>(modes.size());
    {
      std::ofstream ofs(tmp, std::ios::binary | std::ios::trunc);
      if (!ofs.is_open()) return;
      ofs.write(reinterpret_cast<const char *>(&hdr), sizeof(hdr));
      ofs.write(reinterpret_cast<const char *>(paths.data()),
                static_cast<std::streamsize>(paths.size() * sizeof(DISPLAYCONFIG_PATH_INFO)));
      if (!modes.empty()) {
        ofs.write(reinterpret_cast<const char *>(modes.data()),
                  static_cast<std::streamsize>(modes.size() * sizeof(DISPLAYCONFIG_MODE_INFO)));
      }
      if (!ofs.good()) return;
    }
    std::error_code ec;
    std::filesystem::rename(tmp, dst, ec);
    if (ec) {
      std::filesystem::copy_file(tmp, dst, std::filesystem::copy_options::overwrite_existing, ec);
      std::filesystem::remove(tmp, ec);
    }
    apply_shared_file_acl(dst);
  }

  inline bool load_physical_topology(
    std::vector<DISPLAYCONFIG_PATH_INFO> &paths,
    std::vector<DISPLAYCONFIG_MODE_INFO> &modes
  ) noexcept {
    const auto src = shared_display_state_dir() / "physical_display_topology.bin";
    std::ifstream ifs(src, std::ios::binary);
    if (!ifs.is_open()) return false;
    SavedTopologyHeader hdr {};
    ifs.read(reinterpret_cast<char *>(&hdr), sizeof(hdr));
    if (!ifs.good() || hdr.magic != kSavedTopologyMagic ||
        hdr.path_struct_bytes != sizeof(DISPLAYCONFIG_PATH_INFO) ||
        hdr.mode_struct_bytes != sizeof(DISPLAYCONFIG_MODE_INFO) ||
        hdr.path_count == 0 || hdr.path_count > 64U || hdr.mode_count > 256U) {
      return false;
    }
    std::vector<DISPLAYCONFIG_PATH_INFO> p(hdr.path_count);
    std::vector<DISPLAYCONFIG_MODE_INFO> m(hdr.mode_count);
    ifs.read(reinterpret_cast<char *>(p.data()),
             static_cast<std::streamsize>(p.size() * sizeof(DISPLAYCONFIG_PATH_INFO)));
    if (hdr.mode_count > 0) {
      ifs.read(reinterpret_cast<char *>(m.data()),
               static_cast<std::streamsize>(m.size() * sizeof(DISPLAYCONFIG_MODE_INFO)));
    }
    if (!ifs.good() && !ifs.eof()) return false;
    paths = std::move(p);
    modes = std::move(m);
    return true;
  }

  inline void unplug_sudovda_guid_best_effort(const GUID &guid) noexcept {
    GUID zero {};
    if (std::memcmp(&guid, &zero, sizeof(GUID)) == 0) return;
    ULONG n = 0;
    GUID iface = kSudoVdaInterfaceGuid;
    if (CM_Get_Device_Interface_List_SizeW(&n, &iface, nullptr, CM_GET_DEVICE_INTERFACE_LIST_PRESENT) != CR_SUCCESS ||
        n < 2 || n > 65536) {
      return;
    }
    std::vector<wchar_t> path(n);
    if (CM_Get_Device_Interface_ListW(&iface, nullptr, path.data(), n, CM_GET_DEVICE_INTERFACE_LIST_PRESENT) != CR_SUCCESS) {
      return;
    }
    for (const wchar_t *entry = path.data(); *entry != L'\0'; entry += std::wcslen(entry) + 1U) {
      HANDLE h = CreateFileW(entry, GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE,
                             nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
      if (h == INVALID_HANDLE_VALUE) continue;
      GUID g = guid;
      DWORD recv = 0;
      (void) DeviceIoControl(
        h, CTL_CODE(FILE_DEVICE_UNKNOWN, 0x801, METHOD_BUFFERED, FILE_ANY_ACCESS),
        &g, sizeof(g), nullptr, 0, &recv, nullptr
      );
      CloseHandle(h);
    }
  }

  inline bool restore_physical_displays(
    const std::vector<DISPLAYCONFIG_PATH_INFO> *mem_paths = nullptr,
    const std::vector<DISPLAYCONFIG_MODE_INFO> *mem_modes = nullptr
  ) noexcept {
    if (mem_paths && mem_modes && has_non_virtual_target(mem_paths->data(), mem_paths->size())) {
      auto p = *mem_paths;
      auto m = *mem_modes;
      if (apply_topology(p, m) && has_active_physical_display()) return true;
    }
    {
      std::vector<DISPLAYCONFIG_PATH_INFO> saved_p;
      std::vector<DISPLAYCONFIG_MODE_INFO> saved_m;
      if (load_physical_topology(saved_p, saved_m) && apply_topology(saved_p, saved_m) &&
          has_active_physical_display()) {
        return true;
      }
    }
    if (has_active_physical_display()) return true;

    constexpr UINT32 kFallbackFlags[] = {
      SDC_APPLY | SDC_USE_DATABASE_CURRENT,
      SDC_APPLY | SDC_TOPOLOGY_EXTEND | SDC_ALLOW_CHANGES,
      SDC_APPLY | SDC_TOPOLOGY_INTERNAL | SDC_ALLOW_CHANGES,
      SDC_APPLY | SDC_TOPOLOGY_EXTERNAL | SDC_ALLOW_CHANGES,
      SDC_APPLY | SDC_TOPOLOGY_CLONE | SDC_ALLOW_CHANGES,
    };
    for (UINT32 flags : kFallbackFlags) {
      (void) SetDisplayConfig(0, nullptr, 0, nullptr, flags);
      if (has_active_physical_display()) return true;
    }
    return has_active_physical_display();
  }

  inline bool isolate_target_in_current_session(LUID adapter, UINT32 target_id) noexcept {
    std::vector<DISPLAYCONFIG_PATH_INFO> paths;
    std::vector<DISPLAYCONFIG_MODE_INFO> modes;
    if (!snapshot_active_topology(paths, modes)) return false;
    if (has_non_virtual_target(paths.data(), paths.size())) {
      save_physical_topology(paths, modes);
    }
    for (auto route : paths) {
      if (route.targetInfo.adapterId.HighPart != adapter.HighPart ||
          route.targetInfo.adapterId.LowPart != adapter.LowPart ||
          route.targetInfo.id != target_id) {
        continue;
      }
      const auto src_idx = route.sourceInfo.modeInfoIdx;
      const auto tgt_idx = route.targetInfo.modeInfoIdx;
      if (src_idx >= modes.size() || tgt_idx >= modes.size()) return false;
      auto screen = modes[src_idx];
      if (screen.infoType != DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE ||
          modes[tgt_idx].infoType != DISPLAYCONFIG_MODE_INFO_TYPE_TARGET) {
        return false;
      }
      screen.sourceMode.position = {0, 0};
      route.sourceInfo.modeInfoIdx = 0;
      route.targetInfo.modeInfoIdx = 1;
      DISPLAYCONFIG_MODE_INFO pair[2] = {screen, modes[tgt_idx]};
      if (SetDisplayConfig(1, &route, 2, pair,
                           SDC_VALIDATE | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES) == ERROR_SUCCESS &&
          SetDisplayConfig(1, &route, 2, pair,
                           SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES) == ERROR_SUCCESS) {
        return true;
      }
    }
    return false;
  }

  inline void write_cross_session_display_state(
    CrossSessionDisplayMode mode,
    LUID adapter = {},
    UINT32 target_id = 0,
    GUID guid = {}
  ) noexcept {
    const auto dir = shared_display_state_dir();
    const auto dst = dir / "privacy_display_state.bin";
    const auto tmp = dir / ("privacy_display_state.bin." + std::to_string(GetCurrentProcessId()) + ".tmp");
    CrossSessionDisplayState st {};
    st.mode = static_cast<uint32_t>(mode);
    st.adapter = adapter;
    st.target_id = target_id;
    st.guid = guid;
    st.owner_pid = (mode == CrossSessionDisplayMode::IsolateVirtual) ? GetCurrentProcessId() : 0U;
    {
      std::ofstream ofs(tmp, std::ios::binary | std::ios::trunc);
      if (!ofs.is_open()) return;
      ofs.write(reinterpret_cast<const char *>(&st), sizeof(st));
      if (!ofs.good()) return;
    }
    std::error_code ec;
    std::filesystem::rename(tmp, dst, ec);
    if (ec) {
      std::filesystem::copy_file(tmp, dst, std::filesystem::copy_options::overwrite_existing, ec);
      std::filesystem::remove(tmp, ec);
    }
    apply_shared_file_acl(dst);
  }

  inline CrossSessionDisplayState read_cross_session_display_state() noexcept {
    CrossSessionDisplayState st {};
    const auto src = shared_display_state_dir() / "privacy_display_state.bin";
    std::ifstream ifs(src, std::ios::binary);
    if (!ifs.is_open()) return st;
    CrossSessionDisplayState cand {};
    ifs.read(reinterpret_cast<char *>(&cand), sizeof(cand));
    const auto bytes = ifs.gcount();
    constexpr auto kLegacyBytes = static_cast<std::streamsize>(offsetof(CrossSessionDisplayState, owner_pid));
    if (bytes >= kLegacyBytes && cand.magic == kCrossSessionStateMagic) {
      if (bytes < static_cast<std::streamsize>(sizeof(cand))) cand.owner_pid = 0U;
      return cand;
    }
    return st;
  }

  /// Executed periodically inside the active console WTS session (`--winlogon-agent` or `vv-host-daemon`).
  /// Returns `true` if display topology was modified (signaling DXGI duplicators to rebind).
  inline bool reconcile_console_session_display(bool force_cleanup_stale = false) noexcept {
    const CrossSessionDisplayState st = read_cross_session_display_state();
    const auto mode = static_cast<CrossSessionDisplayMode>(st.mode);
    if (mode == CrossSessionDisplayMode::IsolateVirtual) {
      if (force_cleanup_stale || !is_owner_process_alive(st.owner_pid)) {
        unplug_sudovda_guid_best_effort(st.guid);
        (void) restore_physical_displays();
        write_cross_session_display_state(CrossSessionDisplayMode::Clean);
        return true;
      }
      const bool emergency_combo =
        (GetAsyncKeyState(VK_CONTROL) & 0x8000) != 0 &&
        (GetAsyncKeyState(VK_MENU) & 0x8000) != 0 &&
        (GetAsyncKeyState(VK_SHIFT) & 0x8000) != 0 &&
        (GetAsyncKeyState('P') & 0x8000) != 0;
      if (emergency_combo) {
        unplug_sudovda_guid_best_effort(st.guid);
        (void) restore_physical_displays();
        write_cross_session_display_state(CrossSessionDisplayMode::EmergencyUnlockRequested);
        return true;
      }
      if (GetSystemMetrics(SM_CMONITORS) > 1 || has_active_physical_display()) {
        return isolate_target_in_current_session(st.adapter, st.target_id);
      }
      return false;
    }
    if (mode == CrossSessionDisplayMode::EmergencyUnlockRequested &&
        (force_cleanup_stale || !is_owner_process_alive(st.owner_pid))) {
      unplug_sudovda_guid_best_effort(st.guid);
      (void) restore_physical_displays();
      write_cross_session_display_state(CrossSessionDisplayMode::Clean);
      return true;
    }
    if (mode == CrossSessionDisplayMode::RestorePhysicalNeeded) {
      unplug_sudovda_guid_best_effort(st.guid);
      if (restore_physical_displays()) {
        write_cross_session_display_state(CrossSessionDisplayMode::Clean);
        return true;
      }
    }
    return false;
  }

}  // namespace platf::display_recovery
#endif
