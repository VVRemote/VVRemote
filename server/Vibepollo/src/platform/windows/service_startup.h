#pragma once

#include <array>
#include <string>
#include <vector>
#include <Windows.h>
#include <shellapi.h>

namespace service_ctrl {
  struct startup_state {
    bool status = false;
    bool installed = false;
    bool can_change = false;
    bool automatic = false;
    bool requires_uac_prompt = false;
    DWORD start_type = SERVICE_NO_CHANGE;
    DWORD error_code = ERROR_SUCCESS;
    std::string error;
  };

  namespace startup_detail {
    inline std::wstring resolve_broker_service_exe() {
      std::array<wchar_t, MAX_PATH> host_path {};
      const DWORD n = GetModuleFileNameW(nullptr, host_path.data(), static_cast<DWORD>(host_path.size()));
      if (n == 0 || n >= host_path.size()) {
        return L"tools\\sunshinesvc.exe";
      }
      std::wstring dir(host_path.data(), n);
      const auto slash = dir.find_last_of(L"\\/");
      if (slash != std::wstring::npos) {
        dir.resize(slash);
      }
      std::wstring candidate = dir + L"\\tools\\sunshinesvc.exe";
      if (GetFileAttributesW(candidate.c_str()) != INVALID_FILE_ATTRIBUTES) {
        return candidate;
      }
      return L"tools\\sunshinesvc.exe";
    }

    inline bool has_broker_helper_binary() noexcept {
      const std::wstring exe = resolve_broker_service_exe();
      return GetFileAttributesW(exe.c_str()) != INVALID_FILE_ATTRIBUTES;
    }

    /**
     * @brief Invokes a targeted one-shot UAC elevation (`ShellExecuteExW(L"runas")`) ONLY when
     *        installing the broker service or toggling boot auto-start (`SERVICE_AUTO_START <-> SERVICE_DEMAND_START`).
     *        Normal starting, stopping, and streaming NEVER invoke this!
     */
    inline DWORD run_elevated_autostart_helper(bool automatic) {
      const std::wstring exe = resolve_broker_service_exe();
      const wchar_t *arg = automatic ? L"--set-autostart=auto" : L"--set-autostart=manual";

      SHELLEXECUTEINFOW sei {};
      sei.cbSize = sizeof(sei);
      sei.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
      sei.lpVerb = L"runas";
      sei.lpFile = exe.c_str();
      sei.lpParameters = arg;
      sei.nShow = SW_HIDE;

      if (!ShellExecuteExW(&sei)) {
        return GetLastError();
      }
      if (!sei.hProcess) {
        return ERROR_GEN_FAILURE;
      }
      WaitForSingleObject(sei.hProcess, 30000);
      DWORD exit_code = ERROR_GEN_FAILURE;
      GetExitCodeProcess(sei.hProcess, &exit_code);
      CloseHandle(sei.hProcess);
      return exit_code;
    }

    inline void fail(startup_state &state, DWORD code) {
      state.error_code = code;
      if (code == ERROR_SERVICE_DOES_NOT_EXIST) {
        state.error = "后台安全桌面代理服务尚未安装；开启开机自启动时将请求一次管理员授权完成注册。";
      } else if (code == ERROR_CANCELLED) {
        state.error = "已取消管理员（UAC）授权，开机自启动设置未变更。";
      } else if (code == ERROR_ACCESS_DENIED) {
        state.error = "修改开机自启动需要管理员授权（平时启动与串流运行无需管理员权限）。";
      } else {
        state.error = "读取或更新 Windows 开机自启动服务失败（错误码 " + std::to_string(code) + "）。";
      }
    }

    class service {
    public:
      SC_HANDLE manager = nullptr;
      SC_HANDLE handle = nullptr;
      startup_state state;

      explicit service(DWORD access) {
        manager = OpenSCManagerW(nullptr, nullptr, SC_MANAGER_CONNECT);
        if (!manager) {
          fail(state, GetLastError());
          return;
        }
        handle = OpenServiceW(manager, L"ApolloService", access);
        if (!handle) {
          fail(state, GetLastError());
          return;
        }
        state.installed = true;
      }

      service(const service &) = delete;
      service &operator=(const service &) = delete;

      ~service() {
        if (handle) {
          CloseServiceHandle(handle);
        }
        if (manager) {
          CloseServiceHandle(manager);
        }
      }

      bool read() {
        if (!handle) {
          return false;
        }
        DWORD bytes = 0;
        QueryServiceConfigW(handle, nullptr, 0, &bytes);
        const auto error = GetLastError();
        if (error != ERROR_INSUFFICIENT_BUFFER || bytes < sizeof(QUERY_SERVICE_CONFIGW)) {
          fail(state, error == ERROR_INSUFFICIENT_BUFFER ? ERROR_INVALID_DATA : error);
          return false;
        }
        std::vector<unsigned char> buffer(bytes);
        auto *config = reinterpret_cast<QUERY_SERVICE_CONFIGW *>(buffer.data());
        if (!QueryServiceConfigW(handle, config, bytes, &bytes)) {
          fail(state, GetLastError());
          return false;
        }
        state.start_type = config->dwStartType;
        state.automatic = config->dwStartType == SERVICE_AUTO_START;
        state.status = true;
        return true;
      }
    };
  }  // namespace startup_detail

  inline startup_state get_service_startup() {
    startup_detail::service svc {SERVICE_QUERY_CONFIG};
    if (svc.read()) {
      SC_HANDLE direct_change = OpenServiceW(svc.manager, L"ApolloService", SERVICE_CHANGE_CONFIG);
      if (direct_change) {
        svc.state.can_change = true;
        svc.state.requires_uac_prompt = false;
        CloseServiceHandle(direct_change);
      } else {
        // Running unprivileged (`asInvoker`) as intended! Changing boot auto-start is still
        // supported via on-demand UAC elevation of `tools\sunshinesvc.exe --set-autostart=...`
        svc.state.can_change = startup_detail::has_broker_helper_binary();
        svc.state.requires_uac_prompt = svc.state.can_change;
        svc.state.error.clear();
        svc.state.error_code = ERROR_SUCCESS;
      }
    } else if (svc.state.error_code == ERROR_SERVICE_DOES_NOT_EXIST &&
               startup_detail::has_broker_helper_binary()) {
      // Portable directory before first-time install: allow 1-click UAC install & auto-start!
      svc.state.can_change = true;
      svc.state.requires_uac_prompt = true;
    }
    return svc.state;
  }

  inline startup_state set_service_startup(bool automatic) {
    // 1. Try direct mutation first (succeeds silently if already running under an installer):
    {
      startup_detail::service svc {SERVICE_QUERY_CONFIG | SERVICE_CHANGE_CONFIG};
      if (svc.read()) {
        svc.state.can_change = true;
        const DWORD desired = automatic ? SERVICE_AUTO_START : SERVICE_DEMAND_START;
        if (svc.state.start_type == desired) {
          return svc.state;
        }
        if (ChangeServiceConfigW(
              svc.handle, SERVICE_NO_CHANGE, desired, SERVICE_NO_CHANGE,
              nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr)) {
          (void) svc.read();
          return svc.state;
        }
      }
    }

    // 2. Unprivileged host path: trigger one-shot UAC elevation ONLY for `--set-autostart=auto|manual`
    //    (which also installs `ApolloService` + applies the non-admin `IU` start/stop DACL if absent!).
    const DWORD uac_rc = startup_detail::run_elevated_autostart_helper(automatic);
    if (uac_rc != ERROR_SUCCESS) {
      startup_state failed = get_service_startup();
      failed.status = false;
      startup_detail::fail(failed, uac_rc);
      return failed;
    }
    return get_service_startup();
  }
}  // namespace service_ctrl
