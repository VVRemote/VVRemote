/**
 * @file desktop/stage-worker/tests/test_winlogon_uac.cpp
 * @brief Windows UAC / Winlogon broker protocol, capture policy, and viewport/cursor contract tests.
 */
#include "capture_policy.h"
#include "virtual_display_guard.h"
#include "host_display_input.h"
#include "host_capture_target.h"
#include "host_screen_capture.h"
#include "host_win_session.h"
#include "host_winlogon_capture.h"
#include "host_capture_adapter.h"
#include "host_uac_failsafe.h"
#include "src/platform/windows/win32_display_recovery.h"
#include "src/platform/windows/winlogon_broker_client.h"
#include "src/platform/windows/winlogon_broker_protocol.h"

#include <cstdio>
#include <chrono>
#include <cstdint>
#include <filesystem>

#define CHECK(condition) do { \
  if (!(condition)) { \
    std::fprintf(stderr, "Windows session test failed at %d: %s\n", __LINE__, #condition); \
    return 1; \
  } \
} while (false)

int main() {
  using namespace platf::winlogon_broker;
  {
    using namespace std::chrono_literals;
    using namespace vibe::host_daemon;
    int probes = 0;
    bool blocked = true;
    const auto check = [&] { ++probes; return blocked; };
    CHECK(!defer_virtual_setup(true, true, false, check));
    CHECK(!defer_virtual_setup(true, false, true, check));
    CHECK(!defer_virtual_setup(false, true, true, check));
    CHECK(probes == 0);
    CHECK(defer_virtual_setup(true, true, true, check));
    blocked = false;
    CHECK(!defer_virtual_setup(true, true, true, check));
    CHECK(probes == 2);
    CHECK(!reuse_physical_output(0, 0, false, check));
    CHECK(!reuse_physical_output(1920, 0, true, check));
    CHECK(reuse_physical_output(1920, 1080, false, check));
    CHECK(probes == 2);
    blocked = true;
    CHECK(reuse_physical_output(1920, 1080, true, check));
    blocked = false;
    CHECK(!reuse_physical_output(1920, 1080, true, check));
    CHECK(probes == 4);
    auto t = std::chrono::steady_clock::now();
    DisplayWaitReporter report;
    int calls = 0;
    const auto push = [&](bool) { ++calls; return true; };
    report.update(false, t, push);
    CHECK(!calls);
    report.update(true, t, push);
    for (int i = 1; i < 1000; ++i) report.update(true, t + i*1ms, push);
    CHECK(calls == 1 && report.waiting());
    report.update(true, t + 1s, push);
    CHECK(calls == 2);
    report.update(false, t + 1001ms, push);
    report.update(false, t + 2s, push);
    CHECK(calls == 3 && !report.waiting());

    vibe::bridge::DisplayInputGate gate;
    const auto missing = [](uint32_t) { return false; };
    const auto received = [](uint32_t id) { return id == 42; };
    {
      DisplayInputRecovery picture(gate);
      CHECK(gate.blocked());
      CHECK(!picture.needs_anchor(false, true, t, missing));
      picture.submitted(30, t);
      gate.drained(gate.ticket());
      CHECK(!gate.blocked());

      // Recovery cannot be inferred from an admitted IDR or the notification TTL.
      picture.unavailable();
      CHECK(gate.blocked() && picture.awaiting());
      CHECK(picture.needs_anchor(true, true, t, received));
      picture.submitted(42, t);
      gate.drained(gate.ticket());
      CHECK(!picture.needs_anchor(true, false, t + 999ms, missing));
      CHECK(!picture.missing_receipt());
      CHECK(picture.needs_anchor(true, false, t + 1s, missing));
      CHECK(picture.missing_receipt());
      picture.submitted(43, t + 1s);
      CHECK(picture.needs_anchor(true, false, t + 3s, missing));
      CHECK(picture.needs_anchor(true, false, t + 7s, missing));
      CHECK(!picture.needs_anchor(true, false, t + 120s, missing));
      CHECK(gate.blocked() && picture.awaiting());
      CHECK(!picture.needs_anchor(true, false, t + 121s, received));
      CHECK(!picture.awaiting() && !picture.missing_receipt() && gate.blocked());
      CHECK(picture.last_capture_was_system());
      const auto old_drain = gate.ticket();

      // The display switches again before the first input drain completes.
      CHECK(picture.needs_anchor(false, true, t + 122s, received));
      CHECK(!picture.last_capture_was_system());
      picture.submitted(44, t + 122s);
      CHECK(!picture.needs_anchor(false, false, t + 122s, received));
      CHECK(gate.blocked() && picture.awaiting());
      CHECK(!picture.needs_anchor(false, false, t + 122s, [](uint32_t id) { return id == 44; }));
      gate.drained(old_drain);
      CHECK(gate.blocked());
      gate.drained(gate.ticket());
      CHECK(!gate.blocked());

      // A second failure on the same desktop invalidates an in-flight receipt.
      picture.unavailable();
      picture.submitted(42, t);
      picture.unavailable();
      CHECK(picture.needs_anchor(false, false, t, received));
      CHECK(gate.blocked());
      picture.submitted(42, t);
      CHECK(!picture.needs_anchor(false, false, t, received));
      gate.drained(gate.ticket());
      CHECK(!gate.blocked());
    }
    CHECK(gate.blocked());
  }
  using namespace vibe::host_daemon;

  // 1. Wire protocol invariants (`sizeof == 64`, cursor sentinel, daemon allowlist):
  static_assert(sizeof(BrokerResponsePacket) == 64, "BrokerResponsePacket must stay 64 bytes");
  static_assert(kInvalidWinlogonCursorCoord == -32768, "Winlogon invalid cursor sentinel mismatch");

  BrokerResponsePacket pkt {};
  pkt.cursor_x = kInvalidWinlogonCursorCoord;
  pkt.cursor_y = kInvalidWinlogonCursorCoord;
  CHECK(pkt.cursor_x == kInvalidWinlogonCursorCoord && pkt.cursor_y == kInvalidWinlogonCursorCoord);

  CHECK(is_trusted_client_exe_filename(L"vv-host-daemon.exe"));
  CHECK(is_trusted_client_exe_filename(L"VV-HOST-DAEMON.EXE"));
  CHECK(is_trusted_client_exe_filename(L"vibe-host-daemon.exe"));
  CHECK(is_trusted_client_exe_filename(L"vibepollo.exe"));
  CHECK(!is_trusted_client_exe_filename(L"vv-stage-worker.exe"));
  CHECK(!is_trusted_client_exe_filename(L"vv-remote.exe"));
  CHECK(!is_trusted_client_exe_filename(L"cmd.exe"));
  CHECK(!is_trusted_client_exe_filename(L""));

  // 2. CapturePolicy must always select Dda (routing into WinlogonSharedCapturer) on System desktop
  // when `allow_system` is enabled, even if the user explicitly configured `CapturePreference::Wgc`,
  // and must block System desktop when `allow_system` is false:
  {
    CapturePolicy policy;
    const auto t0 = std::chrono::steady_clock::now();
    StreamCaptureOptions opts {};
    opts.preference = CapturePreference::Wgc;
    opts.allow_system = true;
    CHECK(policy.select(DesktopState::Ordinary, opts, t0) == CaptureSource::Wgc);
    CHECK(policy.select(DesktopState::System, opts, t0) == CaptureSource::Dda);

    opts.allow_system = false;
    CHECK(policy.select(DesktopState::System, opts, t0) == CaptureSource::Blocked);

    // Single-window mode must force WGC on Ordinary desktop and never leak via DDA/GDI fallback.
    opts.target_mode = CaptureTargetMode::Window;
    opts.preference = CapturePreference::Dda;
    opts.allow_system = true;
    policy.wgc_failed();
    CHECK(policy.select(DesktopState::Ordinary, opts, t0) == CaptureSource::Wgc);
    CHECK(policy.select(DesktopState::System, opts, t0) == CaptureSource::Dda);
  }

  // 3. WinlogonSharedCapturer initial/reset viewport & non-elevated broker fallback safety:
  {
    // DDA and WGC must both pick the owning adapter even when the default
    // GPU also has a monitor at (0,0). Do not fall through on a stale name,
    // rectangle or monitor handle after a hotplug.
    const StreamViewport area {0, 0, 2560, 1600};
    const WindowsCaptureTarget target {L"DISPLAY9", area, true};
    const auto display = [](const wchar_t *name, int width, UINT_PTR id) {
      DXGI_OUTPUT_DESC d {};
      wcscpy_s(d.DeviceName, name);
      d.DesktopCoordinates = {0, 0, width, 1600};
      d.AttachedToDesktop = TRUE;
      d.Monitor = reinterpret_cast<HMONITOR>(id);
      return d;
    };
    auto primary = display(L"DISPLAY1", 2560, 1), stale = display(L"DISPLAY9", 1920, 2);
    auto actual = display(L"DISPLAY9", 2560, 3);
    CHECK(capture_monitor_matches(target, actual.DeviceName, actual.DesktopCoordinates));
    CHECK(!capture_monitor_matches(target, primary.DeviceName, primary.DesktopCoordinates));
    CHECK(!capture_monitor_matches(target, stale.DeviceName, stale.DesktopCoordinates));
    const auto handle = actual.Monitor;
    bool swapped = false;
    const auto owner = [&](HMONITOR wanted) {
      UINT current = 0;
      const auto ok = find_capture_output(target, wanted,
        [&](UINT a) { current = a; return a < 3; },
        [&](UINT i, DXGI_OUTPUT_DESC &d) {
          if (current == 1) return false;
          if ((current == 0) == swapped) {
            if (i) return false;
            d = actual;
          } else {
            if (i > 1) return false;
            d = i ? stale : primary;
          }
          return true;
        });
      return ok ? static_cast<int>(current) : -1;
    };
    CHECK(owner(nullptr) == 2 && owner(handle) == 2);
    const WindowsCaptureTarget mirror {L"", area, false};
    const auto mirror_owner = [&](HMONITOR wanted) {
      UINT index = 0;
      if (!find_capture_output(mirror, wanted, [&](UINT a) { index = a; return a < 2; },
        [&](UINT i, DXGI_OUTPUT_DESC &d) { d = index ? actual : primary; return i == 0; })) return -1;
      return int(index);
    };
    CHECK(mirror_owner(handle) == 1 && mirror_owner(primary.Monitor) == 0 && mirror_owner(nullptr) < 0);
    CHECK(owner(primary.Monitor) == -1);
    actual.AttachedToDesktop = FALSE;
    CHECK(owner(nullptr) == -1);
    actual.AttachedToDesktop = TRUE;
    swapped = true;
    CHECK(owner(handle) == 0);
    actual.DesktopCoordinates.left = -2560;
    actual.DesktopCoordinates.right = 0;
    CHECK(owner(nullptr) == -1);

    using namespace std::chrono_literals;
    DdaRetry retry;
    auto now = std::chrono::steady_clock::now();
    for (const auto delay : {250ms, 500ms, 1000ms, 2000ms, 4000ms, 5000ms, 5000ms}) {
      retry.failed(now);
      CHECK(!retry.ready(now + delay - 1ms));
      now += delay;
      CHECK(retry.ready(now));
    }
    retry = {};
    retry.failed(now);
    CHECK(retry.ready(now + 250ms));
  }

  {
    using Output = WindowsCaptureTarget::Output;
    const StreamViewport left {-1920, 120, 1920, 1080};
    const WindowsCaptureTarget secondary {L"DISPLAY2", left, true};
    CHECK(secondary.matches(L"DISPLAY2", -1920, 120, 0, 1200));
    CHECK(!secondary.matches(L"DISPLAY1", -1920, 120, 0, 1200));
    CHECK(!secondary.matches(L"DISPLAY2", 0, 0, 1920, 1080));
    CHECK(!secondary.matches(L"DISPLAY2", -1920, 120, 640, 1560));
    CHECK(secondary.accepts_frame(1920, 1080));
    CHECK(!secondary.accepts_frame(2560, 1440));
    CHECK(secondary.broker_output(true, false, true, true) == Output::Preferred);
    CHECK(secondary.broker_output(false, false, true, true) == Output::None);
    CHECK(secondary.broker_output(false, false, false, true) == Output::None);
    CHECK(secondary.broker_output(false, false, false, false) == Output::None);

    // Reusing the same name after a mode switch must reject old surfaces.
    const StreamViewport resized {0, 0, 2560, 1440};
    const WindowsCaptureTarget exclusive {L"DISPLAY2", resized, true};
    CHECK(!exclusive.accepts_frame(1920, 1080));
    CHECK(exclusive.matches(L"DISPLAY2", 0, 0, 2560, 1440));
    CHECK(exclusive.broker_output(true, true, true, true) == Output::Preferred);
    const WindowsCaptureTarget missing {L"", resized, true};
    CHECK(!missing.valid());
    CHECK(!missing.accepts_frame(2560, 1440));
    CHECK(missing.broker_output(true, true, true, true) == Output::None);

    // Normal sessions still permit the secure desktop's primary and
    // auto-target broker fallback across a Windows user switch.
    const WindowsCaptureTarget normal {L"", left, false};
    CHECK(normal.valid() && normal.accepts_frame(1280, 720));
    CHECK(normal.broker_output(true, false, true, true) == Output::Primary);
    CHECK(normal.broker_output(true, false, false, true) == Output::Preferred);
    CHECK(normal.broker_output(false, false, false, true) == Output::FirstAttached);
    CHECK(normal.broker_output(false, false, false, false) == Output::Auto);

    WinlogonSharedCapturer wl;
    CHECK(!wl.has_viewport());
    wl.reset();
    CHECK(!wl.has_viewport());

    HostScreenCapturer capturer;
    const auto vp = capturer.active_capture_viewport();
    CHECK(vp.width == 0 && vp.height == 0);

    // Missing/closed target window must return false with standby backend (no DDA/GDI fallback).
    CapturedDesktopFrame frame {};
    StreamCaptureOptions win_opts {};
    win_opts.target_mode = CaptureTargetMode::Window;
    win_opts.target_window_hwnd = 0xDEAD0001ULL;
    CHECK(!capturer.capture_stream_frame(0, frame, win_opts));
    CHECK(capturer.active_backend_name() == "standby" || capturer.active_backend_name() == "suspended");
  }

  // 4. Cross-session active-stream ownership & physical display recovery state round-trip:
  {
    CHECK(win_session::is_this_daemon_active_session_owner(true));
    const DWORD fake_sid = 987654U;
    CHECK(!win_session::is_session_stream_active(fake_sid));
    HANDLE stream_ev = win_session::create_session_active_stream_event(fake_sid);
    CHECK(stream_ev != nullptr);
    CHECK(!win_session::is_session_stream_active(fake_sid));
    SetEvent(stream_ev);
    CHECK(win_session::is_session_stream_active(fake_sid));
    ResetEvent(stream_ev);
    CHECK(!win_session::is_session_stream_active(fake_sid));
    CloseHandle(stream_ev);

    CHECK(platf::display_recovery::wcs_icontains_ascii(
      L"\\\\?\\DISPLAY#SUDOVDA#4&1a2b3c&0&UID256", L"sudovda"
    ));
    CHECK(!platf::display_recovery::wcs_icontains_ascii(
      L"\\\\?\\DISPLAY#DELA1B2#5&9f8e7d&0&UID4352", L"sudovda"
    ));

    const auto temp_dir = std::filesystem::temp_directory_path() /
      ("vv_disp_rec_test_" + std::to_string(GetCurrentProcessId()));
    std::error_code ec;
    std::filesystem::create_directories(temp_dir, ec);
    const std::string temp_u8 = temp_dir.string();
    SetEnvironmentVariableA("VIBE_HOST_CONFIG_DIR", temp_u8.c_str());
    _putenv_s("VIBE_HOST_CONFIG_DIR", temp_u8.c_str());

    GUID g {0x11223344, 0x5566, 0x7788, {1, 2, 3, 4, 5, 6, 7, 8}};
    LUID luid {0xABCDU, 1};
    platf::display_recovery::write_cross_session_display_state(
      platf::display_recovery::CrossSessionDisplayMode::IsolateVirtual, luid, 77U, g
    );
    const auto st = platf::display_recovery::read_cross_session_display_state();
    CHECK(st.magic == platf::display_recovery::kCrossSessionStateMagic);
    CHECK(st.mode == static_cast<uint32_t>(platf::display_recovery::CrossSessionDisplayMode::IsolateVirtual));
    CHECK(st.adapter.LowPart == 0xABCDU && st.adapter.HighPart == 1 && st.target_id == 77U);

    platf::display_recovery::write_cross_session_display_state(
      platf::display_recovery::CrossSessionDisplayMode::Clean
    );
    CHECK(platf::display_recovery::read_cross_session_display_state().mode ==
           static_cast<uint32_t>(platf::display_recovery::CrossSessionDisplayMode::Clean));
    _putenv_s("VIBE_HOST_CONFIG_DIR", "");
    std::filesystem::remove_all(temp_dir, ec);
  }

  // 5. A time gap, a different prompt (including PID reuse), a healthy
  // interval or a new owner cannot inherit a previous wait.
  {
    using namespace std::chrono_literals;
    using Policy = UacStreamFailSafe;
    const Policy::TimePoint t0 {};
    const PromptIdentity a {17, 100}, b {18, 100}, reused {17, 101};
    Policy policy;
    const auto fill = [&](PromptIdentity p, Policy::TimePoint start) {
      for (int i = 0; i < 10; ++i)
        if (policy.observe(p, start + i * 200ms)) return false;
      return true;
    };
    CHECK(!policy.observe({}, t0) && !policy.armed());
    CHECK(fill(a, t0));
    CHECK(!policy.observe(a, t0 + 1999ms));
    CHECK(policy.observe(a, t0 + 2s));
    for (int i = 2100; i <= 6500; i += 100)
      CHECK(policy.observe(a, t0 + i * 1ms) == (i == 3500 || i == 5000));
    CHECK(policy.attempts() == 3);
    CHECK(!policy.observe(a, t0 + 12s));
    CHECK(fill(a, t0 + 12s));
    CHECK(!policy.observe(a, t0 + 14s) && policy.attempts() == 3);
    CHECK(!policy.observe({}, t0 + 15s) && !policy.armed());
    CHECK(fill(a, t0 + 16s));
    CHECK(!policy.observe(reused, t0 + 18s));
    CHECK(fill(reused, t0 + 18s));
    CHECK(!policy.observe(b, t0 + 20s));
    CHECK(!policy.observe(b, t0 + 32s));
    CHECK(fill(b, t0 + 32s));
    CHECK(policy.observe(b, t0 + 34s));
    policy.reset();
    CHECK(fill(a, t0 + 35s));
    CHECK(!policy.observe(a, t0 + 34s));  // backwards clock
    CHECK(!policy.observe(a, t0 + 37s));
    CHECK(!policy.observe({}, t0 + 38s));
    CHECK(!policy.observe(a, t0 + 39s));

    unsigned configured = 0;
    bool exclusive = true, active = true, available = false;
    auto blocked_after_attempt = [&](bool locked) {
      return privacy_restore_blocked(locked, [&] { return exclusive; }, [&] { return active; },
        [&] { ++configured; exclusive = available; });
    };
    CHECK(!blocked_after_attempt(true) && configured == 0);  // working exclusive output
    exclusive = false;
    CHECK(!blocked_after_attempt(false) && configured == 0);
    active = false;
    CHECK(!blocked_after_attempt(true) && configured == 0);
    active = true;
    CHECK(blocked_after_attempt(true) && configured == 1);
    available = true;
    CHECK(!blocked_after_attempt(true) && configured == 2 && exclusive);

    constexpr auto full = VSP_PERM_LAUNCH | VSP_PERM_INPUT;
    CHECK(recovery_allowed(7, 7, true, 1, full, false, true));
    CHECK(recovery_allowed(7, 7, true, 1, VSP_PERM_LAUNCH, true, false));
    CHECK(!recovery_allowed(7, 7, true, 1, VSP_PERM_PRESENCE, true, false));
    CHECK(!recovery_allowed(7, 7, false, 1, full, true, false));
    CHECK(!recovery_allowed(7, 7, true, 0, full, true, false));
    CHECK(!recovery_allowed(7, 8, true, 1, full, true, false));
    CHECK(!recovery_allowed(7, 0, false, 0, 0, true, false));
    CHECK(recovery_allowed(0, 0, false, 0, 0, true, false));
    CHECK(!recovery_allowed(0, 0, false, 0, 0, true, true));
    CHECK(!recovery_allowed(0, 0, false, 0, 0, false, false));
    CHECK(!recovery_allowed(0, 0, true, 0, 0, true, false));
    CHECK(!recovery_allowed(0, 0, false, 1, VSP_PERM_LAUNCH, true, false));
    CHECK(!recovery_allowed(0, 1, false, 0, 0, true, false));
    CHECK(!recovery_allowed(0, 0, false, -1, 0, true, false));
    static_assert(!is_uac_prompt_unreachable_on_stream(true, true, false, false, false));
    static_assert(!is_uac_prompt_unreachable_on_stream(true, true, false, true, true));
    static_assert(is_uac_prompt_unreachable_on_stream(true, true, false, true, false));
    static_assert(is_uac_prompt_unreachable_on_stream(true, false, false, false, false));
    static_assert(is_uac_prompt_unreachable_on_stream(true, true, true, true, true));
    static_assert(is_uac_prompt_unreachable_on_stream(false, true, false, false, false));

    UacAutoExitCoordinator recovery;
    int probes = 0, tries = 0;
    auto act = [&](PromptIdentity p) { ++tries; return p == a; };
    const auto sample = [&](auto ms, auto delay) {
      const auto now = t0 + ms;
      return recovery.sample(now, [&] { ++probes; return std::pair {a, now + delay}; }, act);
    };
    for (int i = 0; i < 2000; ++i)
      CHECK(!sample(i * 1ms, 0ms));
    CHECK(probes == 10 && tries == 0);
    recovery.reset();
    CHECK(!recovery.checking());
    for (int i = 2000; i < 4000; ++i)
      CHECK(!sample(i * 1ms, 0ms));
    CHECK(sample(4s, 0ms));
    CHECK(probes == 21 && tries == 1 && !recovery.checking());
    CHECK(!sample(5s, 500ms));
    for (int i = 5500; i < 7500; i += 100) CHECK(!sample(i * 1ms, 0ms));
    CHECK(tries == 1);
    CHECK(!sample(7500ms, 1200ms));  // a blocked reply breaks continuity
    CHECK(!sample(9s, 0ms) && tries == 1);

    // A failed inspection interrupts continuity, but cannot give an
    // unchanged prompt another three attempts. Run the real sampling loop.
    for (int interruption = 0; interruption < 4; ++interruption) {
      UacAutoExitCoordinator guard;
      unsigned decisions = 0;
      auto count = [&](PromptIdentity) { ++decisions; return false; };
      for (int ms = 0; ms <= 12000; ms += 200) {
        const auto now = t0 + ms * 1ms;
        if (ms == 6000 && interruption == 3) guard.reset();
        const auto observed = ms == 6000 && interruption == 1 ? PromptIdentity{} : a;
        const auto delay = ms == 6000 && interruption == 2 ? 700ms : 0ms;
        CHECK(!guard.sample(now, [&] { return std::pair {observed, now + delay}; }, count));
      }
      CHECK(decisions == 3);
      // A verified replacement, even with the same PID, starts a new budget.
      for (int ms = 12200; ms <= 18200; ms += 200) {
        const auto now = t0 + ms * 1ms;
        CHECK(!guard.sample(now, [&] { return std::pair {reused, now}; }, count));
      }
      CHECK(decisions == 6);
    }

    policy.reset();
    CHECK(fill(a, t0));
    CHECK(policy.observe(a, t0 + 2s));
    CHECK(!policy.observe({}, t0 + 2200ms) && !policy.armed() && policy.attempts() == 1);
    CHECK(fill(a, t0 + 2400ms));
    CHECK(!policy.observe(a, t0 + 4399ms));
    CHECK(policy.observe(a, t0 + 4400ms) && policy.attempts() == 2);

    // Wire channel & authentication tag contract for `BrokerOp::CancelUacPrompt`:
    constexpr uint16_t cancel_op = static_cast<uint16_t>(BrokerOp::CancelUacPrompt);
    CHECK(is_op_allowed_on_channel(cancel_op, BrokerPipeChannel::InputOnly));
    CHECK(is_op_allowed_on_channel(cancel_op, BrokerPipeChannel::Any));
    CHECK(!is_op_allowed_on_channel(cancel_op, BrokerPipeChannel::VramOnly));
    std::size_t payload_bytes = 99U;
    CHECK(wire_payload_byte_size(cancel_op, 0U, payload_bytes) && payload_bytes == 0U);
    CHECK(!wire_payload_byte_size(cancel_op, 1U, payload_bytes));

    const auto inspect = static_cast<uint16_t>(BrokerOp::InspectUacPrompt);
    CHECK(!is_op_allowed_on_channel(inspect, BrokerPipeChannel::VramOnly));
    CHECK(wire_payload_byte_size(inspect, 0U, payload_bytes) && payload_bytes == 0U);
    CHECK(!wire_payload_byte_size(inspect, 1U, payload_bytes));
    BrokerRequestPacket cancel_a {}, cancel_b {}, ping_a {};
    cancel_a.op = cancel_b.op = cancel_op;
    ping_a.op = static_cast<uint16_t>(BrokerOp::PingStatus);
    cancel_a.output_index = kBrokerReqFlagAllowWinlogonDesktop;
    cancel_b.output_index = 0U;
    ping_a.output_index = kBrokerReqFlagAllowWinlogonDesktop;
    CHECK(compute_request_auth_tag(cancel_a, 1U, 0x99ULL) != compute_request_auth_tag(ping_a, 1U, 0x99ULL));
    CHECK(compute_request_auth_tag(cancel_a, 1U, 0x99ULL) != compute_request_auth_tag(cancel_b, 1U, 0x99ULL));
    CHECK(compute_request_auth_tag(cancel_a, 1U, 0x99ULL) != compute_request_auth_tag(cancel_a, 1U, 0x98ULL));
  }

  return 0;
}
