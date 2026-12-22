/**
 * @file src/vibe_quic/vibe_quic_ffi_loader.h
 * @brief Decoupled Ed25519 PKCS#8 atomic persistence, `authorized_keys` permission parser (`+admin` -> `VSP_PERM_ADMIN`),
 *        and cross-platform static/weak/dynamic C-ABI symbol loader for Phase-2/Round-4/Round-5 `vibe_server_*` exports (< 260 lines).
 */
#pragma once

#include <algorithm>
#include <cctype>
#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <fstream>
#include <iterator>
#include <string>
#include <string_view>

#include "vibe_quic_ffi.h"

#if defined(_WIN32)
  #ifndef WIN32_LEAN_AND_MEAN
    #define WIN32_LEAN_AND_MEAN
  #endif
  #include <windows.h>
#elif defined(__unix__) || defined(__APPLE__)
  #include <dlfcn.h>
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

  /// Parses optional trailing permission modifiers on an `authorized_keys` line
  /// (`vibe-ed25519 <64-hex-pubkey> [comment] [+admin|role=admin]`), defaulting strictly to `VSP_PERM_ALL_DEFAULT`
  /// (which EXCLUDES `VSP_PERM_ADMIN (0x40)` unless `+admin` or `role=admin` is explicitly granted!).
  [[nodiscard]] constexpr uint32_t parse_authorized_key_permissions(std::string_view raw_line) noexcept {
    auto ascii_ieq = [](std::string_view a, std::string_view b) constexpr noexcept {
      if (a.size() != b.size()) return false;
      for (std::size_t i = 0; i < a.size(); ++i) {
        char ca = (a[i] >= 'A' && a[i] <= 'Z') ? static_cast<char>(a[i] + ('a' - 'A')) : a[i];
        char cb = (b[i] >= 'A' && b[i] <= 'Z') ? static_cast<char>(b[i] + ('a' - 'A')) : b[i];
        if (ca != cb) return false;
      }
      return true;
    };

    uint32_t mask = VSP_PERM_ALL_DEFAULT;
    std::size_t idx = 0;
    uint32_t tok_idx = 0;
    bool has_prefix = false;
    while (idx < raw_line.size()) {
      while (idx < raw_line.size() && (raw_line[idx] == ' ' || raw_line[idx] == '\t' || raw_line[idx] == '\r')) {
        ++idx;
      }
      if (idx >= raw_line.size()) break;
      const std::size_t start = idx;
      while (idx < raw_line.size() && raw_line[idx] != ' ' && raw_line[idx] != '\t' && raw_line[idx] != '\r') {
        ++idx;
      }
      const std::string_view tok = raw_line.substr(start, idx - start);
      if (tok_idx == 0 && (ascii_ieq(tok, "vibe-ed25519") || ascii_ieq(tok, "vsp-ed25519"))) {
        has_prefix = true;
      } else if (tok_idx > (has_prefix ? 1U : 0U)) {
        if (ascii_ieq(tok, "+admin") || ascii_ieq(tok, "role=admin") || ascii_ieq(tok, "perm=admin")) {
          mask |= VSP_PERM_ADMIN;
        }
      }
      ++tok_idx;
    }
    return mask;
  }

  static_assert(
    (parse_authorized_key_permissions("vibe-ed25519 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef phone") &
     VSP_PERM_ADMIN) == 0U
  );
  static_assert(
    (parse_authorized_key_permissions("vibe-ed25519 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef phone +admin") &
     VSP_PERM_ADMIN) == VSP_PERM_ADMIN
  );

  namespace detail {

    inline std::string load_trimmed_hex_file(const std::string &path_str) noexcept {
      if (path_str.empty()) return {};
      try {
        std::ifstream ifs(std::filesystem::path(path_str), std::ios::in | std::ios::binary);
        if (!ifs) return {};
        std::string raw((std::istreambuf_iterator<char>(ifs)), std::istreambuf_iterator<char>());
        raw.erase(
          std::remove_if(raw.begin(), raw.end(), [](unsigned char c) { return std::isspace(c) != 0; }),
          raw.end()
        );
        return raw;
      } catch (...) {
        return {};
      }
    }

    inline void persist_pkcs8_hex_atomically(const std::string &path_str, const std::string &pkcs8_hex) noexcept {
      if (path_str.empty() || pkcs8_hex.empty()) return;
      try {
        const std::filesystem::path target(path_str);
        if (target.has_parent_path()) {
          std::error_code ec;
          std::filesystem::create_directories(target.parent_path(), ec);
        }
        const std::filesystem::path tmp = target.string() + ".tmp";
        {
          std::ofstream ofs(tmp, std::ios::out | std::ios::trunc | std::ios::binary);
          if (!ofs) return;
          ofs << pkcs8_hex << '\n';
          ofs.flush();
          if (!ofs) return;
        }
        std::error_code ec;
        std::filesystem::permissions(
          tmp,
          std::filesystem::perms::owner_read | std::filesystem::perms::owner_write,
          std::filesystem::perm_options::replace,
          ec
        );
        std::filesystem::rename(tmp, target, ec);
        if (ec) {
          std::filesystem::remove(target, ec);
          ec.clear();
          std::filesystem::rename(tmp, target, ec);
        }
      } catch (...) {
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
