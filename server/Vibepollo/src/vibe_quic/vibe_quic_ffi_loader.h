/**
 * @file src/vibe_quic/vibe_quic_ffi_loader.h
 * @brief Decoupled Ed25519 PKCS#8 atomic persistence, paired client authorization,
 *        and cross-platform static/weak/dynamic C-ABI symbol loader for Phase-2/Round-4/Round-5 `vibe_server_*` exports (< 260 lines).
 */
#pragma once

#include <algorithm>
#include <cctype>
#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <string>
#include <string_view>

#include "vibe_quic_ffi.h"

#if defined(_WIN32)
  #ifndef WIN32_LEAN_AND_MEAN
    #define WIN32_LEAN_AND_MEAN
  #endif
  #include <windows.h>
  #include "../platform/windows/host_state_files.h"
#elif defined(__unix__) || defined(__APPLE__)
  #include <dlfcn.h>
  #include "../platform/posix/host_state_files.h"
#endif

#if defined(__ELF__) && (defined(__GNUC__) || defined(__clang__)) && \
    !defined(VIBE_WITH_VSP_QUIC_FFI) && !defined(VIBE_WITH_EASYTIER_FFI)
extern "C" {
  __attribute__((weak)) int vibe_server_pop_gamepad_event(uint64_t, VibeCServerGamepadEvent *);
  __attribute__((weak)) int vibe_server_pop_reconfigure_event(uint64_t, VibeCReconfigureEvent *);
  __attribute__((weak)) int vibe_server_active_client_permissions(uint64_t, uint32_t *);
  __attribute__((weak)) int vibe_server_pop_privacy_curtain_event(uint64_t, uint8_t *);
  __attribute__((weak)) int vibe_server_active_client_ed25519_hex(uint64_t, char *, uint8_t *);
  __attribute__((weak)) int vibe_server_start_gateway_port_mapper(uint16_t, uint32_t);
  __attribute__((weak)) int vibe_server_stop_gateway_port_mapper();
  __attribute__((weak)) int vibe_server_set_manual_wan_endpoint(const char *, uint16_t, uint16_t);
  __attribute__((weak)) int vibe_server_query_mapped_wan_endpoint(char *, std::size_t);
  __attribute__((weak)) int vibe_probe_direct_stun_endpoint(const char *, int, uint32_t, char *, std::size_t);
  __attribute__((weak)) int vibe_server_push_cursor_shape(
    uint64_t, uint64_t, uint32_t, bool, uint32_t, uint32_t, int32_t, int32_t, const uint8_t *, std::size_t
  );
  __attribute__((weak)) int vibe_client_set_privacy_curtain(uint64_t, bool);
  __attribute__((weak)) int vibe_client_set_privacy_screen(uint64_t, bool, bool);
  __attribute__((weak)) void vibe_client_drop_abrupt(uint64_t);
  __attribute__((weak)) int vibe_server_is_privacy_screen_locked(uint64_t);
  __attribute__((weak)) int vibe_server_clear_privacy_screen_lock(uint64_t);
}
#endif

namespace vibe::quic {

  namespace detail {

    inline bool load_trimmed_hex_file(const std::filesystem::path &path, std::string &raw) noexcept {
      if (path.empty()) return true;
      try {
#if defined(_WIN32)
        if (!host_storage::protect_existing_file(path, host_storage::Permissions(host_storage::user_sid())))
          return false;
#endif
        auto data = host_storage::read_file(path);
        if (!data) return true;
        raw = std::move(*data);
        std::transform(raw.begin(), raw.end(), raw.begin(), [](unsigned char c) {
          return static_cast<char>(std::tolower(c));
        });
        raw.erase(
          std::remove_if(raw.begin(), raw.end(), [](unsigned char c) { return std::isspace(c) != 0; }),
          raw.end()
        );
        return !raw.empty();
      } catch (...) {
        return false;
      }
    }

    inline bool persist_pkcs8_hex_atomically(const std::filesystem::path &target, const std::string &pkcs8_hex) noexcept {
      if (target.empty() || pkcs8_hex.empty()) return false;
      try {
        if (target.has_parent_path()) {
          std::error_code ec;
          std::filesystem::create_directories(target.parent_path(), ec);
        }
        // Publish only if absent, including when two daemons start together.
        return host_storage::write_atomic(target, pkcs8_hex + '\n', false);
      } catch (...) {
        return false;
      }
    }

    template<typename Fn>
    [[nodiscard]] Fn resolve_dynamic_ffi_symbol(const char *symbol_name, Fn weak_or_static_candidate = nullptr) noexcept {
      if (weak_or_static_candidate != nullptr) {
        return weak_or_static_candidate;
      }
#if defined(_WIN32)
      static constexpr const wchar_t *kCandidateModules[] = {
        nullptr, L"easytier_ffi.dll", L"libeasytier_ffi.dll", L"vibe_quic_core.dll"
      };
      for (const wchar_t *mod_name : kCandidateModules) {
        if (HMODULE mod = GetModuleHandleW(mod_name); mod != nullptr) {
          if (auto *proc = GetProcAddress(mod, symbol_name); proc != nullptr) {
            return reinterpret_cast<Fn>(proc);
          }
        }
      }
#elif defined(__unix__) || defined(__APPLE__)
      if (void *sym = ::dlsym(RTLD_DEFAULT, symbol_name); sym != nullptr) {
        return reinterpret_cast<Fn>(sym);
      }
#else
      (void) symbol_name;
#endif
      return nullptr;
    }

    struct Phase2ExtFfiTable {
      using FnPopGamepad = int (*)(uint64_t, VibeCServerGamepadEvent *);
      using FnPopReconfigure = int (*)(uint64_t, VibeCReconfigureEvent *);
      using FnActivePerms = int (*)(uint64_t, uint32_t *);
      using FnPopPrivacyCurtain = int (*)(uint64_t, uint8_t *);
      using FnActiveClientEd25519 = int (*)(uint64_t, char *, uint8_t *);
      using FnStartGatewayPortMapper = int (*)(uint16_t, uint32_t);
      using FnStopGatewayPortMapper = int (*)();
      using FnSetManualWanEndpoint = int (*)(const char *, uint16_t, uint16_t);
      using FnQueryMappedWanEndpoint = int (*)(char *, std::size_t);
      using FnProbeDirectStunEndpoint = int (*)(const char *, int, uint32_t, char *, std::size_t);
      using FnPushCursor = int (*)(
        uint64_t, uint64_t, uint32_t, bool, uint32_t, uint32_t, int32_t, int32_t, const uint8_t *, std::size_t
      );
      using FnIsPrivacyScreenLocked = int (*)(uint64_t);
      using FnClearPrivacyScreenLock = int (*)(uint64_t);

      FnPopGamepad pop_gamepad = nullptr;
      FnPopReconfigure pop_reconfigure = nullptr;
      FnActivePerms active_client_perms = nullptr;
      FnPopPrivacyCurtain pop_privacy_curtain = nullptr;
      FnActiveClientEd25519 active_client_ed25519_hex = nullptr;
      FnStartGatewayPortMapper start_gateway_port_mapper = nullptr;
      FnStopGatewayPortMapper stop_gateway_port_mapper = nullptr;
      FnSetManualWanEndpoint set_manual_wan_endpoint = nullptr;
      FnQueryMappedWanEndpoint query_mapped_wan_endpoint = nullptr;
      FnProbeDirectStunEndpoint probe_direct_stun_endpoint = nullptr;
      FnPushCursor push_cursor_shape = nullptr;
      FnIsPrivacyScreenLocked is_privacy_screen_locked = nullptr;
      FnClearPrivacyScreenLock clear_privacy_screen_lock = nullptr;

      static const Phase2ExtFfiTable &instance() noexcept {
        static const Phase2ExtFfiTable tbl = []() noexcept {
          Phase2ExtFfiTable out {};
#if defined(VIBE_WITH_VSP_QUIC_FFI) || defined(VIBE_WITH_EASYTIER_FFI) || \
    (defined(__ELF__) && (defined(__GNUC__) || defined(__clang__)))
          out.pop_gamepad = resolve_dynamic_ffi_symbol<FnPopGamepad>(
            "vibe_server_pop_gamepad_event", &vibe_server_pop_gamepad_event
          );
          out.pop_reconfigure = resolve_dynamic_ffi_symbol<FnPopReconfigure>(
            "vibe_server_pop_reconfigure_event", &vibe_server_pop_reconfigure_event
          );
          out.active_client_perms = resolve_dynamic_ffi_symbol<FnActivePerms>(
            "vibe_server_active_client_permissions", &vibe_server_active_client_permissions
          );
          out.pop_privacy_curtain = resolve_dynamic_ffi_symbol<FnPopPrivacyCurtain>(
            "vibe_server_pop_privacy_curtain_event", &vibe_server_pop_privacy_curtain_event
          );
          out.active_client_ed25519_hex = resolve_dynamic_ffi_symbol<FnActiveClientEd25519>(
            "vibe_server_active_client_ed25519_hex", &vibe_server_active_client_ed25519_hex
          );
          out.start_gateway_port_mapper = resolve_dynamic_ffi_symbol<FnStartGatewayPortMapper>(
            "vibe_server_start_gateway_port_mapper", &vibe_server_start_gateway_port_mapper
          );
          out.stop_gateway_port_mapper = resolve_dynamic_ffi_symbol<FnStopGatewayPortMapper>(
            "vibe_server_stop_gateway_port_mapper", &vibe_server_stop_gateway_port_mapper
          );
          out.set_manual_wan_endpoint = resolve_dynamic_ffi_symbol<FnSetManualWanEndpoint>(
            "vibe_server_set_manual_wan_endpoint", &vibe_server_set_manual_wan_endpoint
          );
          out.query_mapped_wan_endpoint = resolve_dynamic_ffi_symbol<FnQueryMappedWanEndpoint>(
            "vibe_server_query_mapped_wan_endpoint", &vibe_server_query_mapped_wan_endpoint
          );
          out.probe_direct_stun_endpoint = resolve_dynamic_ffi_symbol<FnProbeDirectStunEndpoint>(
            "vibe_probe_direct_stun_endpoint", &vibe_probe_direct_stun_endpoint
          );
          out.push_cursor_shape = resolve_dynamic_ffi_symbol<FnPushCursor>(
            "vibe_server_push_cursor_shape", &vibe_server_push_cursor_shape
          );
          out.is_privacy_screen_locked = resolve_dynamic_ffi_symbol<FnIsPrivacyScreenLocked>(
            "vibe_server_is_privacy_screen_locked", &vibe_server_is_privacy_screen_locked
          );
          out.clear_privacy_screen_lock = resolve_dynamic_ffi_symbol<FnClearPrivacyScreenLock>(
            "vibe_server_clear_privacy_screen_lock", &vibe_server_clear_privacy_screen_lock
          );
#else
          out.pop_gamepad = resolve_dynamic_ffi_symbol<FnPopGamepad>("vibe_server_pop_gamepad_event");
          out.pop_reconfigure = resolve_dynamic_ffi_symbol<FnPopReconfigure>("vibe_server_pop_reconfigure_event");
          out.active_client_perms = resolve_dynamic_ffi_symbol<FnActivePerms>("vibe_server_active_client_permissions");
          out.pop_privacy_curtain =
            resolve_dynamic_ffi_symbol<FnPopPrivacyCurtain>("vibe_server_pop_privacy_curtain_event");
          out.active_client_ed25519_hex =
            resolve_dynamic_ffi_symbol<FnActiveClientEd25519>("vibe_server_active_client_ed25519_hex");
          out.start_gateway_port_mapper =
            resolve_dynamic_ffi_symbol<FnStartGatewayPortMapper>("vibe_server_start_gateway_port_mapper");
          out.stop_gateway_port_mapper =
            resolve_dynamic_ffi_symbol<FnStopGatewayPortMapper>("vibe_server_stop_gateway_port_mapper");
          out.set_manual_wan_endpoint =
            resolve_dynamic_ffi_symbol<FnSetManualWanEndpoint>("vibe_server_set_manual_wan_endpoint");
          out.query_mapped_wan_endpoint =
            resolve_dynamic_ffi_symbol<FnQueryMappedWanEndpoint>("vibe_server_query_mapped_wan_endpoint");
          out.probe_direct_stun_endpoint =
            resolve_dynamic_ffi_symbol<FnProbeDirectStunEndpoint>("vibe_probe_direct_stun_endpoint");
          out.push_cursor_shape = resolve_dynamic_ffi_symbol<FnPushCursor>("vibe_server_push_cursor_shape");
          out.is_privacy_screen_locked =
            resolve_dynamic_ffi_symbol<FnIsPrivacyScreenLocked>("vibe_server_is_privacy_screen_locked");
          out.clear_privacy_screen_lock =
            resolve_dynamic_ffi_symbol<FnClearPrivacyScreenLock>("vibe_server_clear_privacy_screen_lock");
#endif
          return out;
        }();
        return tbl;
      }
    };

  }  // namespace detail
}  // namespace vibe::quic
