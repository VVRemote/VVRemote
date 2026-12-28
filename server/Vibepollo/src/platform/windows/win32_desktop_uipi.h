/**
 * @file src/platform/windows/win32_desktop_uipi.h
 * @brief Shared header-only Win32 UIPI inspection, `tl_uipi_cache_epoch` $O(1)$ 4-tier cache invalidation
 *        (`invalidate_all_uipi_caches()` across Desktop, 2-slot `HWND` L1, 64-slot `PID` L2, and `16x16`
 *        `MoveHit`), `100 ms` screen metrics cache, and `GetCursorPos`-free `MOUSEEVENTF_ABSOLUTE` mapping (< 325 lines).
 */
#pragma once

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>

#ifdef _WIN32
  #ifndef WIN32_LEAN_AND_MEAN
    #define WIN32_LEAN_AND_MEAN
  #endif
  #include <windows.h>
  #ifdef _MSC_VER
    #include <wtsapi32.h>
  #endif
#endif

#include "winlogon_broker_protocol.h"

namespace platf::win32_uipi {

  inline constexpr uint32_t kIntegrityMediumRid = 0x2000U;
  inline constexpr uint32_t kIntegrityHighRid = 0x3000U;
  inline constexpr uint32_t kIntegritySystemRid = 0x4000U;

  /// Windows PIDs are multiples of 4 (`low 2 bits == 0`); shifting right by 2 utilizes all 64 slots!
  constexpr std::size_t pid_cache_slot_index(uint32_t pid) noexcept {
    return static_cast<std::size_t>((pid >> 2) & 63U);
  }

  /// Unified pixel-center `[0..65535]` absolute mouse encoder: `((2 * px + 1) * 65535) / (2 * span)`.
  constexpr int32_t pixel_to_win32_abs_coord(double px, int32_t span) noexcept {
    const int64_t safe_span = span > 1 ? span : 1;
    const double finite_px = std::isfinite(px) ? px : 0.0;
    const int64_t clamped_px = std::clamp<int64_t>(static_cast<int64_t>(std::llround(finite_px)), 0, safe_span - 1);
    return static_cast<int32_t>(
      std::clamp<int64_t>(((2LL * clamped_px + 1LL) * 65535LL) / (2LL * safe_span), 0LL, 65535LL)
    );
  }

  constexpr bool wcscasecmp_desktop_name(const wchar_t *a, const wchar_t *b) noexcept {
    if (!a || !b) {
      return false;
    }
    while (*a && *b) {
      wchar_t ca = (*a >= L'A' && *a <= L'Z') ? static_cast<wchar_t>(*a - L'A' + L'a') : *a;
      wchar_t cb = (*b >= L'A' && *b <= L'Z') ? static_cast<wchar_t>(*b - L'A' + L'a') : *b;
      if (ca != cb) {
        return false;
      }
      ++a;
      ++b;
    }
    return *a == *b;
  }

  constexpr void map_mouse_target_pixel(
    bool is_mouse,
    uint32_t mouse_flags,
    int32_t dx,
    int32_t dy,
    int32_t cursor_x,
    int32_t cursor_y,
    int32_t origin_x,
    int32_t origin_y,
    int32_t span_w,
    int32_t span_h,
    int32_t &out_x,
    int32_t &out_y
  ) noexcept {
    constexpr uint32_t kMouseMove = 0x0001U;
    constexpr uint32_t kMouseAbsolute = 0x8000U;
    const int32_t safe_w = span_w > 1 ? span_w : 1;
    const int32_t safe_h = span_h > 1 ? span_h : 1;

    if (is_mouse && (mouse_flags & kMouseAbsolute) != 0) {
      const int64_t clamped_dx = std::clamp<int64_t>(dx, 0, 65535);
      const int64_t clamped_dy = std::clamp<int64_t>(dy, 0, 65535);
      const int64_t raw_x = static_cast<int64_t>(origin_x) + ((clamped_dx * safe_w) / 65536LL);
      const int64_t raw_y = static_cast<int64_t>(origin_y) + ((clamped_dy * safe_h) / 65536LL);
      out_x = static_cast<int32_t>(std::clamp<int64_t>(raw_x, origin_x, static_cast<int64_t>(origin_x) + safe_w - 1));
      out_y = static_cast<int32_t>(std::clamp<int64_t>(raw_y, origin_y, static_cast<int64_t>(origin_y) + safe_h - 1));
      return;
    }

    int64_t pred_x = cursor_x;
    int64_t pred_y = cursor_y;
    if (is_mouse && (mouse_flags & kMouseMove) != 0) {
      pred_x += dx;
      pred_y += dy;
    }
    out_x = static_cast<int32_t>(std::clamp<int64_t>(pred_x, origin_x, static_cast<int64_t>(origin_x) + safe_w - 1));
    out_y = static_cast<int32_t>(std::clamp<int64_t>(pred_y, origin_y, static_cast<int64_t>(origin_y) + safe_h - 1));
  }

#ifdef _WIN32
  inline uint32_t &tl_uipi_cache_epoch() noexcept {
    thread_local uint32_t tl_epoch = 1U;
    return tl_epoch;
  }

  /// $O(1)$ instant invalidation across all 4 `thread_local` UIPI caches (Desktop, HWND L1, PID L2, MoveHit).
  inline void invalidate_all_uipi_caches() noexcept {
    uint32_t &ep = tl_uipi_cache_epoch();
    ++ep;
    if (ep == 0U) {
      ep = 1U;
    }
  }

  inline void invalidate_desktop_access_cache() noexcept {
    invalidate_all_uipi_caches();
  }

  inline bool is_current_process_session_wts_active() noexcept {
  #ifdef _MSC_VER
    static const DWORD s_my_sid = []() noexcept {
      DWORD sid = 0;
      return ProcessIdToSessionId(GetCurrentProcessId(), &sid) ? sid : 0U;
    }();
    if (s_my_sid == 0U) {
      return true;
    }
    LPWSTR state_buf = nullptr;
    DWORD bytes = 0;
    if (WTSQuerySessionInformationW(
          WTS_CURRENT_SERVER_HANDLE,
          s_my_sid,
          WTSConnectState,
          &state_buf,
          &bytes
        ) &&
        state_buf != nullptr) {
      const auto st = *reinterpret_cast<const WTS_CONNECTSTATE_CLASS *>(state_buf);
      WTSFreeMemory(state_buf);
      return st == WTSActive;
    }
    return WTSGetActiveConsoleSessionId() == s_my_sid;
  #else
    return true;
  #endif
  }

  inline bool is_input_desktop_accessible(bool *out_is_secure_desktop = nullptr) noexcept {
    if (!is_current_process_session_wts_active()) {
      if (out_is_secure_desktop) {
        *out_is_secure_desktop = true;
      }
      return false;
    }
    HDESK d = OpenInputDesktop(0, FALSE, 0x0001U /*DESKTOP_READOBJECTS*/);
    if (!d) {
      if (out_is_secure_desktop) {
        *out_is_secure_desktop = true;
      }
      return false;
    }
    bool is_wl = false;
    wchar_t name[64] {};
    DWORD needed = 0;
    if (GetUserObjectInformationW(d, 2 /*UOI_NAME*/, name, sizeof(name), &needed)) {
      is_wl = wcscasecmp_desktop_name(name, L"Winlogon") || wcscasecmp_desktop_name(name, L"SAD");
    }
    CloseDesktop(d);
    if (out_is_secure_desktop) {
      *out_is_secure_desktop = is_wl;
    }
    return !is_wl;
  }

  struct DesktopAccessCacheState {
    ULONGLONG expires_tick = 0;
    uint32_t epoch = 0;
    bool accessible = true;
    bool is_secure = false;
  };

  inline bool is_input_desktop_accessible_fast(
    bool allow_fast_cache = false,
    bool *out_is_secure_desktop = nullptr
  ) noexcept {
    thread_local DesktopAccessCacheState tl_desk {};
    const uint32_t cur_epoch = tl_uipi_cache_epoch();
    const ULONGLONG now = GetTickCount64();
    if (allow_fast_cache && tl_desk.epoch == cur_epoch && now < tl_desk.expires_tick) {
      if (out_is_secure_desktop) {
        *out_is_secure_desktop = tl_desk.is_secure;
      }
      return tl_desk.accessible;
    }
    bool sec = false;
    const bool acc = is_input_desktop_accessible(&sec);
    tl_desk = DesktopAccessCacheState {now + 8ULL, cur_epoch, acc, sec};
    if (out_is_secure_desktop) {
      *out_is_secure_desktop = sec;
    }
    return acc;
  }

  struct CachedScreenMetrics {
    int32_t vx = 0, vy = 0, vw = 1920, vh = 1080, pw = 1920, ph = 1080;
    ULONGLONG expires_tick = 0;
    uint32_t epoch = 0;
  };

  inline CachedScreenMetrics query_screen_metrics_cached(bool allow_fast_cache) noexcept {
    thread_local CachedScreenMetrics tl_sm {};
    const uint32_t cur_epoch = tl_uipi_cache_epoch();
    const ULONGLONG now = GetTickCount64();
    if (allow_fast_cache && tl_sm.epoch == cur_epoch && now < tl_sm.expires_tick) {
      return tl_sm;
    }
    tl_sm.vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
    tl_sm.vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
    tl_sm.vw = (std::max) (1, GetSystemMetrics(SM_CXVIRTUALSCREEN));
    tl_sm.vh = (std::max) (1, GetSystemMetrics(SM_CYVIRTUALSCREEN));
    tl_sm.pw = (std::max) (1, GetSystemMetrics(SM_CXSCREEN));
    tl_sm.ph = (std::max) (1, GetSystemMetrics(SM_CYSCREEN));
    tl_sm.expires_tick = now + 100ULL;
    tl_sm.epoch = cur_epoch;
    return tl_sm;
  }

  inline winlogon_broker::WindowUipiProfile query_process_uipi_profile_uncached(DWORD pid) noexcept {
    if (pid == 0) {
      return {kIntegrityMediumRid, false};
    }
    auto read_token_profile = [](HANDLE proc, uint32_t fallback_rid) noexcept -> winlogon_broker::WindowUipiProfile {
      winlogon_broker::WindowUipiProfile prof {fallback_rid, false};
      HANDLE tok = nullptr;
      if (!OpenProcessToken(proc, TOKEN_QUERY, &tok)) {
        return prof;
      }
      std::array<uint8_t, 128> buf {};
      DWORD len = 0;
      if (GetTokenInformation(tok, TokenIntegrityLevel, buf.data(), static_cast<DWORD>(buf.size()), &len)) {
        const auto *tml = reinterpret_cast<const TOKEN_MANDATORY_LABEL *>(buf.data());
        if (tml->Label.Sid && IsValidSid(tml->Label.Sid)) {
          const UCHAR n = *GetSidSubAuthorityCount(tml->Label.Sid);
          if (n > 0) {
            prof.integrity_rid = *GetSidSubAuthority(tml->Label.Sid, static_cast<DWORD>(n - 1));
          }
        }
      }
      DWORD ui_acc = 0;
      if (GetTokenInformation(tok, TokenUIAccess, &ui_acc, sizeof(ui_acc), &len)) {
        prof.has_ui_access = (ui_acc != 0);
      }
      CloseHandle(tok);
      return prof;
    };

    static const DWORD s_self_pid = GetCurrentProcessId();
    if (pid == s_self_pid) {
      static const winlogon_broker::WindowUipiProfile self_cached =
        read_token_profile(GetCurrentProcess(), kIntegrityMediumRid);
      return self_cached;
    }

    HANDLE proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
    if (!proc) {
      return {kIntegritySystemRid, true};
    }
    const auto prof = read_token_profile(proc, kIntegrityHighRid);
    CloseHandle(proc);
    return prof;
  }

  /// 2-slot `16 ms` `(GA_ROOT HWND -> WindowUipiProfile)` L1 cache + 64-slot `500 ms` PID L2 cache, both tagged with `epoch`.
  inline winlogon_broker::WindowUipiProfile query_hwnd_uipi_profile_fast(
    HWND hwnd,
    bool allow_l1_cache = true
  ) noexcept {
    if (!hwnd) {
      return {kIntegrityMediumRid, false};
    }

    HWND root = GetAncestor(hwnd, GA_ROOT);
    const HWND target_hwnd = root ? root : hwnd;

    struct HwndL1Slot {
      HWND hwnd = nullptr;
      ULONGLONG expires_tick = 0;
      uint32_t epoch = 0;
      winlogon_broker::WindowUipiProfile profile {};
    };

    thread_local std::array<HwndL1Slot, 2> tl_hwnd_l1 {};
    thread_local uint8_t tl_hwnd_victim = 0;
    const uint32_t cur_epoch = tl_uipi_cache_epoch();
    const ULONGLONG now = GetTickCount64();
    if (allow_l1_cache) {
      for (const auto &s : tl_hwnd_l1) {
        if (s.epoch == cur_epoch && s.hwnd == target_hwnd && now < s.expires_tick) {
          return s.profile;
        }
      }
    }

    DWORD pid = 0;
    GetWindowThreadProcessId(target_hwnd, &pid);
    if (pid == 0) {
      return {kIntegrityMediumRid, false};
    }

    struct PidCacheSlot {
      DWORD pid = 0;
      ULONGLONG expires_tick = 0;
      uint32_t epoch = 0;
      winlogon_broker::WindowUipiProfile profile {};
    };

    thread_local std::array<PidCacheSlot, 64> tl_cache {};
    auto &slot = tl_cache[pid_cache_slot_index(pid)];
    winlogon_broker::WindowUipiProfile resolved {};
    if (slot.epoch == cur_epoch && slot.pid == pid && now < slot.expires_tick) {
      resolved = slot.profile;
    } else {
      resolved = query_process_uipi_profile_uncached(pid);
      slot = PidCacheSlot {pid, now + 500ULL, cur_epoch, resolved};
    }

    tl_hwnd_l1[tl_hwnd_victim & 1U] = HwndL1Slot {target_hwnd, now + 16ULL, cur_epoch, resolved};
    ++tl_hwnd_victim;
    return resolved;
  }

  inline POINT resolve_target_screen_point(const INPUT *opt_in, bool allow_fast_cache = false) noexcept {
    const bool is_mouse = (opt_in != nullptr && opt_in->type == INPUT_MOUSE);
    const uint32_t flags = is_mouse ? opt_in->mi.dwFlags : 0U;
    const bool is_abs = is_mouse && ((flags & MOUSEEVENTF_ABSOLUTE) != 0);
    const bool use_vdesk = !is_abs || ((flags & MOUSEEVENTF_VIRTUALDESK) != 0);

    const CachedScreenMetrics sm = query_screen_metrics_cached(allow_fast_cache);
    const int32_t origin_x = use_vdesk ? sm.vx : 0;
    const int32_t origin_y = use_vdesk ? sm.vy : 0;
    const int32_t span_w = use_vdesk ? sm.vw : sm.pw;
    const int32_t span_h = use_vdesk ? sm.vh : sm.ph;

    POINT cur {origin_x + span_w / 2, origin_y + span_h / 2};
    if (!is_abs) {
      GetCursorPos(&cur);
    }
    int32_t tx = cur.x, ty = cur.y;
    map_mouse_target_pixel(
      is_mouse,
      flags,
      is_mouse ? opt_in->mi.dx : 0,
      is_mouse ? opt_in->mi.dy : 0,
      cur.x,
      cur.y,
      origin_x,
      origin_y,
      span_w,
      span_h,
      tx,
      ty
    );
    return POINT {tx, ty};
  }

  inline HWND resolve_hit_hwnd_fast(POINT target_pt, HWND fg_hwnd, bool is_pure_move) noexcept {
    struct MoveHitCache {
      HWND fg = nullptr;
      int32_t cell_x = INT32_MIN;
      int32_t cell_y = INT32_MIN;
      ULONGLONG expires_tick = 0;
      uint32_t epoch = 0;
      HWND hit = nullptr;
    };

    thread_local MoveHitCache tl_hit {};
    const uint32_t cur_epoch = tl_uipi_cache_epoch();
    const ULONGLONG now = GetTickCount64();
    const int32_t cx = target_pt.x >> 4;
    const int32_t cy = target_pt.y >> 4;

    if (is_pure_move && tl_hit.epoch == cur_epoch && tl_hit.fg == fg_hwnd &&
        tl_hit.cell_x == cx && tl_hit.cell_y == cy && now < tl_hit.expires_tick) {
      return tl_hit.hit;
    }
    const HWND fresh_hit = WindowFromPoint(target_pt);
    tl_hit = MoveHitCache {fg_hwnd, cx, cy, now + 16ULL, cur_epoch, fresh_hit};
    return fresh_hit;
  }
#endif

}  // namespace platf::win32_uipi
