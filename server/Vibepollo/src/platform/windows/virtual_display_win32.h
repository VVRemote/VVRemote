#pragma once

#include "src/uuid.h"

#include <algorithm>
#include <chrono>
#include <cstdint>
#include <cstring>
#include <cwchar>
#include <cwctype>
#include <mutex>
#include <optional>
#include <stop_token>
#include <string>
#include <string_view>
#include <thread>
#include <vector>
#include <winsock2.h>
#include <windows.h>
#include <cfgmgr32.h>
#include <setupapi.h>

namespace vdisplay_win32 {
  inline bool guid_equal(const GUID &lhs, const GUID &rhs) {
    return std::memcmp(&lhs, &rhs, sizeof(GUID)) == 0;
  }

  inline bool is_ensure_display_client(const char *client_uid) {
    return client_uid && std::strcmp(client_uid, "sunshine-ensure") == 0;
  }

  inline std::int64_t steady_ticks_from_time(std::chrono::steady_clock::time_point tp) {
    return std::chrono::duration_cast<std::chrono::nanoseconds>(tp.time_since_epoch()).count();
  }

  inline std::chrono::steady_clock::time_point time_from_steady_ticks(std::int64_t ticks) {
    return std::chrono::steady_clock::time_point(std::chrono::nanoseconds(ticks));
  }

  inline bool wait_for_monitor_stop(std::stop_token stop_token, std::chrono::steady_clock::duration duration) {
    const auto deadline = std::chrono::steady_clock::now() + (std::max)(duration, std::chrono::steady_clock::duration::zero());
    while (!stop_token.stop_requested()) {
      const auto now = std::chrono::steady_clock::now();
      if (now >= deadline) {
        return false;
      }
      const auto remaining = deadline - now;
      const auto sleep_for = (std::max)(
        std::chrono::duration_cast<std::chrono::milliseconds>(remaining),
        std::chrono::milliseconds(1)
      );
      std::this_thread::sleep_for((std::min)(sleep_for, std::chrono::milliseconds(50)));
    }
    return true;
  }

  inline bool equals_ci(std::wstring_view lhs, std::wstring_view rhs) {
    if (lhs.size() != rhs.size()) {
      return false;
    }

    for (size_t i = 0; i < lhs.size(); ++i) {
      if (std::towlower(lhs[i]) != std::towlower(rhs[i])) {
        return false;
      }
    }

    return true;
  }

  inline bool multi_sz_contains_ci(const std::vector<wchar_t> &values, std::wstring_view target) {
    if (values.empty()) {
      return false;
    }

    const wchar_t *current = values.data();
    while (*current != L'\0') {
      const size_t length = std::wcslen(current);
      if (equals_ci(std::wstring_view(current, length), target)) {
        return true;
      }
      current += length + 1;
    }

    return false;
  }

  class DevInfoHandle {
  public:
    explicit DevInfoHandle(HDEVINFO value):
        handle(value) {}

    DevInfoHandle(const DevInfoHandle &) = delete;
    DevInfoHandle &operator=(const DevInfoHandle &) = delete;

    DevInfoHandle(DevInfoHandle &&other) noexcept:
        handle(other.handle) {
      other.handle = INVALID_HANDLE_VALUE;
    }

    DevInfoHandle &operator=(DevInfoHandle &&other) noexcept {
      if (this != &other) {
        if (handle != INVALID_HANDLE_VALUE) {
          SetupDiDestroyDeviceInfoList(handle);
        }

        handle = other.handle;
        other.handle = INVALID_HANDLE_VALUE;
      }

      return *this;
    }

    ~DevInfoHandle() {
      if (handle != INVALID_HANDLE_VALUE) {
        SetupDiDestroyDeviceInfoList(handle);
      }
    }

    HDEVINFO get() const {
      return handle;
    }

    bool valid() const {
      return handle != INVALID_HANDLE_VALUE;
    }

  private:
    HDEVINFO handle;
  };

  inline bool load_device_property_multi_sz(HDEVINFO info, SP_DEVINFO_DATA &data, DWORD property, std::vector<wchar_t> &buffer) {
    buffer.clear();

    DWORD reg_type = 0;
    DWORD required = 0;
    if (!SetupDiGetDeviceRegistryPropertyW(info, &data, property, &reg_type, nullptr, 0, &required)) {
      const DWORD err = GetLastError();
      if (err != ERROR_INSUFFICIENT_BUFFER) {
        return false;
      }
    }

    if (required == 0) {
      return false;
    }

    buffer.resize((required / sizeof(wchar_t)) + 1);
    if (!SetupDiGetDeviceRegistryPropertyW(
          info,
          &data,
          property,
          &reg_type,
          reinterpret_cast<PBYTE>(buffer.data()),
          static_cast<DWORD>(buffer.size() * sizeof(wchar_t)),
          &required
        )) {
      return false;
    }

    if (reg_type != REG_MULTI_SZ) {
      return false;
    }

    if (buffer.empty() || buffer.back() != L'\0') {
      buffer.push_back(L'\0');
    }
    if (buffer.size() < 2 || buffer[buffer.size() - 2] != L'\0') {
      buffer.push_back(L'\0');
    }

    return true;
  }

  inline std::optional<std::wstring> load_device_property_string(HDEVINFO info, SP_DEVINFO_DATA &data, DWORD property) {
    DWORD reg_type = 0;
    DWORD required = 0;
    if (!SetupDiGetDeviceRegistryPropertyW(info, &data, property, &reg_type, nullptr, 0, &required)) {
      const DWORD err = GetLastError();
      if (err != ERROR_INSUFFICIENT_BUFFER) {
        return std::nullopt;
      }
    }

    if (required == 0) {
      return std::nullopt;
    }

    std::vector<wchar_t> buffer((required / sizeof(wchar_t)) + 1);
    if (!SetupDiGetDeviceRegistryPropertyW(
          info,
          &data,
          property,
          &reg_type,
          reinterpret_cast<PBYTE>(buffer.data()),
          static_cast<DWORD>(buffer.size() * sizeof(wchar_t)),
          &required
        )) {
      return std::nullopt;
    }

    if (reg_type != REG_SZ && reg_type != REG_EXPAND_SZ) {
      return std::nullopt;
    }

    return std::wstring(buffer.data());
  }

  inline std::optional<std::wstring> extract_device_instance_id(HDEVINFO info, SP_DEVINFO_DATA &data) {
    DWORD required = 0;
    if (!SetupDiGetDeviceInstanceIdW(info, &data, nullptr, 0, &required)) {
      const DWORD err = GetLastError();
      if (err != ERROR_INSUFFICIENT_BUFFER) {
        return std::nullopt;
      }
    }

    if (required == 0) {
      return std::nullopt;
    }

    std::wstring buffer(required, L'\0');
    if (!SetupDiGetDeviceInstanceIdW(info, &data, buffer.data(), required, nullptr)) {
      return std::nullopt;
    }

    buffer.resize(std::wcslen(buffer.c_str()));
    if (buffer.empty()) {
      return std::nullopt;
    }

    return buffer;
  }

  /**
   * @brief Check if a device is stuck in the disabled state (CM_PROB_DISABLED, code 22).
   *
   * This can happen when a previous DICS_DISABLE -> DICS_ENABLE cycle fails at the
   * DICS_ENABLE step, leaving the device disabled with no automatic recovery.
   */
  inline bool is_device_disabled(const std::wstring &instance_id) {
    DEVINST dev_inst = 0;
    CONFIGRET cr = CM_Locate_DevNodeW(&dev_inst, const_cast<DEVINSTID_W>(instance_id.c_str()), CM_LOCATE_DEVNODE_NORMAL);
    if (cr != CR_SUCCESS) {
      // Device not found via normal lookup; try phantom because the device may be disabled and not enumerated.
      cr = CM_Locate_DevNodeW(&dev_inst, const_cast<DEVINSTID_W>(instance_id.c_str()), CM_LOCATE_DEVNODE_PHANTOM);
      if (cr != CR_SUCCESS) {
        return false;
      }
    }

    ULONG status = 0, problem = 0;
    cr = CM_Get_DevNode_Status(&status, &problem, dev_inst, 0);
    if (cr != CR_SUCCESS) {
      return false;
    }

    // DN_HAS_PROBLEM with CM_PROB_DISABLED means the device is disabled
    if ((status & DN_HAS_PROBLEM) && problem == CM_PROB_DISABLED) {
      return true;
    }

    return false;
  }

  // Each backend owns its own tracker, including its mutex and the GUIDs it can remove.
  struct ActiveVirtualDisplayTracker {
    void add(const uuid_util::uuid_t &guid) {
      std::lock_guard<std::mutex> lg(mutex);
      if (std::find(guids.begin(), guids.end(), guid) == guids.end()) {
        guids.push_back(guid);
      }
    }

    void remove(const uuid_util::uuid_t &guid) {
      std::lock_guard<std::mutex> lg(mutex);
      auto it = std::remove(guids.begin(), guids.end(), guid);
      if (it != guids.end()) {
        guids.erase(it, guids.end());
      }
    }

    std::vector<uuid_util::uuid_t> other_than(const uuid_util::uuid_t &guid) {
      std::lock_guard<std::mutex> lg(mutex);
      std::vector<uuid_util::uuid_t> result;
      result.reserve(guids.size());
      for (const auto &entry : guids) {
        if (!(entry == guid)) {
          result.push_back(entry);
        }
      }
      return result;
    }

    std::vector<uuid_util::uuid_t> all() {
      std::lock_guard<std::mutex> lg(mutex);
      return guids;
    }

    bool contains(const uuid_util::uuid_t &guid) {
      std::lock_guard<std::mutex> lg(mutex);
      return std::any_of(guids.begin(), guids.end(), [&](const auto &entry) {
        return entry == guid;
      });
    }

  private:
    std::mutex mutex;
    std::vector<uuid_util::uuid_t> guids;
  };

  inline uuid_util::uuid_t guid_to_uuid(const GUID &guid) {
    uuid_util::uuid_t uuid {};
    std::memcpy(uuid.b8, &guid, sizeof(uuid.b8));
    return uuid;
  }

  inline GUID uuid_to_guid(const uuid_util::uuid_t &uuid) {
    GUID guid {};
    std::memcpy(&guid, uuid.b8, sizeof(guid));
    return guid;
  }
}  // namespace vdisplay_win32
