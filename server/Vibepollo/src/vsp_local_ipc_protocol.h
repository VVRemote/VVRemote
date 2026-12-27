/**
 * @file src/vsp_local_ipc_protocol.h
 * @brief Non-TCP local control IPC wire contract between `L2` (`vv-remote` Tauri Core daemon)
 *        and `L4` (`Vibepollo` Host Service) as specified in `unified-desktop-ui-fusion-architecture.md` §5.1.
 *
 * Security Invariants:
 *  - **Zero Localhost TCP/HTTP Surface**: Eliminates browser CSRF and DNS-rebinding attack vectors by
 *    binding exclusively to an OS-authenticated local IPC channel:
 *    - Windows: `\\.\pipe\vibepollo_local_ctrl_s<sid>` (`PIPE_REJECT_REMOTE_CLIENTS`, Protected DACL
 *      granting `SY`/`BA`/`IU`/CurrentUser, plus `GetNamedPipeClientProcessId` peer image check for
 *      co-located `vv-remote.exe`).
 *    - Linux / macOS: `$XDG_RUNTIME_DIR/vibepollo/ctrl.sock` inside a `0700` owner-only directory with
 *      `0600` socket permissions and kernel `SO_PEERCRED` / `getpeereid` `UID == geteuid()` enforcement.
 *  - **Bounded Length-Prefixed JSON-RPC 2.0 Framing**: Each frame begins with a 4-byte little-endian
 *    `uint32_t` byte length (`1 <= len <= 262144`), preventing unbounded memory allocation.
 */
#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <string>
#include <string_view>

#if defined(_WIN32)
  #ifndef WIN32_LEAN_AND_MEAN
    #define WIN32_LEAN_AND_MEAN
  #endif
  #ifndef NOMINMAX
    #define NOMINMAX
  #endif
  #include <windows.h>
#else
  #include <unistd.h>
#endif

namespace vibe::local_ipc {

  inline constexpr uint32_t kMaxIpcFrameBytes = 256U * 1024U;
  inline constexpr uint32_t kIpcProtocolVersion = 1U;
  inline constexpr std::string_view kExpectedPeerBinaryWin = "vv-remote.exe";
  inline constexpr std::string_view kExpectedProductBinaryWin = "vvremote.exe";
  inline constexpr std::string_view kExpectedPeerBinaryUnix = "vv-remote";
  inline constexpr std::string_view kExpectedProductBinaryUnix = "vvremote";

  // JSON-RPC 2.0 standard & domain error codes
  inline constexpr int kRpcErrParseError = -32700;
  inline constexpr int kRpcErrInvalidRequest = -32600;
  inline constexpr int kRpcErrMethodNotFound = -32601;
  inline constexpr int kRpcErrInvalidParams = -32602;
  inline constexpr int kRpcErrInternal = -32603;
  inline constexpr int kRpcErrUnauthorizedPeer = -32001;

  // Canonical method names shared 1:1 with `desktop/src-tauri/src/host_ipc_client.rs`
  inline constexpr std::string_view kMethodPing = "host.ping";
  inline constexpr std::string_view kMethodShutdown = "host.shutdown";
  inline constexpr std::string_view kMethodPrepareUpdate = "host.prepare_update";
  inline constexpr std::string_view kMethodGetStatus = "host.get_status";
  inline constexpr std::string_view kMethodSetEnabled = "host.set_enabled";
  inline constexpr std::string_view kMethodGetConfig = "host.get_config";
  inline constexpr std::string_view kMethodSaveConfig = "host.save_config";
  inline constexpr std::string_view kMethodArmPairing = "host.arm_pairing";
  inline constexpr std::string_view kMethodListClients = "host.list_clients";
  inline constexpr std::string_view kMethodUpdateClientPermissions = "host.update_client_permissions";
  inline constexpr std::string_view kMethodRevokeClient = "host.revoke_client";
  inline constexpr std::string_view kMethodKickSession = "host.kick_session";
  inline constexpr std::string_view kMethodSetPauseInput = "host.set_pause_input";
  inline constexpr std::string_view kMethodSetPrivacyCurtain = "host.set_privacy_curtain";
  inline constexpr std::string_view kMethodListApps = "host.list_apps";
  inline constexpr std::string_view kMethodSaveApp = "host.save_app";
  inline constexpr std::string_view kMethodDeleteApp = "host.delete_app";
  inline constexpr std::string_view kMethodGetTelemetry = "host.get_telemetry";
  inline constexpr std::string_view kMethodRecoverVirtualDisplay = "host.recover_virtual_display";
  inline constexpr std::string_view kMethodListWindows = "host.list_windows";

  [[nodiscard]] constexpr std::array<uint8_t, 4> encode_frame_length_le(uint32_t len) noexcept {
    return {
      static_cast<uint8_t>(len & 0xFFU),
      static_cast<uint8_t>((len >> 8U) & 0xFFU),
      static_cast<uint8_t>((len >> 16U) & 0xFFU),
      static_cast<uint8_t>((len >> 24U) & 0xFFU),
    };
  }

  [[nodiscard]] constexpr uint32_t decode_frame_length_le(const std::array<uint8_t, 4> &hdr) noexcept {
    return static_cast<uint32_t>(hdr[0]) |
           (static_cast<uint32_t>(hdr[1]) << 8U) |
           (static_cast<uint32_t>(hdr[2]) << 16U) |
           (static_cast<uint32_t>(hdr[3]) << 24U);
  }

  [[nodiscard]] constexpr bool is_valid_frame_length(uint32_t len) noexcept {
    return len >= 2U && len <= kMaxIpcFrameBytes;
  }

  /**
   * @brief Resolves the canonical platform-native local control IPC endpoint path.
   *        - Windows: `\\.\pipe\vibepollo_local_ctrl_s<session_id>`
   *        - Linux / macOS: `$XDG_RUNTIME_DIR/vibepollo/ctrl.sock`
   *          (fallback: `/tmp/vibepollo-uid-<euid>/ctrl.sock` when `XDG_RUNTIME_DIR` is unset).
   */
  [[nodiscard]] inline std::string default_local_ipc_endpoint_path() {
#if defined(_WIN32)
    DWORD session_id = 0;
    if (!ProcessIdToSessionId(GetCurrentProcessId(), &session_id)) {
      session_id = 0;
    }
    return "\\\\.\\pipe\\vibepollo_local_ctrl_s" + std::to_string(session_id);
#else
    if (const char *xdg = std::getenv("XDG_RUNTIME_DIR"); xdg != nullptr && xdg[0] == '/') {
      std::string base(xdg);
      while (base.size() > 1U && base.back() == '/') {
        base.pop_back();
      }
      return base + "/vibepollo/ctrl.sock";
    }
#if defined(__APPLE__) && defined(_CS_DARWIN_USER_TEMP_DIR)
    {
      char buf[256] {};
      const std::size_t n = ::confstr(_CS_DARWIN_USER_TEMP_DIR, buf, sizeof(buf));
      if (n > 0U && n < sizeof(buf) && buf[0] == '/') {
        std::string base(buf);
        while (base.size() > 1U && base.back() == '/') {
          base.pop_back();
        }
        if (base.size() <= 76U) {
          return base + "/vibepollo/ctrl.sock";
        }
      }
    }
#endif
    const auto uid = static_cast<unsigned long>(::geteuid());
    return "/tmp/vibepollo-uid-" + std::to_string(uid) + "/ctrl.sock";
#endif
  }

}  // namespace vibe::local_ipc
