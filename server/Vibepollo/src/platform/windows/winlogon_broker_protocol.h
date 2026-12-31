/**
 * @file src/platform/windows/winlogon_broker_protocol.h
 * @brief Privilege-separated Windows Service (`sunshinesvc`) + Winlogon/UIPI Dual-Pipe Agent
 *        wire protocol (v3 compact 56B header + variable-length records: 80B single event),
 *        per-session pipe names, SYSTEM-only stop-event SDDL, `FILE_FLAG_FIRST_PIPE_INSTANCE` enforcement,
 *        `compute_request_auth_tag` (< 550 lines).
 */
#pragma once

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <cwchar>
#include <string_view>
#include <type_traits>

#include "win32_process_hardening.h"

namespace platf::winlogon_broker {

  inline constexpr std::wstring_view kBrokerInputNamedPipePathW = L"\\\\.\\pipe\\vibepollo_winlogon_input_v3";
  inline constexpr std::wstring_view kBrokerVramNamedPipePathW = L"\\\\.\\pipe\\vibepollo_winlogon_vram_v3";
  inline constexpr std::wstring_view kBrokerNamedPipePathW = kBrokerInputNamedPipePathW;
  inline constexpr std::wstring_view kActiveUserHostEventPrefixW = L"Global\\VibepolloActiveUserHost_S";
  inline constexpr std::wstring_view kAgentGracefulStopEventPrefixW = L"Global\\VibepolloAgentGracefulStop_v3_";

  /// SYSTEM-only DACL for `Global\VibepolloAgentGracefulStop_v3_<sid>` blocking user-mode `SetEvent` DoS!
  inline constexpr std::wstring_view kAgentGracefulStopEventSddlW = L"O:SYG:SYD:P(A;;GA;;;SY)";

  /// Least-privilege SDDL granting Interactive Users (`IU`) ONLY start (`RP`)/status on service.
  inline constexpr std::string_view kInteractiveStartOnlyServiceSddlUtf8 =
    "D:(A;;CCLCSWRPWPDTLOCRRC;;;SY)"
    "(A;;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;BA)"
    "(A;;CCLCSWRPLOCRRC;;;IU)"
    "(A;;CCLCSWLOCRRC;;;SU)";
  inline constexpr std::wstring_view kInteractiveStartOnlyServiceSddlW =
    L"D:(A;;CCLCSWRPWPDTLOCRRC;;;SY)"
    L"(A;;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;BA)"
    L"(A;;CCLCSWRPLOCRRC;;;IU)"
    L"(A;;CCLCSWLOCRRC;;;SU)";

  /// Protected Named Pipe DACL (`D:P`): `SYSTEM` & `BA` full control; `IU` granted explicit
  /// `(FILE_GENERIC_READ | FILE_GENERIC_WRITE) & ~FILE_CREATE_PIPE_INSTANCE (0x0004) = 0x0012019b`
  /// so same-UID `Medium-IL` processes can read/write bytes without ever creating pipe instances!
  inline constexpr std::string_view kBrokerNamedPipeSddlUtf8 =
    "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x0012019b;;;IU)";
  inline constexpr std::wstring_view kBrokerNamedPipeSddlW =
    L"D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x0012019b;;;IU)";
  static_assert((0x0012019bU & 0x00000004U) == 0U, "IU pipe mask must omit FILE_CREATE_PIPE_INSTANCE (0x0004)");

  inline constexpr uint32_t kBrokerFirstPipeInstanceFlag = 0x00080000U;  // FILE_FLAG_FIRST_PIPE_INSTANCE
  inline constexpr uint32_t kBrokerPipeAccessDuplex = 0x00000003U;       // PIPE_ACCESS_DUPLEX
  inline constexpr uint32_t kBrokerFileFlagOverlapped = 0x40000000U;     // FILE_FLAG_OVERLAPPED

  /// Unconditionally sets `FILE_FLAG_FIRST_PIPE_INSTANCE (0x00080000)` on all initial broker `CreateNamedPipeW` calls!
  [[nodiscard]] constexpr uint32_t build_first_instance_pipe_open_mode(bool overlapped) noexcept {
    return kBrokerPipeAccessDuplex | kBrokerFirstPipeInstanceFlag |
           (overlapped ? kBrokerFileFlagOverlapped : 0U);
  }
  static_assert((build_first_instance_pipe_open_mode(true) & kBrokerFirstPipeInstanceFlag) != 0U);
  static_assert((build_first_instance_pipe_open_mode(false) & kBrokerFirstPipeInstanceFlag) != 0U);

  /// Authenticated request flag (stored in `BrokerRequestPacket::output_index` on input ops, covered by `auth_tag`)
  /// carrying the current authenticated session’s input authorization.
  inline constexpr uint32_t kBrokerReqFlagAllowWinlogonDesktop = 0x01U;

  inline constexpr std::array<const wchar_t *, 9> kStrippedHostPrivilegesW = {
    L"SeDebugPrivilege",
    L"SeImpersonatePrivilege",
    L"SeAssignPrimaryTokenPrivilege",
    L"SeTcbPrivilege",
    L"SeTakeOwnershipPrivilege",
    L"SeLoadDriverPrivilege",
    L"SeBackupPrivilege",
    L"SeRestorePrivilege",
    L"SeSecurityPrivilege",
  };

  inline constexpr uint32_t kBrokerWireMagic = 0x56505742U;  // "VPWB"
  inline constexpr uint16_t kBrokerWireVersion = 3;
  inline constexpr uint32_t kMaxInputBatchRecords = 64;
  inline constexpr uint32_t kMaxPointerBatchRecords = 10;
  inline constexpr std::size_t kBrokerRequestHeaderBytes = 56;

  enum class BrokerOp : uint16_t {
    PingStatus = 1,
    AcquireSharedFrame = 2,
    InjectInputBatch = 3,
    InjectPointerBatch = 4,
    CancelUacPrompt = 5,
    InspectUacPrompt = 6,
  };

  // Only for the two local UAC operations. A privacy hold cannot grant
  // keyboard or pointer access. No process identity is sent over VSP.
  enum class RecoveryScope : uint32_t {
    Controller = kBrokerReqFlagAllowWinlogonDesktop,
    PrivacyHold = 2U,
  };
  struct PromptIdentity {
    uint32_t pid = 0;
    uint64_t created = 0;
    explicit operator bool() const noexcept { return pid && created; }
    bool operator==(const PromptIdentity &) const noexcept = default;
  };

  enum class BrokerPipeChannel : uint8_t {
    Any = 0,
    InputOnly = 1,
    VramOnly = 2,
  };

  enum class BrokerStatus : uint16_t {
    Ok = 0,
    TimeoutNoFrame = 1,
    DesktopSwitchReinit = 2,
    AccessDeniedOrNoBroker = 3,
    DeviceOrDuplicationError = 4,
    SessionMismatchDenied = 5,
    InvalidRequest = 6,
  };

  enum class BrokerInputKind : uint8_t {
    Mouse = 1,
    Keyboard = 2,
    TouchPointer = 3,
    PenPointer = 4,
  };

  struct WireInputRecord {
    uint8_t kind = 0;
    uint8_t reserved0 = 0;
    uint16_t wVk = 0;
    uint16_t wScan = 0;
    uint16_t reserved1 = 0;
    uint32_t dwFlags = 0;
    uint32_t mouseData = 0;
    int32_t dx = 0;
    int32_t dy = 0;
  };
  static_assert(sizeof(WireInputRecord) == 24, "WireInputRecord must be 24B (56B hdr + 24B = 80B single event)");

  struct WirePointerRecord {
    uint8_t pointer_kind = 0;
    uint8_t reserved0 = 0;
    uint16_t reserved1 = 0;
    uint32_t pointer_id = 0;
    uint32_t pointer_flags = 0;
    int32_t pt_pixel_x = 0;
    int32_t pt_pixel_y = 0;
    uint32_t pen_or_touch_flags = 0;
    uint32_t pen_or_touch_mask = 0;
    uint32_t pressure = 0;
    int16_t tilt_x = 0;
    int16_t tilt_y = 0;
    uint16_t orientation = 0;
    uint16_t contact_radius_px = 2;
    int32_t rc_left = 0;
    int32_t rc_top = 0;
    int32_t rc_right = 0;
    int32_t rc_bottom = 0;
  };
  static_assert(sizeof(WirePointerRecord) == 56, "WirePointerRecord must be 56 bytes");

  struct BrokerRequestPacket {
    uint32_t magic = kBrokerWireMagic;
    uint16_t version = kBrokerWireVersion;
    uint16_t op = 0;
    uint32_t client_pid = 0;
    uint32_t input_count = 0;
    int32_t target_adapter_luid_high = 0;
    uint32_t target_adapter_luid_low = 0;
    uint32_t output_index = 0;
    uint32_t wait_timeout_ms = 16;
    uint64_t client_known_generation = 0;
    uint64_t request_seq = 0;
    uint64_t auth_tag = 0;
    union Payload {
      std::array<WireInputRecord, kMaxInputBatchRecords> inputs;
      std::array<WirePointerRecord, kMaxPointerBatchRecords> pointers;
    } payload {};
  };
  static_assert(std::is_standard_layout_v<BrokerRequestPacket>);
  static_assert(offsetof(BrokerRequestPacket, payload) == kBrokerRequestHeaderBytes, "Fixed wire header must be 56B");

  inline constexpr int16_t kInvalidWinlogonCursorCoord = -32768;

  struct BrokerResponsePacket {
    uint32_t magic = kBrokerWireMagic;
    uint16_t version = kBrokerWireVersion;
    uint16_t status = static_cast<uint16_t>(BrokerStatus::InvalidRequest);
    uint64_t frame_id = 0;
    uint64_t acquired_qpc = 0;
    uint64_t duplicated_nt_texture_handle = 0;
    uint32_t width = 0;
    uint32_t height = 0;
    uint32_t dxgi_format = 0;
    int32_t adapter_luid_high = 0;
    uint32_t adapter_luid_low = 0;
    uint8_t on_winlogon_desktop = 0;
    uint8_t handle_generation_changed = 0;
    uint16_t injected_count = 0;
    uint32_t texture_generation = 0;
    int16_t cursor_x = kInvalidWinlogonCursorCoord;
    int16_t cursor_y = kInvalidWinlogonCursorCoord;
  };
  static_assert(sizeof(BrokerResponsePacket) == 64, "BrokerResponsePacket must be 64 bytes");

  struct WindowUipiProfile {
    uint32_t integrity_rid = 0x2000U;
    bool has_ui_access = false;
  };

  constexpr bool would_uipi_block_sender(
    uint32_t sender_rid,
    bool sender_ui_access,
    bool is_secure_desktop,
    WindowUipiProfile fg,
    WindowUipiProfile hit
  ) noexcept {
    if (is_secure_desktop) return sender_rid < 0x4000U;
    const auto blocked = [&](WindowUipiProfile t) constexpr noexcept {
      return (sender_rid < t.integrity_rid) || (!sender_ui_access && t.has_ui_access && sender_rid < 0x4000U);
    };
    return blocked(fg) || blocked(hit);
  }

  constexpr bool verify_service_sddl_invariants(std::string_view sddl) noexcept {
    const auto iu_pos = sddl.find(";;;IU)");
    if (iu_pos == std::string_view::npos || sddl.find(";;;WD)") != std::string_view::npos) return false;
    const auto ace_start = sddl.rfind('(', iu_pos);
    if (ace_start == std::string_view::npos) return false;
    const auto ace = sddl.substr(ace_start, iu_pos - ace_start + 6);
    return ace.find("DC") == std::string_view::npos && ace.find("WD") == std::string_view::npos &&
           ace.find("WO") == std::string_view::npos && ace.find("SD") == std::string_view::npos &&
           ace.find("GA") == std::string_view::npos && ace.find("RP") != std::string_view::npos;
  }
  static_assert(verify_service_sddl_invariants(kInteractiveStartOnlyServiceSddlUtf8));

  constexpr wchar_t fold_win_path_char(wchar_t c) noexcept {
    if (c == L'/') return L'\\';
    if (c >= L'A' && c <= L'Z') return static_cast<wchar_t>(c - L'A' + L'a');
    return c;
  }

  constexpr bool wpath_iequals(std::wstring_view a, std::wstring_view b) noexcept {
    if (a.size() != b.size()) return false;
    for (std::size_t i = 0; i < a.size(); ++i) {
      if (fold_win_path_char(a[i]) != fold_win_path_char(b[i])) return false;
    }
    return true;
  }

  constexpr std::wstring_view wpath_parent_dir(std::wstring_view path) noexcept {
    while (!path.empty() && fold_win_path_char(path.back()) == L'\\') path.remove_suffix(1);
    std::size_t sep = std::wstring_view::npos;
    for (std::size_t i = 0; i < path.size(); ++i) {
      if (fold_win_path_char(path[i]) == L'\\') sep = i;
    }
    return (sep == std::wstring_view::npos) ? std::wstring_view {} : path.substr(0, sep);
  }

  constexpr std::wstring_view wpath_filename(std::wstring_view path) noexcept {
    std::size_t sep = std::wstring_view::npos;
    for (std::size_t i = 0; i < path.size(); ++i) {
      if (fold_win_path_char(path[i]) == L'\\') sep = i;
    }
    return (sep == std::wstring_view::npos) ? path : path.substr(sep + 1);
  }

  constexpr bool is_trusted_client_exe_filename(std::wstring_view exe_name) noexcept {
    return wpath_iequals(exe_name, L"vv-host-daemon.exe") ||
           wpath_iequals(exe_name, L"vibe-host-daemon.exe") ||
           wpath_iequals(exe_name, L"vibepollo.exe") ||
           wpath_iequals(exe_name, L"sunshine.exe");
  }

  constexpr bool is_trusted_client_image_path(
    std::wstring_view agent_full_path,
    std::wstring_view client_full_path
  ) noexcept {
    if (agent_full_path.empty() || client_full_path.empty()) return false;
    if (!is_trusted_client_exe_filename(wpath_filename(client_full_path))) return false;
    const auto agent_dir = wpath_parent_dir(agent_full_path);
    const auto client_dir = wpath_parent_dir(client_full_path);
    if (agent_dir.empty() || client_dir.empty()) return false;
    if (wpath_iequals(agent_dir, client_dir)) return true;
    const auto agent_dir_leaf = wpath_filename(agent_dir);
    const auto agent_root = wpath_parent_dir(agent_dir);
    return !agent_root.empty() && wpath_iequals(agent_dir_leaf, L"tools") && wpath_iequals(agent_root, client_dir);
  }

  constexpr bool is_op_allowed_on_channel(uint16_t op, BrokerPipeChannel channel) noexcept {
    const auto bop = static_cast<BrokerOp>(op);
    if (channel == BrokerPipeChannel::InputOnly) {
      return bop == BrokerOp::PingStatus || bop == BrokerOp::InjectInputBatch ||
             bop == BrokerOp::InjectPointerBatch || bop == BrokerOp::CancelUacPrompt ||
             bop == BrokerOp::InspectUacPrompt;
    }
    if (channel == BrokerPipeChannel::VramOnly) {
      return bop == BrokerOp::PingStatus || bop == BrokerOp::AcquireSharedFrame;
    }
    return bop == BrokerOp::PingStatus || bop == BrokerOp::AcquireSharedFrame ||
           bop == BrokerOp::InjectInputBatch || bop == BrokerOp::InjectPointerBatch ||
           bop == BrokerOp::CancelUacPrompt || bop == BrokerOp::InspectUacPrompt;
  }

  constexpr bool wire_payload_byte_size(uint16_t op, uint32_t input_count, std::size_t &out_bytes) noexcept {
    out_bytes = 0;
    switch (static_cast<BrokerOp>(op)) {
      case BrokerOp::PingStatus:
      case BrokerOp::AcquireSharedFrame:
      case BrokerOp::CancelUacPrompt:
      case BrokerOp::InspectUacPrompt:
        return input_count == 0;
      case BrokerOp::InjectInputBatch:
        if (input_count > kMaxInputBatchRecords) return false;
        out_bytes = static_cast<std::size_t>(input_count) * sizeof(WireInputRecord);
        return true;
      case BrokerOp::InjectPointerBatch:
        if (input_count > kMaxPointerBatchRecords) return false;
        out_bytes = static_cast<std::size_t>(input_count) * sizeof(WirePointerRecord);
        return true;
      default:
        return false;
    }
  }

  constexpr uint64_t compute_request_auth_tag(
    const BrokerRequestPacket &req,
    uint32_t session_id,
    uint64_t auth_secret = 0ULL
  ) noexcept {
    uint64_t h = 0xCBF29CE484222325ULL ^
                 (static_cast<uint64_t>(session_id) * 0x9E3779B97F4A7C15ULL) ^
                 auth_secret;
    auto mix = [&](uint64_t v) constexpr noexcept {
      h ^= v;
      h *= 0x100000001B3ULL;
      h ^= (h >> 32);
    };
    if (auth_secret != 0ULL) {
      mix(auth_secret ^ 0xD6E8FEB86659FD93ULL);
    }
    mix(req.magic);
    mix((static_cast<uint64_t>(req.version) << 16) | req.op);
    mix((static_cast<uint64_t>(req.client_pid) << 32) | req.input_count);
    mix((static_cast<uint64_t>(static_cast<uint32_t>(req.target_adapter_luid_high)) << 32) | req.target_adapter_luid_low);
    mix((static_cast<uint64_t>(req.output_index) << 32) | req.wait_timeout_ms);
    mix(req.client_known_generation);
    mix(req.request_seq);
    if (req.op == static_cast<uint16_t>(BrokerOp::InjectInputBatch)) {
      const uint32_t n = (std::min)(req.input_count, kMaxInputBatchRecords);
      for (uint32_t i = 0; i < n; ++i) {
        const auto &r = req.payload.inputs[i];
        mix((static_cast<uint64_t>(r.kind) << 48) | (static_cast<uint64_t>(r.wVk) << 32) |
            (static_cast<uint64_t>(r.wScan) << 16) | (r.dwFlags & 0xFFFFU));
        mix((static_cast<uint64_t>(static_cast<uint32_t>(r.dx)) << 32) | static_cast<uint32_t>(r.dy));
        mix(r.mouseData ^ (static_cast<uint64_t>(r.dwFlags) << 32));
      }
    } else if (req.op == static_cast<uint16_t>(BrokerOp::InjectPointerBatch)) {
      const uint32_t n = (std::min)(req.input_count, kMaxPointerBatchRecords);
      for (uint32_t i = 0; i < n; ++i) {
        const auto &p = req.payload.pointers[i];
        mix((static_cast<uint64_t>(p.pointer_kind) << 32) | p.pointer_id);
        mix((static_cast<uint64_t>(p.pointer_flags) << 32) | static_cast<uint32_t>(p.pt_pixel_x));
        mix((static_cast<uint64_t>(static_cast<uint32_t>(p.pt_pixel_y)) << 32) | p.pressure);
        mix((static_cast<uint64_t>(p.pen_or_touch_flags) << 32) | p.pen_or_touch_mask);
        mix((static_cast<uint64_t>(static_cast<uint16_t>(p.tilt_x)) << 48) |
            (static_cast<uint64_t>(static_cast<uint16_t>(p.tilt_y)) << 32) |
            (static_cast<uint64_t>(p.orientation) << 16) | p.contact_radius_px);
        mix((static_cast<uint64_t>(static_cast<uint32_t>(p.rc_left)) << 32) | static_cast<uint32_t>(p.rc_right));
        mix((static_cast<uint64_t>(static_cast<uint32_t>(p.rc_top)) << 32) | static_cast<uint32_t>(p.rc_bottom));
      }
    }
    if (auth_secret != 0ULL) {
      mix(auth_secret);
    }
    return h;
  }

#ifdef _WIN32
  static_assert(FILE_FLAG_FIRST_PIPE_INSTANCE == kBrokerFirstPipeInstanceFlag);
  static_assert(PIPE_ACCESS_DUPLEX == kBrokerPipeAccessDuplex);
  static_assert(FILE_FLAG_OVERLAPPED == kBrokerFileFlagOverlapped);

  inline bool is_active_input_desktop_default() noexcept {
    HDESK cur = OpenInputDesktop(DF_ALLOWOTHERACCOUNTHOOK, FALSE, DESKTOP_READOBJECTS);
    if (cur == nullptr) {
      return false;
    }
    wchar_t dname[64] {};
    DWORD needed = 0;
    const bool got = GetUserObjectInformationW(cur, UOI_NAME, dname, sizeof(dname), &needed) != FALSE;
    CloseDesktop(cur);
    return got && _wcsicmp(dname, L"Default") == 0;
  }

  inline void format_broker_input_pipe_path(DWORD session_id, wchar_t (&out)[96]) noexcept {
    std::swprintf(out, 96, L"\\\\.\\pipe\\vibepollo_winlogon_input_v3_s%lu", static_cast<unsigned long>(session_id));
  }

  inline void format_broker_vram_pipe_path(DWORD session_id, wchar_t (&out)[96]) noexcept {
    std::swprintf(out, 96, L"\\\\.\\pipe\\vibepollo_winlogon_vram_v3_s%lu", static_cast<unsigned long>(session_id));
  }

  inline void format_graceful_stop_event_name(DWORD session_id, wchar_t (&out)[96]) noexcept {
    std::swprintf(out, 96, L"Global\\VibepolloAgentGracefulStop_v3_%lu", static_cast<unsigned long>(session_id));
  }

  inline void format_global_active_host_event_name(DWORD session_id, wchar_t (&out)[96]) noexcept {
    std::swprintf(out, 96, L"Global\\VibepolloActiveUserHost_S%lu", static_cast<unsigned long>(session_id));
  }

  inline void format_session_active_host_event_name(DWORD session_id, wchar_t (&out)[96]) noexcept {
    std::swprintf(
      out, 96, L"Session\\%lu\\VibepolloActiveUserHost_S%lu",
      static_cast<unsigned long>(session_id), static_cast<unsigned long>(session_id)
    );
  }

  inline void format_local_active_host_event_name(DWORD session_id, wchar_t (&out)[96]) noexcept {
    std::swprintf(out, 96, L"Local\\VibepolloActiveUserHost_S%lu", static_cast<unsigned long>(session_id));
  }

  inline HANDLE create_system_only_graceful_stop_event(DWORD session_id) noexcept {
    wchar_t name[96] {};
    format_graceful_stop_event_name(session_id, name);
    PSECURITY_DESCRIPTOR sd = nullptr;
    if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(
          kAgentGracefulStopEventSddlW.data(), SDDL_REVISION_1, &sd, nullptr)) {
      return nullptr;
    }
    SECURITY_ATTRIBUTES sa {sizeof(sa), sd, FALSE};
    HANDLE ev = CreateEventW(&sa, TRUE, FALSE, name);
    LocalFree(sd);
    return ev;
  }

  inline bool write_exact_sync(HANDLE h, const void *buf, DWORD len) noexcept {
    const auto *p = static_cast<const uint8_t *>(buf);
    DWORD total = 0;
    while (total < len) {
      DWORD w = 0;
      if (!WriteFile(h, p + total, len - total, &w, nullptr) || w == 0) return false;
      total += w;
    }
    return true;
  }

  inline bool read_exact_sync(HANDLE h, void *buf, DWORD len) noexcept {
    auto *p = static_cast<uint8_t *>(buf);
    DWORD total = 0;
    while (total < len) {
      DWORD r = 0;
      if (!ReadFile(h, p + total, len - total, &r, nullptr) || r == 0) return false;
      total += r;
    }
    return true;
  }

  inline HANDLE thread_local_overlapped_io_event() noexcept {
    struct ScopedTlsEvent {
      HANDLE h = CreateEventW(nullptr, TRUE, FALSE, nullptr);
      ~ScopedTlsEvent() {
        if (h) CloseHandle(h);
      }
    };
    thread_local ScopedTlsEvent tls_ev;
    if (!tls_ev.h) {
      tls_ev.h = CreateEventW(nullptr, TRUE, FALSE, nullptr);
    }
    return tls_ev.h;
  }

  inline bool write_exact_interruptible(HANDLE h, const void *buf, DWORD len, HANDLE stop_event = nullptr) noexcept {
    const auto *p = static_cast<const uint8_t *>(buf);
    HANDLE io_ev = thread_local_overlapped_io_event();
    if (!io_ev) return false;
    DWORD total = 0;
    while (total < len) {
      ResetEvent(io_ev);
      OVERLAPPED ov {};
      ov.hEvent = io_ev;
      DWORD w = 0;
      if (!WriteFile(h, p + total, len - total, nullptr, &ov)) {
        if (GetLastError() != ERROR_IO_PENDING) return false;
        const bool io_ready = (stop_event != nullptr)
          ? ( [&]() noexcept { HANDLE waits[2] = {stop_event, io_ev}; return WaitForMultipleObjects(2, waits, FALSE, INFINITE) == WAIT_OBJECT_0 + 1; }() )
          : (WaitForSingleObject(io_ev, INFINITE) == WAIT_OBJECT_0);
        if (!io_ready) {
          CancelIoEx(h, &ov);
          DWORD dummy = 0;
          (void) GetOverlappedResult(h, &ov, &dummy, TRUE);
          return false;
        }
      }
      if (!GetOverlappedResult(h, &ov, &w, FALSE) || w == 0) return false;
      total += w;
    }
    return true;
  }

  inline bool read_exact_interruptible(HANDLE h, void *buf, DWORD len, HANDLE stop_event = nullptr) noexcept {
    auto *p = static_cast<uint8_t *>(buf);
    HANDLE io_ev = thread_local_overlapped_io_event();
    if (!io_ev) return false;
    DWORD total = 0;
    while (total < len) {
      ResetEvent(io_ev);
      OVERLAPPED ov {};
      ov.hEvent = io_ev;
      DWORD r = 0;
      if (!ReadFile(h, p + total, len - total, nullptr, &ov)) {
        if (GetLastError() != ERROR_IO_PENDING) return false;
        const bool io_ready = (stop_event != nullptr)
          ? ( [&]() noexcept { HANDLE waits[2] = {stop_event, io_ev}; return WaitForMultipleObjects(2, waits, FALSE, INFINITE) == WAIT_OBJECT_0 + 1; }() )
          : (WaitForSingleObject(io_ev, INFINITE) == WAIT_OBJECT_0);
        if (!io_ready) {
          CancelIoEx(h, &ov);
          DWORD dummy = 0;
          (void) GetOverlappedResult(h, &ov, &dummy, TRUE);
          return false;
        }
      }
      if (!GetOverlappedResult(h, &ov, &r, FALSE) || r == 0) return false;
      total += r;
    }
    return true;
  }

  inline bool write_exact(HANDLE h, const void *buf, DWORD len) noexcept {
    return write_exact_sync(h, buf, len);
  }

  inline bool read_exact(HANDLE h, void *buf, DWORD len) noexcept {
    return read_exact_sync(h, buf, len);
  }

  inline bool write_broker_request(
    HANDLE pipe,
    BrokerRequestPacket &req,
    DWORD session_id,
    uint64_t auth_secret = 0ULL
  ) noexcept {
    std::size_t payload_bytes = 0;
    if (!wire_payload_byte_size(req.op, req.input_count, payload_bytes)) return false;
    req.auth_tag = compute_request_auth_tag(req, session_id, auth_secret);
    return write_exact_sync(pipe, &req, static_cast<DWORD>(kBrokerRequestHeaderBytes + payload_bytes));
  }

  inline bool read_broker_request(
    HANDLE pipe,
    BrokerRequestPacket &out_req,
    BrokerPipeChannel channel = BrokerPipeChannel::Any,
    HANDLE stop_event = nullptr
  ) noexcept {
    out_req = {};
    if (!read_exact_interruptible(pipe, &out_req, static_cast<DWORD>(kBrokerRequestHeaderBytes), stop_event)) {
      return false;
    }
    if (out_req.magic != kBrokerWireMagic || out_req.version != kBrokerWireVersion) return false;
    if (!is_op_allowed_on_channel(out_req.op, channel)) return false;
    std::size_t payload_bytes = 0;
    if (!wire_payload_byte_size(out_req.op, out_req.input_count, payload_bytes)) return false;
    return payload_bytes == 0 ||
           read_exact_interruptible(pipe, &out_req.payload, static_cast<DWORD>(payload_bytes), stop_event);
  }
#endif

}  // namespace platf::winlogon_broker
