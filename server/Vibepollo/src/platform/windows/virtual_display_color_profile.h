#pragma once

#include "src/platform/windows/display_helper_borrow_native.h"
#include "src/platform/windows/misc.h"
#include "src/logging.h"
#include "virtual_display.h"

#include <atomic>
#include <cwctype>
#include <filesystem>
#include <iomanip>
#include <mutex>
#include <optional>
#include <string>
#include <system_error>
#include <thread>
#include <unordered_map>
#include <utility>
#include <vector>
#include <winreg.h>

namespace vdisplay_win32 {
  namespace fs = std::filesystem;

  inline fs::path default_color_profile_directory() {
    wchar_t system_root[MAX_PATH] = {};
    if (GetSystemWindowsDirectoryW(system_root, _countof(system_root)) == 0) {
      return fs::path(L"C:\\Windows\\System32\\spool\\drivers\\color");
    }
    fs::path root(system_root);
    return root / L"System32" / L"spool" / L"drivers" / L"color";
  }

  inline std::wstring normalize_profile_key(std::wstring value) {
    auto trim = [](std::wstring &inout) {
      size_t start = 0;
      while (start < inout.size() && std::iswspace(inout[start])) {
        ++start;
      }
      size_t end = inout.size();
      while (end > start && std::iswspace(inout[end - 1])) {
        --end;
      }
      if (start > 0 || end < inout.size()) {
        inout = inout.substr(start, end - start);
      }
    };

    trim(value);

    std::wstring upper;
    upper.reserve(value.size());
    for (wchar_t ch : value) {
      upper.push_back(static_cast<wchar_t>(std::towupper(ch)));
    }
    return upper;
  }

  enum class color_profile_scope_e {
    current_user,
    system_wide,
  };

  inline const char *color_profile_scope_label(color_profile_scope_e scope) {
    switch (scope) {
      case color_profile_scope_e::current_user:
        return "current_user";
      case color_profile_scope_e::system_wide:
        return "system_wide";
    }
    return "unknown";
  }

  struct scoped_reg_key_t {
    HKEY key = nullptr;
    bool close = false;

    scoped_reg_key_t() = default;

    scoped_reg_key_t(HKEY k, bool should_close):
        key(k),
        close(should_close) {}

    scoped_reg_key_t(const scoped_reg_key_t &) = delete;
    scoped_reg_key_t &operator=(const scoped_reg_key_t &) = delete;

    scoped_reg_key_t(scoped_reg_key_t &&other) noexcept {
      key = other.key;
      close = other.close;
      other.key = nullptr;
      other.close = false;
    }

    scoped_reg_key_t &operator=(scoped_reg_key_t &&other) noexcept {
      if (this != &other) {
        if (close && key) {
          RegCloseKey(key);
        }
        key = other.key;
        close = other.close;
        other.key = nullptr;
        other.close = false;
      }
      return *this;
    }

    ~scoped_reg_key_t() {
      if (close && key) {
        RegCloseKey(key);
      }
    }
  };

  inline scoped_reg_key_t open_color_profile_registry_root(color_profile_scope_e scope, REGSAM sam_desired) {
    if (scope == color_profile_scope_e::system_wide) {
      return scoped_reg_key_t {HKEY_LOCAL_MACHINE, false};
    }

    HKEY key = nullptr;
    const LSTATUS status = RegOpenCurrentUser(sam_desired, &key);
    if (status != ERROR_SUCCESS || !key) {
      BOOST_LOG(debug) << "HDR profile: RegOpenCurrentUser failed (status=" << status << ").";
      return scoped_reg_key_t {};
    }
    return scoped_reg_key_t {key, true};
  }

  inline std::optional<fs::path> find_hdr_profile_by_selection(const std::string &selection_utf8) {
    if (selection_utf8.empty()) {
      return std::nullopt;
    }

    const auto selection_w = platf::from_utf8(selection_utf8);
    if (selection_w.empty()) {
      return std::nullopt;
    }

    const fs::path color_dir = default_color_profile_directory();

    // Only allow selecting a filename in the system color profile directory.
    const auto selection_name = fs::path(selection_w).filename().wstring();
    if (selection_name.empty()) {
      return std::nullopt;
    }

    const auto normalized = normalize_profile_key(selection_name);
    if (normalized.empty()) {
      return std::nullopt;
    }

    const auto has_extension = selection_name.find(L'.') != std::wstring::npos;
    const auto make_candidates = [&]() {
      std::vector<std::wstring> names;
      names.push_back(selection_name);
      if (!has_extension) {
        names.push_back(selection_name + L".icm");
        names.push_back(selection_name + L".icc");
      }
      return names;
    };

    for (const auto &name : make_candidates()) {
      fs::path candidate = color_dir / name;
      std::error_code ec;
      if (fs::exists(candidate, ec) && fs::is_regular_file(candidate, ec)) {
        return candidate;
      }
    }

    try {
      for (const auto &entry : fs::directory_iterator(color_dir)) {
        std::error_code ec;
        if (!entry.is_regular_file(ec)) {
          continue;
        }
        const auto file_name = entry.path().filename().wstring();
        if (normalize_profile_key(file_name) == normalized || normalize_profile_key(entry.path().stem().wstring()) == normalized) {
          return entry.path();
        }
      }
    } catch (...) {
    }

    return std::nullopt;
  }

  // Helper to compute the registry path for color profile associations from a device path
  inline std::optional<std::wstring> get_color_profile_registry_path(const std::wstring &device_path) {
    // Parse the device path to extract the instance ID
    // Format: \\?\DISPLAY#<hardware-id>#1&28a6823a&2&UID265#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}
    size_t first_hash = device_path.find(L'#');
    if (first_hash == std::wstring::npos) {
      return std::nullopt;
    }
    size_t second_hash = device_path.find(L'#', first_hash + 1);
    if (second_hash == std::wstring::npos) {
      return std::nullopt;
    }
    size_t third_hash = device_path.find(L'#', second_hash + 1);
    if (third_hash == std::wstring::npos) {
      return std::nullopt;
    }

    std::wstring device_type = device_path.substr(first_hash + 1, second_hash - first_hash - 1);
    std::wstring instance_id = device_path.substr(second_hash + 1, third_hash - second_hash - 1);

    std::wstring enum_path = L"SYSTEM\\CurrentControlSet\\Enum\\DISPLAY\\" + device_type + L"\\" + instance_id;
    HKEY enum_key = nullptr;
    if (RegOpenKeyExW(HKEY_LOCAL_MACHINE, enum_path.c_str(), 0, KEY_READ, &enum_key) != ERROR_SUCCESS) {
      return std::nullopt;
    }

    wchar_t driver_value[256] = {};
    DWORD driver_size = sizeof(driver_value);
    DWORD driver_type = 0;
    LSTATUS status = RegQueryValueExW(enum_key, L"Driver", nullptr, &driver_type, reinterpret_cast<LPBYTE>(driver_value), &driver_size);
    RegCloseKey(enum_key);

    if (status != ERROR_SUCCESS || driver_type != REG_SZ) {
      return std::nullopt;
    }

    std::wstring driver_str(driver_value);
    size_t backslash = driver_str.rfind(L'\\');
    if (backslash == std::wstring::npos) {
      return std::nullopt;
    }
    std::wstring key_number = driver_str.substr(backslash + 1);

    return L"SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\ICM\\ProfileAssociations\\Display\\" +
           driver_str.substr(0, backslash) + L"\\" + key_number;
  }

  // Read the current color profile from registry for a display
  inline std::optional<std::wstring> read_color_profile_from_registry(const std::wstring &device_path, color_profile_scope_e scope) {
    auto profile_path = get_color_profile_registry_path(device_path);
    if (!profile_path) {
      return std::nullopt;
    }

    auto root = open_color_profile_registry_root(scope, KEY_READ);
    if (!root.key) {
      return std::nullopt;
    }

    HKEY profile_key = nullptr;
    const LSTATUS open_status = RegOpenKeyExW(root.key, profile_path->c_str(), 0, KEY_READ, &profile_key);
    if (open_status != ERROR_SUCCESS) {
      return std::nullopt;
    }

    wchar_t profile_value[512] = {};
    DWORD profile_size = sizeof(profile_value);
    DWORD profile_type = 0;
    LSTATUS status = RegQueryValueExW(profile_key, L"ICMProfileAC", nullptr, &profile_type, reinterpret_cast<LPBYTE>(profile_value), &profile_size);
    RegCloseKey(profile_key);

    if (status != ERROR_SUCCESS || (profile_type != REG_MULTI_SZ && profile_type != REG_SZ)) {
      return std::nullopt;
    }

    // REG_MULTI_SZ is null-terminated, return first string
    if (profile_value[0] == L'\0') {
      return std::nullopt;
    }

    return std::wstring(profile_value);
  }

  // Clear the color profile association from registry for a display
  inline bool clear_color_profile_from_registry(const std::wstring &device_path, color_profile_scope_e scope) {
    auto borrowed_output_mutation = display_helper::borrow::native_mutation_scope_t::enter(display_helper::borrow::helper_process().load(std::memory_order_acquire));
    if (!borrowed_output_mutation) return false;
    auto profile_path = get_color_profile_registry_path(device_path);
    if (!profile_path) {
      return false;
    }

    auto root = open_color_profile_registry_root(scope, KEY_SET_VALUE);
    if (!root.key) {
      return false;
    }

    HKEY profile_key = nullptr;
    const LSTATUS open_status = RegOpenKeyExW(root.key, profile_path->c_str(), 0, KEY_SET_VALUE, &profile_key);
    if (open_status != ERROR_SUCCESS) {
      BOOST_LOG(debug) << "HDR profile: failed to open registry key for clearing (scope=" << color_profile_scope_label(scope)
                       << ", status=" << open_status << ", path='" << platf::to_utf8(*profile_path) << "').";
      return false;
    }

    // Delete the ICMProfileAC value
    LSTATUS status = RegDeleteValueW(profile_key, L"ICMProfileAC");
    RegCloseKey(profile_key);

    if (status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND) {
      BOOST_LOG(debug) << "HDR profile: failed to clear registry association (scope=" << color_profile_scope_label(scope)
                       << ", status=" << status << ", path='" << platf::to_utf8(*profile_path) << "').";
    }

    return status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND;
  }

  // Write color profile association directly to registry for a virtual display
  inline bool write_color_profile_to_registry(
    const std::wstring &device_path,
    const std::wstring &profile_filename,
    color_profile_scope_e scope,
    LSTATUS *out_status = nullptr
  ) {
    auto borrowed_output_mutation = display_helper::borrow::native_mutation_scope_t::enter(display_helper::borrow::helper_process().load(std::memory_order_acquire));
    if (!borrowed_output_mutation) return false;
    auto profile_assoc_path = get_color_profile_registry_path(device_path);
    if (!profile_assoc_path) {
      if (out_status) {
        *out_status = ERROR_PATH_NOT_FOUND;
      }
      return false;
    }

    auto root = open_color_profile_registry_root(scope, KEY_CREATE_SUB_KEY | KEY_SET_VALUE | KEY_QUERY_VALUE);
    if (!root.key) {
      if (out_status) {
        *out_status = ERROR_ACCESS_DENIED;
      }
      return false;
    }

    HKEY profile_key = nullptr;
    LSTATUS status = RegCreateKeyExW(root.key, profile_assoc_path->c_str(), 0, nullptr, REG_OPTION_NON_VOLATILE, KEY_WRITE, nullptr, &profile_key, nullptr);
    if (status != ERROR_SUCCESS) {
      if (out_status) {
        *out_status = status;
      }
      BOOST_LOG(debug) << "HDR profile: failed to open/create registry key (scope=" << color_profile_scope_label(scope)
                       << ", status=" << status << ", path='" << platf::to_utf8(*profile_assoc_path) << "').";
      return false;
    }

    // Write UsePerUserProfiles = 1
    DWORD use_per_user = 1;
    (void) RegSetValueExW(profile_key, L"UsePerUserProfiles", 0, REG_DWORD, reinterpret_cast<const BYTE *>(&use_per_user), sizeof(use_per_user));

    // Write ICMProfileAC as REG_MULTI_SZ
    std::vector<wchar_t> multi_sz(profile_filename.begin(), profile_filename.end());
    multi_sz.push_back(L'\0');
    multi_sz.push_back(L'\0');

    status = RegSetValueExW(profile_key, L"ICMProfileAC", 0, REG_MULTI_SZ, reinterpret_cast<const BYTE *>(multi_sz.data()), static_cast<DWORD>(multi_sz.size() * sizeof(wchar_t)));
    RegCloseKey(profile_key);

    if (out_status) {
      *out_status = status;
    }

    if (status != ERROR_SUCCESS) {
      BOOST_LOG(debug) << "HDR profile: failed to write registry association (scope=" << color_profile_scope_label(scope)
                       << ", status=" << status << ", path='" << platf::to_utf8(*profile_assoc_path) << "').";
    }

    return status == ERROR_SUCCESS;
  }

  inline bool is_system_wide_profile_scope(const color_profile_scope_e scope) {
    return scope == color_profile_scope_e::system_wide;
  }

  inline std::optional<std::wstring> read_color_profile_association(
    const std::wstring &device_path,
    const color_profile_scope_e scope
  ) {
    if (auto profile = VDISPLAY::get_advanced_color_profile(device_path, is_system_wide_profile_scope(scope))) {
      return profile;
    }
    return read_color_profile_from_registry(device_path, scope);
  }

  inline bool clear_color_profile_association(
    const std::wstring &device_path,
    const std::optional<std::wstring> &profile_name,
    const color_profile_scope_e scope
  ) {
    auto borrowed_output_mutation = display_helper::borrow::native_mutation_scope_t::enter(display_helper::borrow::helper_process().load(std::memory_order_acquire));
    if (!borrowed_output_mutation) return false;
    bool api_success = false;
    if (profile_name && !profile_name->empty()) {
      const auto result = VDISPLAY::remove_advanced_color_profile(
        device_path,
        fs::path(*profile_name).filename().wstring(),
        is_system_wide_profile_scope(scope)
      );
      api_success = result.success;
      if (result.attempted && !result.success) {
        BOOST_LOG(debug) << "HDR profile: Advanced Color disassociation failed (hr=0x"
                         << std::hex << static_cast<unsigned long>(result.association_status) << std::dec
                         << ", scope=" << color_profile_scope_label(scope) << ").";
      }
    }
    return clear_color_profile_from_registry(device_path, scope) || api_success;
  }

  inline bool write_color_profile_association(
    const std::wstring &device_path,
    const std::wstring &profile_filename,
    const color_profile_scope_e scope,
    LSTATUS *out_status = nullptr
  ) {
    auto borrowed_output_mutation = display_helper::borrow::native_mutation_scope_t::enter(display_helper::borrow::helper_process().load(std::memory_order_acquire));
    if (!borrowed_output_mutation) return false;
    return VDISPLAY::associate_hdr_profile(
      device_path,
      profile_filename,
      is_system_wide_profile_scope(scope),
      [&](LSTATUS *status) {
        return write_color_profile_to_registry(device_path, profile_filename, scope, status);
      },
      out_status
    );
  }

  inline void restore_physical_hdr_profiles(
    std::mutex &mutex,
    std::unordered_map<std::wstring, std::optional<std::wstring>> &saved_profiles
  ) {
    auto borrowed_output_mutation = display_helper::borrow::native_mutation_scope_t::enter(display_helper::borrow::helper_process().load(std::memory_order_acquire));
    if (!borrowed_output_mutation) return;
    std::unordered_map<std::wstring, std::optional<std::wstring>> to_restore;
    {
      std::lock_guard<std::mutex> lock(mutex);
      if (saved_profiles.empty()) {
        return;
      }
      to_restore.swap(saved_profiles);
    }

    std::thread([entries = std::move(to_restore)]() mutable {
      auto borrowed_output_mutation = display_helper::borrow::native_mutation_scope_t::enter(true);
      if (!borrowed_output_mutation) return;

      auto restore_profiles = [&]() {
        for (const auto &[monitor_path, previous] : entries) {
          if (monitor_path.empty()) {
            continue;
          }
          bool ok = false;
          if (previous && !previous->empty()) {
            ok = write_color_profile_association(
              monitor_path,
              fs::path(*previous).filename().wstring(),
              color_profile_scope_e::current_user
            );
          } else {
            const auto current = read_color_profile_association(monitor_path, color_profile_scope_e::current_user);
            ok = clear_color_profile_association(monitor_path, current, color_profile_scope_e::current_user);
          }
          if (ok) {
            BOOST_LOG(info) << "HDR profile: restored physical display color profile association for '"
                            << platf::to_utf8(monitor_path) << "'.";
          } else {
            BOOST_LOG(warning) << "HDR profile: failed to restore physical display color profile association for '"
                               << platf::to_utf8(monitor_path) << "'.";
          }
        }
      };

      HANDLE user_token = platf::retrieve_users_token(false);
      if (user_token) {
        (void) platf::impersonate_current_user(user_token, restore_profiles);
        CloseHandle(user_token);
        return;
      }

      DWORD session_id = 0;
      if (!ProcessIdToSessionId(GetCurrentProcessId(), &session_id) || session_id == 0) {
        BOOST_LOG(warning) << "HDR profile: unable to restore physical display profiles (no user token).";
        return;
      }

      BOOST_LOG(debug) << "HDR profile: no user token; restoring physical display profiles in current user context.";
      restore_profiles();
    }).detach();
  }
}  // namespace vdisplay_win32
