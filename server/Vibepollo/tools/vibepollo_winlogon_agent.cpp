/**
 * @file tools/vibepollo_winlogon_agent.cpp
 * @brief Minimal Zero-Network Privileged Desktop Helper (`winsta0\Winlogon` & UIPI Session-Scoped Dual-Pipe Agent):
 *        - Fail-closed `wmain()` exit if SYSTEM-only `Global\VibepolloAgentGracefulStop_v3_<sid>` cannot be created!
 *        - Fail-closed `FILE_FLAG_FIRST_PIPE_INSTANCE (0x00080000)` enforcement on BOTH `input_v3` and `vram_v3`
 *          pipes (aborting immediately on `ERROR_ACCESS_DENIED` pre-squat)!
 *        - Consumes one-time inherited anonymous-pipe `64-bit auth_secret` (`SecureZeroMemory`-scrubbed) and
 *          enforces `kBrokerReqFlagAllowWinlogonDesktop` (the active stream input grant)
 *          before injecting ANY mouse/keyboard/touch/pen event onto `Winlogon / SAD` (< 480 lines).
 */
#define WIN32_LEAN_AND_MEAN
#ifndef NOMINMAX
  #define NOMINMAX
#endif

#include <Windows.h>
#include <WtsApi32.h>

#include <algorithm>
#include <array>
#include <atomic>
#include <cstdint>
#include <cwchar>
#include <thread>

#include "src/platform/windows/winlogon_broker_protocol.h"
#include "tools/winlogon_agent_dxgi_producer.h"
#include "tools/winlogon_agent_input_state.h"
#include "tools/winlogon_agent_uac_cancel.h"
#ifdef _MSC_VER
  #include <shellapi.h>
  #include "src/platform/windows/win32_display_recovery.h"
#endif

#ifndef TOUCH_MASK_CONTACTAREA
  #define TOUCH_MASK_CONTACTAREA 0x00000001
#endif

using namespace platf::winlogon_broker;
using namespace platf::winlogon_agent;

namespace {

  std::atomic<bool> g_agent_stop_flag {false};
  std::atomic<uint64_t> g_agent_auth_secret {0ULL};
  HANDLE g_graceful_stop_event = nullptr;

  bool should_agent_stop() noexcept {
    if (g_agent_stop_flag.load(std::memory_order_acquire)) {
      return true;
    }
    if (g_graceful_stop_event && WaitForSingleObject(g_graceful_stop_event, 0) == WAIT_OBJECT_0) {
      g_agent_stop_flag.store(true, std::memory_order_release);
      return true;
    }
    return false;
  }

  void trigger_fail_closed_agent_stop() noexcept {
    g_agent_stop_flag.store(true, std::memory_order_release);
    if (g_graceful_stop_event) {
      SetEvent(g_graceful_stop_event);
    }
  }

  bool is_agent_session_still_active(DWORD self_session_id) noexcept {
    const DWORD active_console = WTSGetActiveConsoleSessionId();
    if (active_console == self_session_id) {
      return true;
    }
#ifdef _MSC_VER
    LPWSTR state_buf = nullptr;
    DWORD state_bytes = 0;
    if (WTSQuerySessionInformationW(
          WTS_CURRENT_SERVER_HANDLE, self_session_id, WTSConnectState, &state_buf, &state_bytes) &&
        state_buf != nullptr) {
      const auto st = *reinterpret_cast<const WTS_CONNECTSTATE_CLASS *>(state_buf);
      WTSFreeMemory(state_buf);
      if (st == WTSActive) {
        return true;
      }
    }
#endif
    return active_console == 0xFFFFFFFFU;
  }

  void sample_active_desktop_cursor(BrokerResponsePacket &resp) noexcept {
    resp.cursor_x = kInvalidWinlogonCursorCoord;
    resp.cursor_y = kInvalidWinlogonCursorCoord;
#ifdef _MSC_VER
    CURSORINFO ci {};
    ci.cbSize = sizeof(ci);
    if (GetCursorInfo(&ci)) {
      if ((ci.flags & CURSOR_SHOWING) == 0) {
        return;
      }
      POINT pt = ci.ptScreenPos;
      (void) GetPhysicalCursorPos(&pt);
      resp.cursor_x = static_cast<int16_t>(std::clamp<LONG>(pt.x, -32767L, 32767L));
      resp.cursor_y = static_cast<int16_t>(std::clamp<LONG>(pt.y, -32767L, 32767L));
      return;
    }
#endif
    POINT pt {};
    if (GetCursorPos(&pt)) {
      resp.cursor_x = static_cast<int16_t>(std::clamp<LONG>(pt.x, -32767L, 32767L));
      resp.cursor_y = static_cast<int16_t>(std::clamp<LONG>(pt.y, -32767L, 32767L));
    }
  }

  /// Acquires `pipe_path` strictly with `FILE_FLAG_FIRST_PIPE_INSTANCE (0x00080000)`.
  /// Fails closed immediately if pre-squatted (`ERROR_ACCESS_DENIED`) so a squatter can never intercept IPC!
  HANDLE acquire_persistent_first_instance_pipe(const wchar_t *pipe_path, DWORD self_session_id) noexcept {
    if (!is_agent_session_still_active(self_session_id)) {
      trigger_fail_closed_agent_stop();
      return INVALID_HANDLE_VALUE;
    }
    HANDLE pipe = create_strict_first_instance_pipe(pipe_path, true);
    if (pipe != INVALID_HANDLE_VALUE) {
      return pipe;
    }
    // Fail closed on any pre-existing / squatted named pipe instance:
    trigger_fail_closed_agent_stop();
    return INVALID_HANDLE_VALUE;
  }

  struct CachedThreadDesktopState {
    HDESK owned_desk = nullptr;
    wchar_t desk_name[64] {};
    bool is_winlogon = false;
    ULONGLONG last_sync_tick = 0;

    ~CachedThreadDesktopState() {
      if (owned_desk) CloseDesktop(owned_desk);
    }
  };

  template<typename BeforeSwitchFn>
  bool sync_input_thread_desktop_cached(
    CachedThreadDesktopState &cache,
    bool force_rebind,
    bool &out_is_winlogon,
    BeforeSwitchFn &&on_before_switch
  ) noexcept {
    const ULONGLONG now = GetTickCount64();
    if (!force_rebind && cache.owned_desk != nullptr && (now - cache.last_sync_tick) < 16ULL) {
      out_is_winlogon = cache.is_winlogon;
      return true;
    }

    HDESK fresh = OpenInputDesktop(DF_ALLOWOTHERACCOUNTHOOK, FALSE, GENERIC_ALL);
    if (!fresh) {
      out_is_winlogon = cache.is_winlogon;
      return false;
    }

    wchar_t fresh_name[64] {};
    DWORD needed = 0;
    (void) GetUserObjectInformationW(fresh, UOI_NAME, fresh_name, sizeof(fresh_name), &needed);
    const bool fresh_wl = (fresh_name[0] != L'\0' && _wcsicmp(fresh_name, L"Default") != 0);

    if (!force_rebind && cache.owned_desk != nullptr && cache.desk_name[0] != L'\0' &&
        _wcsicmp(cache.desk_name, fresh_name) == 0) {
      CloseDesktop(fresh);
      cache.last_sync_tick = now;
      cache.is_winlogon = fresh_wl;
      out_is_winlogon = fresh_wl;
      return true;
    }

    if (cache.owned_desk != nullptr && _wcsicmp(cache.desk_name, fresh_name) != 0) {
      on_before_switch();
    }

    if (!SetThreadDesktop(fresh)) {
      CloseDesktop(fresh);
      out_is_winlogon = fresh_wl;
      return false;
    }

    if (cache.owned_desk && cache.owned_desk != fresh) CloseDesktop(cache.owned_desk);
    cache.owned_desk = fresh;
    wcsncpy_s(cache.desk_name, fresh_name, _TRUNCATE);
    cache.is_winlogon = fresh_wl;
    cache.last_sync_tick = now;
    out_is_winlogon = fresh_wl;
    return true;
  }

  uint16_t execute_input_batch(const BrokerRequestPacket &req, HeldInputSafetyTracker &safety) noexcept {
    const uint32_t count = (std::min)(req.input_count, kMaxInputBatchRecords);
    if (count == 0) return 0;
    std::array<INPUT, kMaxInputBatchRecords> batch {};
    uint32_t valid = 0;
    for (uint32_t i = 0; i < count; ++i) {
      const WireInputRecord &src = req.payload.inputs[i];
      INPUT &dst = batch[valid];
      if (src.kind == static_cast<uint8_t>(BrokerInputKind::Mouse)) {
        dst.type = INPUT_MOUSE;
        dst.mi.dx = src.dx;
        dst.mi.dy = src.dy;
        dst.mi.mouseData = src.mouseData;
        dst.mi.dwFlags = src.dwFlags;
        ++valid;
      } else if (src.kind == static_cast<uint8_t>(BrokerInputKind::Keyboard)) {
        dst.type = INPUT_KEYBOARD;
        dst.ki.wVk = src.wVk;
        dst.ki.wScan = src.wScan;
        dst.ki.dwFlags = src.dwFlags;
        ++valid;
      }
    }
    if (valid == 0) return 0;
    const UINT sent = SendInput(valid, batch.data(), sizeof(INPUT));
    if (sent > 0) safety.record_injected_inputs(batch.data(), sent);
    return static_cast<uint16_t>(sent);
  }

  uint16_t execute_pointer_batch(
    const BrokerRequestPacket &req,
    SyntheticPointerApi &ptr_api,
    HeldInputSafetyTracker &safety
  ) noexcept {
    ptr_api.init_once();
    if (!ptr_api.inject) return 0;
    const uint32_t count = (std::min)(req.input_count, kMaxPointerBatchRecords);
    if (count == 0) return 0;
    const bool is_pen =
      (req.payload.pointers[0].pointer_kind == static_cast<uint8_t>(BrokerInputKind::PenPointer));
    HSYNTHETICPOINTERDEVICE dev = is_pen ? ptr_api.pen_dev : ptr_api.touch_dev;
    if (!dev) return 0;

    std::array<POINTER_TYPE_INFO, kMaxPointerBatchRecords> infos {};
    for (uint32_t i = 0; i < count; ++i) {
      const WirePointerRecord &src = req.payload.pointers[i];
      POINTER_TYPE_INFO &dst = infos[i];
      if (is_pen) {
        dst.type = PT_PEN;
        dst.penInfo.pointerInfo.pointerType = PT_PEN;
        dst.penInfo.pointerInfo.pointerId = src.pointer_id;
        dst.penInfo.pointerInfo.pointerFlags = static_cast<POINTER_FLAGS>(src.pointer_flags);
        dst.penInfo.pointerInfo.ptPixelLocation = POINT {src.pt_pixel_x, src.pt_pixel_y};
        dst.penInfo.penFlags = src.pen_or_touch_flags;
        dst.penInfo.penMask = src.pen_or_touch_mask;
        dst.penInfo.pressure = src.pressure;
        dst.penInfo.tiltX = src.tilt_x;
        dst.penInfo.tiltY = src.tilt_y;
        dst.penInfo.rotation = src.orientation;
      } else {
        dst.type = PT_TOUCH;
        dst.touchInfo.pointerInfo.pointerType = PT_TOUCH;
        dst.touchInfo.pointerInfo.pointerId = src.pointer_id;
        dst.touchInfo.pointerInfo.pointerFlags = static_cast<POINTER_FLAGS>(src.pointer_flags);
        dst.touchInfo.pointerInfo.ptPixelLocation = POINT {src.pt_pixel_x, src.pt_pixel_y};
        dst.touchInfo.touchFlags = src.pen_or_touch_flags;
        dst.touchInfo.touchMask = src.pen_or_touch_mask;
        dst.touchInfo.pressure = src.pressure;
        dst.touchInfo.orientation = src.orientation;
        if ((src.pen_or_touch_mask & TOUCH_MASK_CONTACTAREA) != 0) {
          if (src.rc_right > src.rc_left && src.rc_bottom > src.rc_top) {
            dst.touchInfo.rcContact = RECT {src.rc_left, src.rc_top, src.rc_right, src.rc_bottom};
          } else {
            const LONG r = static_cast<LONG>((std::max<uint16_t>)(1, src.contact_radius_px));
            dst.touchInfo.rcContact = RECT {src.pt_pixel_x - r, src.pt_pixel_y - r, src.pt_pixel_x + r, src.pt_pixel_y + r};
          }
        }
      }
    }
    if (ptr_api.inject(dev, infos.data(), count)) {
      safety.record_injected_pointers(req.payload.pointers.data(), count);
      return static_cast<uint16_t>(count);
    }
    return 0;
  }

  /// Dedicated Pure-Win32 Input Worker (`\\.\pipe\vibepollo_winlogon_input_v3_s<client_sid>`).
  void run_dedicated_input_pipe_worker(DWORD self_session_id, DWORD client_session_id = 0xFFFFFFFFU) noexcept {
    if (client_session_id == 0xFFFFFFFFU) client_session_id = self_session_id;
    CachedThreadDesktopState desk_cache;
    SyntheticPointerApi pointer_api;
    HeldInputSafetyTracker safety_tracker;
    wchar_t pipe_path[96] {};
    format_broker_input_pipe_path(client_session_id, pipe_path);

    HANDLE pipe = acquire_persistent_first_instance_pipe(pipe_path, self_session_id);
    if (pipe == INVALID_HANDLE_VALUE) return;

    while (!should_agent_stop()) {
      if (!is_agent_session_still_active(self_session_id)) {
        trigger_fail_closed_agent_stop();
        break;
      }

      const bool connected = connect_pipe_overlapped_interruptible(pipe, g_graceful_stop_event);
      if (!connected || should_agent_stop()) {
        DisconnectNamedPipe(pipe);
        continue;
      }

      ULONG pipe_client_pid = 0;
      const bool valid_peer =
        verify_pipe_client_same_session_and_install_dir(pipe, client_session_id, pipe_client_pid);

      BrokerRequestPacket req {};
      const uint64_t expected_secret = g_agent_auth_secret.load(std::memory_order_acquire);
      while (valid_peer && !should_agent_stop() &&
             read_broker_request(pipe, req, BrokerPipeChannel::InputOnly, g_graceful_stop_event)) {
        BrokerResponsePacket resp {};
        resp.magic = kBrokerWireMagic;
        resp.version = kBrokerWireVersion;

        const uint64_t expected_auth = compute_request_auth_tag(req, client_session_id, expected_secret);
        if (req.client_pid != pipe_client_pid || req.auth_tag != expected_auth) {
          resp.status = static_cast<uint16_t>(BrokerStatus::InvalidRequest);
          (void) write_exact_interruptible(pipe, &resp, sizeof(resp), g_graceful_stop_event);
          break;
        }

        bool is_winlogon = false;
        auto release_before_switch = [&]() noexcept {
          safety_tracker.release_all_on_current_desktop(pointer_api);
        };
        sync_input_thread_desktop_cached(desk_cache, false, is_winlogon, release_before_switch);
        resp.on_winlogon_desktop = is_winlogon ? 1 : 0;
        const bool winlogon_authorized = (req.output_index & kBrokerReqFlagAllowWinlogonDesktop) != 0U;

        switch (static_cast<BrokerOp>(req.op)) {
          case BrokerOp::PingStatus:
            resp.status = static_cast<uint16_t>(BrokerStatus::Ok);
            break;
          case BrokerOp::InjectInputBatch: {
            if (is_winlogon && !winlogon_authorized) {
              resp.injected_count = 0;
              resp.status = static_cast<uint16_t>(BrokerStatus::AccessDeniedOrNoBroker);
              break;
            }
            uint16_t sent = execute_input_batch(req, safety_tracker);
            if (sent == 0 &&
                sync_input_thread_desktop_cached(desk_cache, true, is_winlogon, release_before_switch)) {
              resp.on_winlogon_desktop = is_winlogon ? 1 : 0;
              if (is_winlogon && !winlogon_authorized) {
                resp.injected_count = 0;
                resp.status = static_cast<uint16_t>(BrokerStatus::AccessDeniedOrNoBroker);
                break;
              }
              sent = execute_input_batch(req, safety_tracker);
            }
            resp.injected_count = sent;
            resp.status = static_cast<uint16_t>(sent > 0 ? BrokerStatus::Ok : BrokerStatus::DeviceOrDuplicationError);
            break;
          }
          case BrokerOp::InjectPointerBatch: {
            if (is_winlogon && !winlogon_authorized) {
              resp.injected_count = 0;
              resp.status = static_cast<uint16_t>(BrokerStatus::AccessDeniedOrNoBroker);
              break;
            }
            uint16_t sent = execute_pointer_batch(req, pointer_api, safety_tracker);
            if (sent == 0 &&
                sync_input_thread_desktop_cached(desk_cache, true, is_winlogon, release_before_switch)) {
              resp.on_winlogon_desktop = is_winlogon ? 1 : 0;
              if (is_winlogon && !winlogon_authorized) {
                resp.injected_count = 0;
                resp.status = static_cast<uint16_t>(BrokerStatus::AccessDeniedOrNoBroker);
                break;
              }
              sent = execute_pointer_batch(req, pointer_api, safety_tracker);
            }
            resp.injected_count = sent;
            resp.status = static_cast<uint16_t>(sent > 0 ? BrokerStatus::Ok : BrokerStatus::DeviceOrDuplicationError);
            break;
          }
          case BrokerOp::InspectUacPrompt:
          case BrokerOp::CancelUacPrompt: {
            resp.status = static_cast<uint16_t>(BrokerStatus::AccessDeniedOrNoBroker);
            const bool inspect = static_cast<BrokerOp>(req.op) == BrokerOp::InspectUacPrompt;
            const bool permitted = req.output_index == static_cast<uint32_t>(RecoveryScope::Controller) ||
                                   req.output_index == static_cast<uint32_t>(RecoveryScope::PrivacyHold);
            PromptIdentity prompt {req.target_adapter_luid_low, req.client_known_generation};
            if (!permitted || (!inspect && !prompt) || self_session_id != client_session_id ||
                !is_agent_session_still_active(self_session_id) ||
                !sync_input_thread_desktop_cached(desk_cache, true, is_winlogon, release_before_switch) ||
                !is_winlogon || desk_cache.desk_name[0] == L'\0') break;
            resp.on_winlogon_desktop = 1;
            const auto outcome = cancel_active_uac_consent_on_winlogon(
              self_session_id, desk_cache.owned_desk, prompt, inspect);
            if (inspect && outcome == UacCancelOutcome::Observed) {
              resp.texture_generation = prompt.pid;
              resp.frame_id = prompt.created;
              resp.status = static_cast<uint16_t>(BrokerStatus::Ok);
            } else if (!inspect && outcome == UacCancelOutcome::Cancelled &&
                       sync_input_thread_desktop_cached(desk_cache, true, is_winlogon, release_before_switch) &&
                       !is_winlogon && _wcsicmp(desk_cache.desk_name, L"Default") == 0) {
              resp.on_winlogon_desktop = 0;
              resp.status = static_cast<uint16_t>(BrokerStatus::Ok);
            }
            break;
          }
          default:
            resp.status = static_cast<uint16_t>(BrokerStatus::InvalidRequest);
            break;
        }

        sample_active_desktop_cursor(resp);
        if (!write_exact_interruptible(pipe, &resp, sizeof(resp), g_graceful_stop_event)) break;
      }

      if (safety_tracker.has_any_held_state()) {
        bool is_wl = false;
        sync_input_thread_desktop_cached(desk_cache, true, is_wl, []() noexcept {});
        safety_tracker.release_all_on_current_desktop(pointer_api);
      }

      DisconnectNamedPipe(pipe);
    }

    if (safety_tracker.has_any_held_state()) {
      bool is_wl = false;
      sync_input_thread_desktop_cached(desk_cache, true, is_wl, []() noexcept {});
      safety_tracker.release_all_on_current_desktop(pointer_api);
    }
    CloseHandle(pipe);
  }

  /// Dedicated DXGI Shared-VRAM Worker (`\\.\pipe\vibepollo_winlogon_vram_v3_s<client_sid>`).
  void run_dedicated_vram_pipe_worker(DWORD self_session_id, DWORD client_session_id = 0xFFFFFFFFU) noexcept {
    if (client_session_id == 0xFFFFFFFFU) client_session_id = self_session_id;
    CachedThreadDesktopState desk_cache;
    WinlogonDxgiSharedProducer dxgi_producer;
    wchar_t pipe_path[96] {};
    format_broker_vram_pipe_path(client_session_id, pipe_path);

    HANDLE pipe = acquire_persistent_first_instance_pipe(pipe_path, self_session_id);
    if (pipe == INVALID_HANDLE_VALUE) return;
#ifdef _MSC_VER
    ULONGLONG next_display_reconcile_tick = 0;
#endif

    while (!should_agent_stop()) {
      if (!is_agent_session_still_active(self_session_id)) {
        trigger_fail_closed_agent_stop();
        break;
      }
#ifdef _MSC_VER
      (void) platf::display_recovery::reconcile_console_session_display();
#endif

      const bool connected = connect_pipe_overlapped_interruptible(pipe, g_graceful_stop_event);
      if (!connected || should_agent_stop()) {
        DisconnectNamedPipe(pipe);
        continue;
      }

      ULONG pipe_client_pid = 0;
      const bool valid_peer =
        verify_pipe_client_same_session_and_install_dir(pipe, client_session_id, pipe_client_pid);

      BrokerRequestPacket req {};
      const uint64_t expected_secret = g_agent_auth_secret.load(std::memory_order_acquire);
      while (valid_peer && !should_agent_stop() &&
             read_broker_request(pipe, req, BrokerPipeChannel::VramOnly, g_graceful_stop_event)) {
        BrokerResponsePacket resp {};
        resp.magic = kBrokerWireMagic;
        resp.version = kBrokerWireVersion;

        const uint64_t expected_auth = compute_request_auth_tag(req, client_session_id, expected_secret);
        if (req.client_pid != pipe_client_pid || req.auth_tag != expected_auth) {
          resp.status = static_cast<uint16_t>(BrokerStatus::InvalidRequest);
          (void) write_exact_interruptible(pipe, &resp, sizeof(resp), g_graceful_stop_event);
          break;
        }

        bool is_winlogon = false;
        sync_input_thread_desktop_cached(desk_cache, true, is_winlogon, [&]() noexcept {
          dxgi_producer.reset_duplication();
        });
#ifdef _MSC_VER
        if (const ULONGLONG now_tick = GetTickCount64(); now_tick >= next_display_reconcile_tick) {
          next_display_reconcile_tick = now_tick + 200ULL;
          if (platf::display_recovery::reconcile_console_session_display()) {
            dxgi_producer.reset_duplication();
          }
        }
#endif
        resp.on_winlogon_desktop = is_winlogon ? 1 : 0;

        switch (static_cast<BrokerOp>(req.op)) {
          case BrokerOp::PingStatus:
            resp.status = static_cast<uint16_t>(BrokerStatus::Ok);
            break;
          case BrokerOp::AcquireSharedFrame: {
            LUID luid {};
            luid.LowPart = req.target_adapter_luid_low;
            luid.HighPart = req.target_adapter_luid_high;
            const BrokerStatus st = dxgi_producer.capture_and_share(
              pipe_client_pid,
              req.client_known_generation,
              luid,
              req.output_index,
              (std::min<uint32_t>)(req.wait_timeout_ms, 100U),
              is_winlogon,
              resp
            );
            resp.status = static_cast<uint16_t>(st);
            break;
          }
          default:
            resp.status = static_cast<uint16_t>(BrokerStatus::InvalidRequest);
            break;
        }

        sample_active_desktop_cursor(resp);
        if (!write_exact_interruptible(pipe, &resp, sizeof(resp), g_graceful_stop_event)) {
          if (resp.duplicated_nt_texture_handle != 0) {
            WinlogonDxgiSharedProducer::reclaim_leaked_client_nt_handle(
              pipe_client_pid, resp.duplicated_nt_texture_handle
            );
            dxgi_producer.invalidate_client_handle_cache(pipe_client_pid);
          }
          break;
        }
      }

      // A new receiver must acquire its own initial image, even if the
      // desktop has not repainted since the previous receiver disconnected.
      dxgi_producer.reset_duplication();
      DisconnectNamedPipe(pipe);
    }
    CloseHandle(pipe);
  }

  DWORD parse_optional_client_session_arg(DWORD fallback_sid) noexcept {
#ifdef _MSC_VER
    int argc = 0;
    LPWSTR *argv = CommandLineToArgvW(GetCommandLineW(), &argc);
    if (!argv) return fallback_sid;
    DWORD resolved = fallback_sid;
    for (int i = 1; i + 1 < argc; ++i) {
      if (_wcsicmp(argv[i], L"--client-session") == 0) {
        wchar_t *endp = nullptr;
        const unsigned long v = std::wcstoul(argv[i + 1], &endp, 10);
        if (endp != argv[i + 1] && *endp == L'\0' && v > 0UL && v < 0xFFFFFFFFUL) {
          resolved = static_cast<DWORD>(v);
        }
      }
    }
    LocalFree(argv);
    return resolved;
#else
    return fallback_sid;
#endif
  }

}  // namespace

int run_embedded_winlogon_agent() noexcept {
  (void) harden_current_process_dacl_against_same_uid_injection();

  uint64_t inherited_secret = 0ULL;
  if (consume_inherited_one_time_auth_secret_env(inherited_secret)) {
    g_agent_auth_secret.store(inherited_secret, std::memory_order_release);
    scrub_sensitive_memory(&inherited_secret, sizeof(inherited_secret));
  }

  DWORD self_session_id = 0;
  ProcessIdToSessionId(GetCurrentProcessId(), &self_session_id);
  const DWORD client_session_id = parse_optional_client_session_arg(self_session_id);

  g_graceful_stop_event = create_system_only_graceful_stop_event(self_session_id);
  if (!g_graceful_stop_event) {
    return 1;
  }
  g_agent_stop_flag.store(false, std::memory_order_release);

  std::thread input_worker([self_session_id, client_session_id]() {
    run_dedicated_input_pipe_worker(self_session_id, client_session_id);
  });

  run_dedicated_vram_pipe_worker(self_session_id, client_session_id);

  trigger_fail_closed_agent_stop();
  if (input_worker.joinable()) {
    input_worker.join();
  }
  CloseHandle(g_graceful_stop_event);
  g_graceful_stop_event = nullptr;
  return 0;
}

#ifndef VIBE_HOST_EMBEDDED_WINLOGON_AGENT
int wmain() {
  return run_embedded_winlogon_agent();
}
#endif
