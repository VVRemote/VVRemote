/**
 * @file src/platform/windows/win32_privacy_curtain.h
 * @brief Clean-room C++23 Host Physical Privacy Curtain (`WDA_EXCLUDEFROMCAPTURE = 0x00000011`)
 *        with 4 Independent Instant Off-Switches & Multi-Layer Self-Loopback Anti-Avalanche Guard (< 440 lines).
 *
 * Architectural & Safety Design ("防窥幕布快捷关闭" + Anti-Avalanche Interlock):
 *  - **Physical Blackout Without Capture Blackout**: On Windows 10 2004+, a click-through topmost
 *    popup (`WS_POPUP`, `WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW |
 *    WS_EX_NOACTIVATE`) with `SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)` renders an
 *    opaque black curtain on physical monitors while DWM omits the curtain from DXGI Desktop
 *    Duplication and Windows.Graphics.Capture frames. If `SetWindowDisplayAffinity` fails on an
 *    older OS build, the window is NEVER shown so the remote stream can never be blacked out.
 *  - **4 Independent Instant Off-Switches**:
 *    1. **Client Quick-Sidebar Toggle (`VSP_NOTICE_SET_PRIVACY_CURTAIN = 7`)**: `< 1 RTT` live toggle
 *       via `apply_client_quick_toggle(enabled)`.
 *    2. **Host Local Emergency Hotkey (`Ctrl + Alt + Shift + P`)**: Registered via `RegisterHotKey`
 *       (`MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT`, `'P'`); `WM_HOTKEY` immediately hides
 *       the curtain and latches `local_hotkey_override_off_` until explicitly re-armed.
 *    3. **Host Config & Web UI Live Quick-Off (`POST /api/vsp/easytier/privacy-curtain`)**: Instant
 *       out-of-band toggle via `apply_host_ui_toggle(enabled)`.
 *    4. **Fail-Safe Auto-Dismiss**: Unconditionally tears down the curtain on graceful `CLIENT_TEARDOWN`,
 *       unexpected cellular/tunnel drop (`on_session_ended()`), `VspHostCoordinator::stop()`, or destructor.
 *  - **Multi-Layer Self-Loopback Anti-Avalanche Guard**:
 *    Rejects sessions and refuses curtain activation whenever `client_ed25519_pubkey == host_ed25519_pubkey`
 *    or `client_tag == host_uuid` / `loopback-self`, preventing infinite mirror-in-mirror encode storms
 *    and local self-blackout lockouts.
 */
#pragma once

#include <atomic>
#include <cctype>
#include <cstdint>
#include <functional>
#include <future>
#include <mutex>
#include <string>
#include <string_view>
#include <thread>

#include "../../vsp_crypto_sha256.h"
#include "../../vsp_network_policy.h"

#ifdef _WIN32
  #ifndef WIN32_LEAN_AND_MEAN
    #define WIN32_LEAN_AND_MEAN
  #endif
  #include <windows.h>
#endif

namespace platf::privacy_curtain {

  /// Public Win32 `SetWindowDisplayAffinity` constant (`WinUser.h`, Windows 10 2004 build 19041+).
  /// CRITICAL NT KERNEL GATE (`[P1-8]`): Because `0x11` embeds bit `0x01` (`WDA_MONITOR`), pre-2004
  /// Windows 10 builds (`< 19041`, e.g. 1809/1909 LTSC) accept `0x11` and fall back to `WDA_MONITOR`,
  /// blacking out BOTH the physical monitor and DXGI/WGC remote capture! We MUST hard-gate on
  /// `ntdll!RtlGetVersion` `Build >= 19041` before ever creating the curtain window.
  inline constexpr uint32_t kWdaExcludeFromCapture = 0x00000011U;
  inline constexpr uint32_t kMinWindows10BuildForWdaExclude = 19041U;

  [[nodiscard]] constexpr bool is_windows_build_wda_exclude_capable(
    uint32_t major,
    uint32_t minor,
    uint32_t build
  ) noexcept {
    (void) minor;
    return (major > 10U) || (major == 10U && build >= kMinWindows10BuildForWdaExclude);
  }
  static_assert(!is_windows_build_wda_exclude_capable(10U, 0U, 17763U));  // Win10 1809 LTSC -> blocked!
  static_assert(!is_windows_build_wda_exclude_capable(10U, 0U, 18363U));  // Win10 1909 -> blocked!
  static_assert(is_windows_build_wda_exclude_capable(10U, 0U, 19041U));   // Win10 2004+ -> safe!
  static_assert(is_windows_build_wda_exclude_capable(10U, 0U, 22631U));   // Win11 23H2 -> safe!

#ifdef _WIN32
  [[nodiscard]] inline bool query_nt_wda_exclude_from_capture_supported() noexcept {
    static std::atomic<int8_t> cached {-1};
    const int8_t cur = cached.load(std::memory_order_acquire);
    if (cur >= 0) {
      return cur != 0;
    }
    struct NtOsVersionInfoW {
      ULONG dwOSVersionInfoSize;
      ULONG dwMajorVersion;
      ULONG dwMinorVersion;
      ULONG dwBuildNumber;
      ULONG dwPlatformId;
      WCHAR szCSDVersion[128];
    };
    using FnRtlGetVersion = LONG(WINAPI *)(NtOsVersionInfoW *);
    bool supported = false;
    if (HMODULE ntdll = GetModuleHandleW(L"ntdll.dll")) {
      if (auto *rtl_get_ver = reinterpret_cast<FnRtlGetVersion>(GetProcAddress(ntdll, "RtlGetVersion"))) {
        NtOsVersionInfoW osvi {};
        osvi.dwOSVersionInfoSize = sizeof(osvi);
        if (rtl_get_ver(&osvi) == 0) {
          supported = is_windows_build_wda_exclude_capable(
            osvi.dwMajorVersion, osvi.dwMinorVersion, osvi.dwBuildNumber
          );
        }
      }
    }
    cached.store(supported ? 1 : 0, std::memory_order_release);
    return supported;
  }
#endif

  /// Public Win32 `RegisterHotKey` modifiers: `MOD_ALT (0x1) | MOD_CONTROL (0x2) | MOD_SHIFT (0x4)`.
  inline constexpr uint32_t kEmergencyHotkeyModifiers = 0x0001U | 0x0002U | 0x0004U;
  inline constexpr uint32_t kEmergencyHotkeyModNoRepeat = 0x4000U;
  inline constexpr uint32_t kEmergencyHotkeyVkP = 0x50U;  // 'P' -> Ctrl + Alt + Shift + P

  enum class CurtainTransitionSource : uint8_t {
    InitialConfig = 0,
    ClientQuickSidebar = 1,
    HostEmergencyHotkey = 2,
    HostWebUiOrConfig = 3,
    FailSafeSessionTeardown = 4,
    SelfLoopbackBlocked = 5,
  };

  struct SelfLoopbackCheckResult {
    bool is_self_loopback = false;
    bool matched_ed25519_identity = false;
    bool matched_host_uuid_or_self_tag = false;
  };

  /**
   * @brief Multi-layer self-loopback anti-avalanche detector preventing a client running on the
   *        same host from streaming its own display into itself (mirror-in-mirror feedback loop)
   *        or locking out its own physical display behind `WDA_EXCLUDEFROMCAPTURE`.
   */
  [[nodiscard]] inline SelfLoopbackCheckResult evaluate_self_loopback_avalanche_guard(
    std::string_view host_ed25519_pubkey_hex,
    std::string_view client_ed25519_pubkey_hex,
    std::string_view host_uuid = {},
    std::string_view client_uuid_or_session_tag = {}
  ) noexcept {
    auto ascii_ieq_trimmed = [](std::string_view a, std::string_view b) noexcept {
      a = vibe::policy::trim_ascii_sv(a);
      b = vibe::policy::trim_ascii_sv(b);
      if (a.empty() || a.size() != b.size()) return false;
      for (std::size_t i = 0; i < a.size(); ++i) {
        const auto ca = std::tolower(static_cast<unsigned char>(a[i]));
        const auto cb = std::tolower(static_cast<unsigned char>(b[i]));
        if (ca != cb) return false;
      }
      return true;
    };

    SelfLoopbackCheckResult res {};
    std::string host_norm, cli_norm;
    if (vibe::crypto::normalize_ed25519_hex64_lower(vibe::policy::trim_ascii_sv(host_ed25519_pubkey_hex), host_norm) &&
        vibe::crypto::normalize_ed25519_hex64_lower(vibe::policy::trim_ascii_sv(client_ed25519_pubkey_hex), cli_norm) &&
        host_norm == cli_norm) {
      res.matched_ed25519_identity = true;
      res.is_self_loopback = true;
    }

    const std::string_view cli_tag = vibe::policy::trim_ascii_sv(client_uuid_or_session_tag);
    if ((!host_uuid.empty() && ascii_ieq_trimmed(host_uuid, cli_tag)) ||
        cli_tag.starts_with("loopback-self:") ||
        ascii_ieq_trimmed(cli_tag, "loopback-self")) {
      res.matched_host_uuid_or_self_tag = true;
      res.is_self_loopback = true;
    }
    return res;
  }

  /**
   * @brief Thread-safe controller managing the host physical privacy curtain overlay window and
   *        its 4 independent instant off-switches.
   */
  class HostPrivacyCurtainController {
  public:
    HostPrivacyCurtainController() noexcept = default;
    ~HostPrivacyCurtainController() {
      shutdown_overlay_worker();
    }

    HostPrivacyCurtainController(const HostPrivacyCurtainController &) = delete;
    HostPrivacyCurtainController &operator=(const HostPrivacyCurtainController &) = delete;

    void set_on_emergency_hotkey_callback(std::function<void()> cb) {
      std::lock_guard<std::mutex> lk(mutex_);
      on_emergency_hotkey_cb_ = std::move(cb);
    }

    /// Updates persistent Privacy Screen lock (`true` = lock curtain ON even across disconnect/teardown).
    void set_privacy_screen_locked(bool locked) noexcept {
      std::lock_guard<std::mutex> lk(mutex_);
      const bool prev = privacy_screen_locked_.exchange(locked, std::memory_order_acq_rel);
      if (locked && !prev) {
        local_hotkey_latched_off_.store(false, std::memory_order_release);
      }
      if (prev != locked) {
        reconcile_locked(CurtainTransitionSource::ClientQuickSidebar);
      }
    }

    [[nodiscard]] bool is_privacy_screen_locked() const noexcept {
      return privacy_screen_locked_.load(std::memory_order_acquire);
    }

    /// Retains the active privacy curtain across unexpected network drops while waiting for reconnect.
    void enter_disconnect_grace_hold() noexcept {
      std::lock_guard<std::mutex> lk(mutex_);
      session_active_.store(false, std::memory_order_release);
      grace_hold_active_.store(true, std::memory_order_release);
      reconcile_locked(CurtainTransitionSource::InitialConfig);
    }

    /// Updates baseline host preference (`vsp_privacy_curtain_enabled`) from `sunshine.conf`.
    void set_configured_preference(bool enabled) noexcept {
      std::lock_guard<std::mutex> lk(mutex_);
      configured_enabled_.store(enabled, std::memory_order_release);
      if (!enabled) {
        client_requested_override_ = false;
        has_client_override_ = false;
      } else {
        local_hotkey_latched_off_.store(false, std::memory_order_release);
      }
      reconcile_locked(CurtainTransitionSource::InitialConfig);
    }

    /// Notifies the curtain controller that an authenticated VSP client session is active (or rejected if self-loopback).
    bool on_session_started(
      std::string_view host_ed25519_hex,
      std::string_view client_ed25519_hex,
      std::string_view host_uuid = {},
      std::string_view client_tag = {}
    ) noexcept {
      const auto guard = evaluate_self_loopback_avalanche_guard(
        host_ed25519_hex, client_ed25519_hex, host_uuid, client_tag
      );
      std::lock_guard<std::mutex> lk(mutex_);
      if (guard.is_self_loopback) {
        self_loopback_blocked_.store(true, std::memory_order_release);
        session_active_.store(false, std::memory_order_release);
        reconcile_locked(CurtainTransitionSource::SelfLoopbackBlocked);
        return false;
      }
      self_loopback_blocked_.store(false, std::memory_order_release);
      local_hotkey_latched_off_.store(false, std::memory_order_release);
      const bool was_grace_held = grace_hold_active_.exchange(false, std::memory_order_acq_rel);
      if (!was_grace_held) {
        has_client_override_ = false;
      }
      session_active_.store(true, std::memory_order_release);
      reconcile_locked(CurtainTransitionSource::InitialConfig);
      return true;
    }

    /// Off-Switch 1: Live Android Quick-Sidebar `< 1 RTT` toggle (`VSP_NOTICE_SET_PRIVACY_CURTAIN = 7`).
    void apply_client_quick_toggle(bool enabled) noexcept {
      std::lock_guard<std::mutex> lk(mutex_);
      if (!session_active_.load(std::memory_order_relaxed) ||
          self_loopback_blocked_.load(std::memory_order_relaxed)) {
        return;
      }
      has_client_override_ = true;
      client_requested_override_ = enabled;
      if (!enabled) {
        reconcile_locked(CurtainTransitionSource::ClientQuickSidebar);
        return;
      }
      // Respect local physical emergency hotkey latch (`Ctrl+Alt+Shift+P`) if pressed at the PC!
      reconcile_locked(CurtainTransitionSource::ClientQuickSidebar);
    }

    /// Off-Switch 2: Local PC emergency keyboard shortcut (`Ctrl + Alt + Shift + P` / `WM_HOTKEY`).
    void trigger_local_emergency_hotkey_dismiss() noexcept {
      std::function<void()> cb;
      {
        std::lock_guard<std::mutex> lk(mutex_);
        local_hotkey_latched_off_.store(true, std::memory_order_release);
        privacy_screen_locked_.store(false, std::memory_order_release);
        grace_hold_active_.store(false, std::memory_order_release);
        has_client_override_ = true;
        client_requested_override_ = false;
        ++emergency_hotkey_dismiss_count_;
        reconcile_locked(CurtainTransitionSource::HostEmergencyHotkey);
        cb = on_emergency_hotkey_cb_;
      }
      if (cb) {
        cb();
      }
    }

    /// Off-Switch 3: Web UI Quick-Off button (`POST /api/vsp/easytier/privacy-curtain`).
    void apply_host_ui_toggle(bool enabled) noexcept {
      std::lock_guard<std::mutex> lk(mutex_);
      configured_enabled_.store(enabled, std::memory_order_release);
      if (!enabled) {
        privacy_screen_locked_.store(false, std::memory_order_release);
        grace_hold_active_.store(false, std::memory_order_release);
      }
      has_client_override_ = true;
      client_requested_override_ = enabled;
      if (enabled) {
        local_hotkey_latched_off_.store(false, std::memory_order_release);
      }
      reconcile_locked(CurtainTransitionSource::HostWebUiOrConfig);
    }

    /// Off-Switch 4: Fail-safe instant dismissal on graceful teardown (when Privacy Screen is unlocked), grace expiry, or `stop()`.
    void fail_safe_dismiss_all() noexcept {
      std::lock_guard<std::mutex> lk(mutex_);
      session_active_.store(false, std::memory_order_release);
      grace_hold_active_.store(false, std::memory_order_release);
      privacy_screen_locked_.store(false, std::memory_order_release);
      has_client_override_ = false;
      client_requested_override_ = false;
      reconcile_locked(CurtainTransitionSource::FailSafeSessionTeardown);
    }

    [[nodiscard]] bool is_configured_enabled() const noexcept {
      return configured_enabled_.load(std::memory_order_acquire);
    }

    [[nodiscard]] bool is_curtain_visible() const noexcept {
      return curtain_visible_.load(std::memory_order_acquire);
    }

    [[nodiscard]] bool is_self_loopback_blocked() const noexcept {
      return self_loopback_blocked_.load(std::memory_order_acquire);
    }

    [[nodiscard]] bool is_local_hotkey_latched_off() const noexcept {
      return local_hotkey_latched_off_.load(std::memory_order_acquire);
    }

    [[nodiscard]] CurtainTransitionSource last_transition_source() const noexcept {
      return last_source_.load(std::memory_order_acquire);
    }

    [[nodiscard]] uint32_t emergency_hotkey_dismiss_count() const noexcept {
      std::lock_guard<std::mutex> lk(mutex_);
      return emergency_hotkey_dismiss_count_;
    }

  private:
    void reconcile_locked(CurtainTransitionSource src) noexcept {
      last_source_.store(src, std::memory_order_release);
      const bool locked = privacy_screen_locked_.load(std::memory_order_relaxed);
      const bool desired_by_policy =
        locked || (has_client_override_ ? client_requested_override_
                                        : configured_enabled_.load(std::memory_order_relaxed));
      const bool active_or_held =
        locked ||
        session_active_.load(std::memory_order_relaxed) ||
        grace_hold_active_.load(std::memory_order_relaxed);
      const bool should_show =
        active_or_held &&
        !self_loopback_blocked_.load(std::memory_order_relaxed) &&
        !local_hotkey_latched_off_.load(std::memory_order_relaxed) &&
        desired_by_policy;

      const bool prev = curtain_visible_.exchange(should_show, std::memory_order_acq_rel);
      if (prev != should_show) {
        sync_os_overlay_window_locked(should_show);
      }
    }

    void sync_os_overlay_window_locked(bool show) noexcept {
#ifdef _WIN32
      if (show) {
        ensure_win32_worker_locked();
        if (worker_tid_ != 0) {
          PostThreadMessageW(worker_tid_, WM_APP + 1, 1, 0);
        }
      } else if (worker_tid_ != 0) {
        PostThreadMessageW(worker_tid_, WM_APP + 1, 0, 0);
      }
#else
      (void) show;
#endif
    }

    void shutdown_overlay_worker() noexcept {
      fail_safe_dismiss_all();
#ifdef _WIN32
      std::thread to_join;
      {
        std::lock_guard<std::mutex> lk(mutex_);
        if (worker_tid_ != 0) {
          PostThreadMessageW(worker_tid_, WM_QUIT, 0, 0);
          worker_tid_ = 0;
        }
        to_join = std::move(worker_thread_);
      }
      if (to_join.joinable()) {
        to_join.join();
      }
#endif
    }

#ifdef _WIN32
    static LRESULT CALLBACK curtain_wnd_proc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) noexcept {
      if (msg == WM_DISPLAYCHANGE) {
        SetWindowPos(
          hwnd,
          HWND_TOPMOST,
          GetSystemMetrics(SM_XVIRTUALSCREEN),
          GetSystemMetrics(SM_YVIRTUALSCREEN),
          GetSystemMetrics(SM_CXVIRTUALSCREEN),
          GetSystemMetrics(SM_CYVIRTUALSCREEN),
          SWP_NOACTIVATE
        );
        return 0;
      }
      if (msg == WM_ERASEBKGND) {
        RECT rc {};
        GetClientRect(hwnd, &rc);
        FillRect(reinterpret_cast<HDC>(wp), &rc, static_cast<HBRUSH>(GetStockObject(BLACK_BRUSH)));
        return 1;
      }
      return DefWindowProcW(hwnd, msg, wp, lp);
    }

    void ensure_win32_worker_locked() noexcept {
      if (worker_thread_.joinable()) {
        return;
      }
      // The caller holds mutex_. Publish the message queue without taking it
      // again, otherwise the first show command times out and is lost.
      std::promise<DWORD> ready;
      auto thread_id = ready.get_future();
      worker_thread_ = std::thread([this, ready = std::move(ready)]() mutable noexcept {
        MSG init_msg {};
        PeekMessageW(&init_msg, nullptr, WM_USER, WM_USER, PM_NOREMOVE);
        ready.set_value(GetCurrentThreadId());

        static constexpr wchar_t kClassName[] = L"VibepolloPrivacyCurtainV1";
        WNDCLASSEXW wc {};
        wc.cbSize = sizeof(wc);
        wc.lpfnWndProc = &HostPrivacyCurtainController::curtain_wnd_proc;
        wc.hInstance = GetModuleHandleW(nullptr);
        wc.hbrBackground = static_cast<HBRUSH>(GetStockObject(BLACK_BRUSH));
        wc.lpszClassName = kClassName;
        (void) RegisterClassExW(&wc);

        constexpr int kHotkeyId = 0x5650;
        const bool hotkey_ok = RegisterHotKey(
          nullptr,
          kHotkeyId,
          kEmergencyHotkeyModifiers | kEmergencyHotkeyModNoRepeat,
          kEmergencyHotkeyVkP
        ) != FALSE;

        HWND hwnd = nullptr;
        auto destroy_curtain_hwnd = [&]() noexcept {
          if (hwnd != nullptr) {
            ShowWindow(hwnd, SW_HIDE);
            DestroyWindow(hwnd);
            hwnd = nullptr;
          }
        };

        MSG msg {};
        while (GetMessageW(&msg, nullptr, 0, 0) > 0) {
          if (msg.message == WM_HOTKEY && msg.wParam == static_cast<WPARAM>(kHotkeyId)) {
            destroy_curtain_hwnd();
            trigger_local_emergency_hotkey_dismiss();
            continue;
          }
          if (msg.message == WM_APP + 1) {
            if (msg.wParam != 0) {
              if (!query_nt_wda_exclude_from_capture_supported()) {
                destroy_curtain_hwnd();
                curtain_visible_.store(false, std::memory_order_release);
                continue;
              }
              if (hwnd == nullptr) {
                hwnd = CreateWindowExW(
                  WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                  kClassName,
                  L"",
                  WS_POPUP,
                  GetSystemMetrics(SM_XVIRTUALSCREEN),
                  GetSystemMetrics(SM_YVIRTUALSCREEN),
                  GetSystemMetrics(SM_CXVIRTUALSCREEN),
                  GetSystemMetrics(SM_CYVIRTUALSCREEN),
                  nullptr,
                  nullptr,
                  GetModuleHandleW(nullptr),
                  nullptr
                );
                if (hwnd != nullptr) {
                  SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
                  // Fail-safe: NEVER display the black popup unless `WDA_EXCLUDEFROMCAPTURE` succeeds!
                  if (!SetWindowDisplayAffinity(hwnd, kWdaExcludeFromCapture)) {
                    DestroyWindow(hwnd);
                    hwnd = nullptr;
                    curtain_visible_.store(false, std::memory_order_release);
                  }
                }
              }
              if (hwnd != nullptr) {
                SetWindowPos(
                  hwnd,
                  HWND_TOPMOST,
                  GetSystemMetrics(SM_XVIRTUALSCREEN),
                  GetSystemMetrics(SM_YVIRTUALSCREEN),
                  GetSystemMetrics(SM_CXVIRTUALSCREEN),
                  GetSystemMetrics(SM_CYVIRTUALSCREEN),
                  SWP_NOACTIVATE | SWP_SHOWWINDOW
                );
              }
            } else {
              destroy_curtain_hwnd();
            }
            continue;
          }
          TranslateMessage(&msg);
          DispatchMessageW(&msg);
        }

        if (hotkey_ok) {
          UnregisterHotKey(nullptr, kHotkeyId);
        }
        destroy_curtain_hwnd();
      });
      worker_tid_ = thread_id.get();
    }

    std::thread worker_thread_;
    DWORD worker_tid_ = 0;
#endif

    mutable std::mutex mutex_;
    std::atomic<bool> configured_enabled_ {vibe::policy::kDefaultVspPrivacyCurtainEnabled};
    std::atomic<bool> session_active_ {false};
    std::atomic<bool> grace_hold_active_ {false};
    std::atomic<bool> privacy_screen_locked_ {false};
    std::atomic<bool> curtain_visible_ {false};
    std::atomic<bool> self_loopback_blocked_ {false};
    std::atomic<bool> local_hotkey_latched_off_ {false};
    std::atomic<CurtainTransitionSource> last_source_ {CurtainTransitionSource::InitialConfig};
    bool has_client_override_ = false;
    bool client_requested_override_ = false;
    uint32_t emergency_hotkey_dismiss_count_ = 0U;
    std::function<void()> on_emergency_hotkey_cb_;
  };

}  // namespace platf::privacy_curtain
