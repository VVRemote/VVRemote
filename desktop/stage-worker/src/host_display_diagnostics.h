#pragma once

#include <nlohmann/json.hpp>
#if defined(_WIN32)
#include "host_display_scale.h"
#include <windows.h>
#include <cfgmgr32.h>
#include <psapi.h>
#include <tlhelp32.h>
#include <algorithm>
#include <cwchar>
#include <vector>
#endif

namespace vibe::host_daemon {
#if defined(_WIN32)
  namespace display_diag {
    using nlohmann::json;
    inline constexpr UINT32 max_displays = 32;

    // Query only the active paths. Never attach to the driver, open a
    // duplication session or apply a desktop mode while exporting a report.
    inline void interfaces(json &report) {
      GUID id {0xe5bcc234, 0x1e0c, 0x418a, {0xa0,0xd4,0xef,0x8b,0x75,0x01,0x41,0x4d}};
      constexpr auto present = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
      ULONG length = 0;
      if (CM_Get_Device_Interface_List_SizeW(&length, &id, nullptr, present) != CR_SUCCESS ||
          !length || length > 65536) return;
      std::vector<wchar_t> paths(length);
      if (CM_Get_Device_Interface_ListW(&id, nullptr, paths.data(), length, present) != CR_SUCCESS) return;
      unsigned count = 0;
      for (auto p = paths.begin(); p != paths.end() && *p;) {
        p = std::find(p, paths.end(), L'\0');
        if (p == paths.end()) return;
        ++count;
        ++p;
      }
      report["sudovda_interfaces"] = count;
    }

    struct Scale {
      DISPLAYCONFIG_DEVICE_INFO_HEADER header {};
      DisplayScaleRange offsets {};
    };
    template<class Query>
    json screen(const DISPLAYCONFIG_PATH_INFO &path, const std::vector<DISPLAYCONFIG_MODE_INFO> &modes,
                Query query) {
      const auto &src = path.sourceInfo;
      const auto &dst = path.targetInfo;
      const auto tech = dst.outputTechnology;
      json out {{"technology", static_cast<uint32_t>(tech)}, {"rotation", static_cast<uint32_t>(dst.rotation)},
                {"available", dst.targetAvailable != FALSE}};
      if (src.modeInfoIdx < modes.size()) {
        const auto &mode = modes[src.modeInfoIdx];
        if (mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE && mode.id == src.id &&
            mode.adapterId.HighPart == src.adapterId.HighPart && mode.adapterId.LowPart == src.adapterId.LowPart) {
          const auto &s = mode.sourceMode;
          out["width"] = s.width;
          out["height"] = s.height;
          out["x"] = s.position.x;
          out["y"] = s.position.y;
          out["primary"] = !s.position.x && !s.position.y;
        }
      }
      const auto rate = dst.refreshRate;
      if (rate.Numerator && rate.Denominator)
        out["refresh_millihz"] = (uint64_t(rate.Numerator) * 1000 + rate.Denominator / 2) / rate.Denominator;
      Scale dpi {};
      dpi.header = {static_cast<DISPLAYCONFIG_DEVICE_INFO_TYPE>(-3), sizeof(dpi), src.adapterId, src.id};
      if (query(&dpi.header) == ERROR_SUCCESS && dpi.offsets.valid())
        out["scale_percent"] = dpi.offsets.percent();
      // SudoVDA can present as HDMI. Classify the target locally and retain
      // only booleans. Device paths contain a stable machine identifier.
      DISPLAYCONFIG_TARGET_DEVICE_NAME name {};
      name.header = {DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, sizeof(name), dst.adapterId, dst.id};
      if (query(&name.header) == ERROR_SUCCESS) {
        constexpr wchar_t prefix[] = L"\\\\?\\DISPLAY#SMKD1CE#";
        const bool sudo = _wcsnicmp(name.monitorDevicePath, prefix, std::size(prefix) - 1) == 0 ||
                          _wcsicmp(name.monitorFriendlyDeviceName, L"VV Remote") == 0;
        out["sudovda"] = sudo;
        out["virtual"] = sudo || tech == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_VIRTUAL;
      } else if (tech == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_VIRTUAL) {
        out["virtual"] = true;
      }
      return out;
    }

    inline void topology(json &report) {
      constexpr auto flags = QDC_ONLY_ACTIVE_PATHS;
      LONG status = ERROR_INSUFFICIENT_BUFFER;
      for (unsigned attempt = 0; attempt < 3; ++attempt) {
        UINT32 n = 0, m = 0;
        status = GetDisplayConfigBufferSizes(flags, &n, &m);
        if (status != ERROR_SUCCESS) break;
        if (n > 1024 || m > 4096) { status = ERROR_BUFFER_OVERFLOW; break; }
        std::vector<DISPLAYCONFIG_PATH_INFO> paths(n);
        std::vector<DISPLAYCONFIG_MODE_INFO> modes(m);
        if (n) status = QueryDisplayConfig(flags, &n, paths.data(), &m, modes.data(), nullptr);
        if (status == ERROR_INSUFFICIENT_BUFFER) continue;
        if (status != ERROR_SUCCESS) break;
        modes.resize(m);
        report["active_targets"] = n;
        report["displays_truncated"] = n > max_displays;
        auto &rows = report["displays"] = json::array();
        for (UINT32 i = 0; i < std::min(n, max_displays); ++i)
          rows.push_back(screen(paths[i], modes, DisplayConfigGetDeviceInfo));
        return;
      }
      report["display_error"] = status;
    }

    inline bool memory(HANDLE process, PROCESS_MEMORY_COUNTERS_EX &out) noexcept {
      out.cb = sizeof(out);
      return K32GetProcessMemoryInfo(process, reinterpret_cast<PROCESS_MEMORY_COUNTERS *>(&out), sizeof(out));
    }

    inline void process_time(json &report, HANDLE process, const char *field) {
      FILETIME started {}, stopped {}, kernel {}, user {};
      if (!GetProcessTimes(process, &started, &stopped, &kernel, &user)) return;
      const auto ticks = [](FILETIME t) { return (uint64_t(t.dwHighDateTime) << 32) | t.dwLowDateTime; };
      report[field] = (ticks(kernel) + ticks(user)) / 10;
    }

    inline void process_memory(json &report) {
      process_time(report, GetCurrentProcess(), "host_cpu_us");
      report["logical_processors"] = GetActiveProcessorCount(ALL_PROCESSOR_GROUPS);
      PROCESS_MEMORY_COUNTERS_EX counters {};
      if (memory(GetCurrentProcess(), counters)) {
        report["host_private_bytes"] = counters.PrivateUsage;
        report["host_working_set_bytes"] = counters.WorkingSetSize;
      }
      DWORD session = 0;
      if (!ProcessIdToSessionId(GetCurrentProcessId(), &session)) return;
      const auto snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
      if (snapshot == INVALID_HANDLE_VALUE) return;
      PROCESSENTRY32W item {};
      item.dwSize = sizeof(item);
      bool sampled = false;
      if (Process32FirstW(snapshot, &item)) {
        unsigned checked = 0;
        do {
          DWORD other = 0;
          if (_wcsicmp(item.szExeFile, L"dwm.exe") == 0 &&
              ProcessIdToSessionId(item.th32ProcessID, &other) && other == session) {
            if (const auto process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, item.th32ProcessID)) {
              process_time(report, process, "dwm_cpu_us");
              sampled = memory(process, counters);
              CloseHandle(process);
            }
            break;
          }
        } while (++checked < 16384 && Process32NextW(snapshot, &item));
      }
      CloseHandle(snapshot);
      if (sampled) {
        report["dwm_private_bytes"] = counters.PrivateUsage;
        report["dwm_working_set_bytes"] = counters.WorkingSetSize;
      }
    }
  }
#endif

  inline nlohmann::json display_diagnostics() {
    auto report = nlohmann::json::object();
#if defined(_WIN32)
    const auto ntdll = GetModuleHandleW(L"ntdll.dll");
    using Version = LONG(WINAPI *)(OSVERSIONINFOW *);
    OSVERSIONINFOW version {};
    version.dwOSVersionInfoSize = sizeof(version);
    if (ntdll) {
      const auto read = reinterpret_cast<Version>(GetProcAddress(ntdll, "RtlGetVersion"));
      if (read && !read(&version)) report["os_build"] = version.dwBuildNumber;
    }
    display_diag::interfaces(report);
    display_diag::topology(report);
    display_diag::process_memory(report);
#endif
    return report;
  }
}
