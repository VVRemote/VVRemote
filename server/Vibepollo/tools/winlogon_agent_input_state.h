/**
 * @file tools/winlogon_agent_input_state.h
 * @brief Zero-network `vibepollo_winlogon_agent` input-state tracker, always-`OVERLAPPED` interruptible pipe accept,
 *        and LPE peer verifier (< 375 lines):
 *        1. Resolves NTFS Junctions / Directory Symlinks (Scoop / WinGet) via `GetFinalPathNameByHandleW`
 *           plus `8.3` short paths (`GetFullPathNameW` + `GetLongPathNameW`) and enforces `vibepollo.exe`/`sunshine.exe`.
 *        2. `connect_pipe_overlapped_interruptible` ALWAYS binds a stack `OVERLAPPED` + `io_ev` (even if
 *           `stop_event == nullptr`) and drains `GetOverlappedResult(..., TRUE)` after `CancelIoEx`!
 *        3. Tracks 10-bit (`1024`-slot) keyboard state, 5 mouse buttons, and active Touch/Pen contacts.
 */
#pragma once

#define WIN32_LEAN_AND_MEAN
#ifndef NOMINMAX
  #define NOMINMAX
#endif

#include <Windows.h>
#include <sddl.h>

#include <algorithm>
#include <array>
#include <bitset>
#include <cstdint>
#include <cwchar>
#include <string_view>

#include "src/platform/windows/winlogon_broker_protocol.h"

#ifndef POINTER_FLAG_NONE
  #define POINTER_FLAG_NONE 0x00000000
#endif

namespace platf::winlogon_agent {

  using FnCreateSyntheticPointerDevice = HSYNTHETICPOINTERDEVICE(WINAPI *)(POINTER_INPUT_TYPE, ULONG, POINTER_FEEDBACK_MODE);
  using FnInjectSyntheticPointerInput = BOOL(WINAPI *)(HSYNTHETICPOINTERDEVICE, const POINTER_TYPE_INFO *, UINT32);
  using FnDestroySyntheticPointerDevice = VOID(WINAPI *)(HSYNTHETICPOINTERDEVICE);

  struct SyntheticPointerApi {
    FnCreateSyntheticPointerDevice create_dev = nullptr;
    FnInjectSyntheticPointerInput inject = nullptr;
    FnDestroySyntheticPointerDevice destroy_dev = nullptr;
    HSYNTHETICPOINTERDEVICE touch_dev = nullptr;
    HSYNTHETICPOINTERDEVICE pen_dev = nullptr;

    void init_once() noexcept {
      if (inject) return;
      HMODULE u32 = GetModuleHandleW(L"user32.dll");
      if (!u32) return;
      create_dev = reinterpret_cast<FnCreateSyntheticPointerDevice>(GetProcAddress(u32, "CreateSyntheticPointerDevice"));
      inject = reinterpret_cast<FnInjectSyntheticPointerInput>(GetProcAddress(u32, "InjectSyntheticPointerInput"));
      destroy_dev = reinterpret_cast<FnDestroySyntheticPointerDevice>(GetProcAddress(u32, "DestroySyntheticPointerDevice"));
      if (create_dev) {
        touch_dev = create_dev(PT_TOUCH, 10, POINTER_FEEDBACK_DEFAULT);
        pen_dev = create_dev(PT_PEN, 1, POINTER_FEEDBACK_DEFAULT);
      }
    }

    ~SyntheticPointerApi() {
      if (destroy_dev) {
        if (touch_dev) destroy_dev(touch_dev);
        if (pen_dev) destroy_dev(pen_dev);
      }
    }
  };

  /// Enforces `FILE_FLAG_FIRST_PIPE_INSTANCE (0x00080000)` via `build_first_instance_pipe_open_mode` so any
  /// pre-squatted `input_v3` or `vram_v3` named pipe fails closed immediately with `INVALID_HANDLE_VALUE`!
  inline HANDLE create_strict_first_instance_pipe(std::wstring_view pipe_path, bool overlapped = true) noexcept {
    PSECURITY_DESCRIPTOR sd = nullptr;
    if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(
          winlogon_broker::kBrokerNamedPipeSddlW.data(),
          SDDL_REVISION_1,
          &sd,
          nullptr)) {
      return INVALID_HANDLE_VALUE;
    }
    SECURITY_ATTRIBUTES sa {sizeof(sa), sd, FALSE};
    const DWORD open_mode = winlogon_broker::build_first_instance_pipe_open_mode(overlapped);
    HANDLE pipe = CreateNamedPipeW(
      pipe_path.data(),
      open_mode,
      PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
      1,
      sizeof(winlogon_broker::BrokerResponsePacket) * 4,
      sizeof(winlogon_broker::BrokerRequestPacket) * 4,
      0,
      &sa
    );
    LocalFree(sd);
    return pipe;
  }

  /// Interruptible `OVERLAPPED` `ConnectNamedPipe`: ALWAYS uses stack `OVERLAPPED` + `io_ev` (never `nullptr`
  /// on an `OVERLAPPED` handle, even when `stop_event == nullptr`) and drains `GetOverlappedResult(..., TRUE)`!
  inline bool connect_pipe_overlapped_interruptible(HANDLE pipe, HANDLE stop_event) noexcept {
    HANDLE io_ev = CreateEventW(nullptr, TRUE, FALSE, nullptr);
    if (!io_ev) return false;
    OVERLAPPED ov {};
    ov.hEvent = io_ev;
    bool connected = false;
    if (ConnectNamedPipe(pipe, &ov)) {
      connected = true;
    } else {
      const DWORD err = GetLastError();
      if (err == ERROR_PIPE_CONNECTED) {
        connected = true;
      } else if (err == ERROR_IO_PENDING) {
        bool io_ready = false;
        if (stop_event != nullptr) {
          HANDLE waits[2] = {stop_event, io_ev};
          io_ready = (WaitForMultipleObjects(2, waits, FALSE, INFINITE) == WAIT_OBJECT_0 + 1);
        } else {
          io_ready = (WaitForSingleObject(io_ev, INFINITE) == WAIT_OBJECT_0);
        }
        if (io_ready) {
          DWORD dummy = 0;
          connected = (GetOverlappedResult(pipe, &ov, &dummy, FALSE) != FALSE);
        } else {
          CancelIoEx(pipe, &ov);
          DWORD dummy = 0;
          (void) GetOverlappedResult(pipe, &ov, &dummy, TRUE);
        }
      }
    }
    CloseHandle(io_ev);
    return connected;
  }

  constexpr std::wstring_view strip_verbatim_win32_prefix(std::wstring_view p) noexcept {
    if (p.size() >= 4 && p[0] == L'\\' && p[1] == L'\\' && p[2] == L'?' && p[3] == L'\\') {
      return p.substr(4);
    }
    return p;
  }

  /**
   * @brief Resolves Scoop/WinGet NTFS Junctions & Directory Symlinks via `GetFinalPathNameByHandleW`
   *        (falling back to `GetFullPathNameW` + `GetLongPathNameW` for `8.3` `PROGRA~1` expansion).
   */
  inline std::wstring_view canonicalize_long_full_path(
    const wchar_t *raw_path,
    wchar_t (&full_buf)[1024],
    wchar_t (&long_buf)[1024]
  ) noexcept {
    if (!raw_path || raw_path[0] == L'\0') return {};

    HANDLE fh = CreateFileW(
      raw_path,
      0,
      FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
      nullptr,
      OPEN_EXISTING,
      FILE_FLAG_BACKUP_SEMANTICS,
      nullptr
    );
    if (fh != INVALID_HANDLE_VALUE) {
      const DWORD fin_len = GetFinalPathNameByHandleW(fh, long_buf, 1024, 0);
      CloseHandle(fh);
      if (fin_len > 0 && fin_len < 1024) {
        std::wstring_view sv(long_buf, fin_len);
        if (sv.size() >= 8 && sv.substr(0, 4) == L"\\\\?\\" &&
            winlogon_broker::wpath_iequals(sv.substr(4, 4), L"UNC\\")) {
          long_buf[6] = L'\\';
          return std::wstring_view(long_buf + 6, fin_len - 6);
        }
        return strip_verbatim_win32_prefix(sv);
      }
    }

    const DWORD full_len = GetFullPathNameW(raw_path, 1024, full_buf, nullptr);
    const wchar_t *stage1 = (full_len > 0 && full_len < 1024) ? full_buf : raw_path;
    const DWORD long_len = GetLongPathNameW(stage1, long_buf, 1024);
    if (long_len > 0 && long_len < 1024) {
      return strip_verbatim_win32_prefix(std::wstring_view(long_buf, long_len));
    }
    const std::size_t fallback_len = (full_len > 0 && full_len < 1024) ? full_len : std::wcslen(raw_path);
    return strip_verbatim_win32_prefix(std::wstring_view(stage1, fallback_len));
  }

  inline bool verify_pipe_client_same_session_and_install_dir(
    HANDLE pipe,
    DWORD self_session_id,
    ULONG &out_client_pid
  ) noexcept {
    out_client_pid = 0;
    if (!GetNamedPipeClientProcessId(pipe, &out_client_pid) || out_client_pid == 0) return false;

    DWORD client_session_id = 0xFFFFFFFFU;
    if (!ProcessIdToSessionId(out_client_pid, &client_session_id) || client_session_id != self_session_id) {
      return false;
    }

    wchar_t agent_raw[1024] {};
    const DWORD agent_len = GetModuleFileNameW(nullptr, agent_raw, 1024);
    if (agent_len == 0 || agent_len >= 1024) return false;

    HANDLE client_proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, out_client_pid);
    if (!client_proc) return false;
    wchar_t client_raw[1024] {};
    DWORD client_len = 1024;
    const BOOL got_name = QueryFullProcessImageNameW(client_proc, 0, client_raw, &client_len);
    CloseHandle(client_proc);
    if (!got_name || client_len == 0) return false;

    wchar_t agent_full[1024] {}, agent_long[1024] {};
    wchar_t client_full[1024] {}, client_long[1024] {};
    const auto agent_canon = canonicalize_long_full_path(agent_raw, agent_full, agent_long);
    const auto client_canon = canonicalize_long_full_path(client_raw, client_full, client_long);
    return winlogon_broker::is_trusted_client_image_path(agent_canon, client_canon);
  }

  class HeldInputSafetyTracker {
  public:
    static constexpr uint16_t key_slot(const KEYBDINPUT &ki) noexcept {
      const bool use_scan = ((ki.dwFlags & KEYEVENTF_SCANCODE) != 0 && ki.wScan != 0);
      const uint16_t code = use_scan ? static_cast<uint16_t>(ki.wScan & 0xFFU)
                                     : static_cast<uint16_t>(ki.wVk & 0xFFU);
      const uint16_t ext = ((ki.dwFlags & KEYEVENTF_EXTENDEDKEY) != 0) ? 0x0100U : 0U;
      const uint16_t sc_bit = use_scan ? 0x0200U : 0U;
      return static_cast<uint16_t>(sc_bit | ext | code);
    }

    void record_injected_inputs(const INPUT *inputs, uint32_t count) noexcept {
      for (uint32_t i = 0; i < count; ++i) {
        const INPUT &in = inputs[i];
        if (in.type == INPUT_KEYBOARD) {
          if ((in.ki.dwFlags & KEYEVENTF_UNICODE) != 0) continue;
          const uint16_t slot = key_slot(in.ki);
          if ((in.ki.dwFlags & KEYEVENTF_KEYUP) != 0) {
            held_keys_.reset(slot);
          } else {
            held_keys_.set(slot);
            key_templates_[slot] = in.ki;
          }
        } else if (in.type == INPUT_MOUSE) {
          update_mouse_mask(in.mi.dwFlags, in.mi.mouseData);
        }
      }
    }

    void record_injected_pointers(const winlogon_broker::WirePointerRecord *recs, uint32_t count) noexcept {
      for (uint32_t i = 0; i < count; ++i) {
        const auto &r = recs[i];
        const bool active =
          (r.pointer_flags & (0x0002U | 0x0004U | 0x00010000U)) != 0 &&
          (r.pointer_flags & (0x00040000U | 0x00008000U)) == 0;
        if (r.pointer_kind == static_cast<uint8_t>(winlogon_broker::BrokerInputKind::PenPointer)) {
          pen_active_ = active;
          pen_last_ = r;
        } else {
          upsert_touch_slot(r, active);
        }
      }
    }

    void release_all_on_current_desktop(SyntheticPointerApi &ptr_api) noexcept {
      std::array<INPUT, 64> batch {};
      uint32_t n = 0;
      auto flush = [&]() noexcept {
        if (n > 0) {
          (void) SendInput(n, batch.data(), sizeof(INPUT));
          n = 0;
        }
      };
      auto emit_mouse_up = [&](DWORD up_flag, DWORD mouse_data = 0) noexcept {
        if (n == batch.size()) flush();
        INPUT &m = batch[n++];
        m = {};
        m.type = INPUT_MOUSE;
        m.mi.dwFlags = up_flag;
        m.mi.mouseData = mouse_data;
      };

      if ((held_mouse_mask_ & 0x01U) != 0) emit_mouse_up(MOUSEEVENTF_LEFTUP);
      if ((held_mouse_mask_ & 0x02U) != 0) emit_mouse_up(MOUSEEVENTF_RIGHTUP);
      if ((held_mouse_mask_ & 0x04U) != 0) emit_mouse_up(MOUSEEVENTF_MIDDLEUP);
      if ((held_mouse_mask_ & 0x08U) != 0) emit_mouse_up(MOUSEEVENTF_XUP, XBUTTON1);
      if ((held_mouse_mask_ & 0x10U) != 0) emit_mouse_up(MOUSEEVENTF_XUP, XBUTTON2);
      held_mouse_mask_ = 0;

      for (std::size_t slot = 0; slot < key_templates_.size(); ++slot) {
        if (held_keys_.test(slot)) {
          if (n == batch.size()) flush();
          INPUT &k = batch[n++];
          k = {};
          k.type = INPUT_KEYBOARD;
          k.ki = key_templates_[slot];
          k.ki.dwFlags |= KEYEVENTF_KEYUP;
          held_keys_.reset(slot);
        }
      }
      flush();

      if (active_touch_count_ > 0 && ptr_api.inject && ptr_api.touch_dev) {
        std::array<POINTER_TYPE_INFO, 10> cancel_infos {};
        for (uint32_t i = 0; i < active_touch_count_; ++i) {
          const auto &src = active_touches_[i];
          auto &dst = cancel_infos[i];
          dst.type = PT_TOUCH;
          dst.touchInfo.pointerInfo.pointerType = PT_TOUCH;
          dst.touchInfo.pointerInfo.pointerId = src.pointer_id;
          dst.touchInfo.pointerInfo.ptPixelLocation = POINT {src.pt_pixel_x, src.pt_pixel_y};
          dst.touchInfo.pointerInfo.pointerFlags =
            static_cast<POINTER_FLAGS>(((src.pointer_flags & 0x0004U) ? 0x00040000U : 0x00020000U) | 0x00008000U);
        }
        (void) ptr_api.inject(ptr_api.touch_dev, cancel_infos.data(), active_touch_count_);
      }
      active_touch_count_ = 0;

      if (pen_active_ && ptr_api.inject && ptr_api.pen_dev) {
        POINTER_TYPE_INFO cancel_pen {};
        cancel_pen.type = PT_PEN;
        cancel_pen.penInfo.pointerInfo.pointerType = PT_PEN;
        cancel_pen.penInfo.pointerInfo.pointerId = pen_last_.pointer_id;
        cancel_pen.penInfo.pointerInfo.ptPixelLocation = POINT {pen_last_.pt_pixel_x, pen_last_.pt_pixel_y};
        cancel_pen.penInfo.pointerInfo.pointerFlags =
          static_cast<POINTER_FLAGS>(((pen_last_.pointer_flags & 0x0004U) ? 0x00040000U : 0x00020000U) | 0x00008000U);
        (void) ptr_api.inject(ptr_api.pen_dev, &cancel_pen, 1);
      }
      pen_active_ = false;
    }

    [[nodiscard]] bool has_any_held_state() const noexcept {
      return held_mouse_mask_ != 0 || held_keys_.any() || active_touch_count_ > 0 || pen_active_;
    }

  private:
    void update_mouse_mask(DWORD flags, DWORD mouse_data) noexcept {
      if ((flags & MOUSEEVENTF_LEFTDOWN) != 0) held_mouse_mask_ |= 0x01U;
      if ((flags & MOUSEEVENTF_LEFTUP) != 0) held_mouse_mask_ &= ~0x01U;
      if ((flags & MOUSEEVENTF_RIGHTDOWN) != 0) held_mouse_mask_ |= 0x02U;
      if ((flags & MOUSEEVENTF_RIGHTUP) != 0) held_mouse_mask_ &= ~0x02U;
      if ((flags & MOUSEEVENTF_MIDDLEDOWN) != 0) held_mouse_mask_ |= 0x04U;
      if ((flags & MOUSEEVENTF_MIDDLEUP) != 0) held_mouse_mask_ &= ~0x04U;
      if ((flags & MOUSEEVENTF_XDOWN) != 0) held_mouse_mask_ |= ((mouse_data == XBUTTON2) ? 0x10U : 0x08U);
      if ((flags & MOUSEEVENTF_XUP) != 0) held_mouse_mask_ &= ~((mouse_data == XBUTTON2) ? 0x10U : 0x08U);
    }

    void upsert_touch_slot(const winlogon_broker::WirePointerRecord &rec, bool active) noexcept {
      for (uint32_t i = 0; i < active_touch_count_; ++i) {
        if (active_touches_[i].pointer_id == rec.pointer_id) {
          if (active) active_touches_[i] = rec;
          else active_touches_[i] = active_touches_[--active_touch_count_];
          return;
        }
      }
      if (active && active_touch_count_ < active_touches_.size()) {
        active_touches_[active_touch_count_++] = rec;
      }
    }

    std::bitset<1024> held_keys_ {};
    std::array<KEYBDINPUT, 1024> key_templates_ {};
    uint32_t held_mouse_mask_ = 0;
    std::array<winlogon_broker::WirePointerRecord, 10> active_touches_ {};
    uint32_t active_touch_count_ = 0;
    bool pen_active_ = false;
    winlogon_broker::WirePointerRecord pen_last_ {};
  };

}  // namespace platf::winlogon_agent
