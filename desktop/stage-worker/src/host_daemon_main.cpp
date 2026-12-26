/**
 * @file desktop/stage-worker/src/host_daemon_main.cpp
 * @brief `vv-host-daemon` (`L4` Host Service Sidecar entrypoint & media/sidechannel worker loop).
 */
#include <algorithm>
#include <atomic>
#include <chrono>
#include <csignal>
#include <cstdint>
#include <iostream>
#include <memory>
#include <optional>
#include <string>
#include <string_view>
#include <thread>
#include <vector>

#include "host_audio_streamer.h"
#include "host_daemon_backend.h"
#include "host_desktop_events.h"
#include "host_linux_update.h"
#include "host_update_handoff.h"
#include "host_experiment_switch.h"
#include "host_clipboard.h"
#include "host_cursor.h"
#include "win32_file_transfer_toast.h"
#include "frame_pacer.h"
#include "desktop_cadence.h"
#include "desktop_patch.h"
#include "video_engine_meter.h"

#if defined(__APPLE__)
#include <sys/stat.h>
void run_mac_host_events(const std::atomic<bool> &stop);
#endif

#if defined(_WIN32)
  #ifndef NOMINMAX
    #define NOMINMAX
  #endif
  #include <windows.h>
  #include <winsvc.h>
  #include <userenv.h>
  #include <wtsapi32.h>
#endif

namespace {

  std::atomic<bool> g_daemon_stop {false};
#if defined(__linux__)
  vibe::host_daemon::InstalledHost installed_host;
  bool restart_installed_host = false;
#endif

  void on_term_signal(int /*sig*/) noexcept {
    g_daemon_stop.store(true, std::memory_order_release);
  }

#if defined(_WIN32)
  std::atomic<bool> g_refresh_display {false};
  SERVICE_STATUS_HANDLE g_svc_status_handle = nullptr;
  HANDLE g_svc_stop_event = nullptr;

  void report_win_service_status(DWORD current_state, DWORD win32_exit_code, DWORD wait_hint_ms) noexcept {
    if (g_svc_status_handle == nullptr) return;
    static DWORD check_point = 1;
    SERVICE_STATUS st {};
    st.dwServiceType = SERVICE_WIN32_OWN_PROCESS;
    st.dwCurrentState = current_state;
    st.dwControlsAccepted = current_state == SERVICE_RUNNING
      ? (SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN | SERVICE_ACCEPT_SESSIONCHANGE) : 0;
    st.dwWin32ExitCode = win32_exit_code;
    st.dwWaitHint = wait_hint_ms;
    st.dwCheckPoint = (current_state == SERVICE_RUNNING || current_state == SERVICE_STOPPED) ? 0 : check_point++;
    SetServiceStatus(g_svc_status_handle, &st);
  }

  DWORD WINAPI win_service_ctrl_handler(DWORD ctrl, DWORD ev_type, LPVOID ev_data, LPVOID /*ctx*/) {
    if (ctrl == SERVICE_CONTROL_SESSIONCHANGE && ev_type == WTS_SESSION_LOGOFF && ev_data) {
      const auto sid = static_cast<WTSSESSION_NOTIFICATION *>(ev_data)->dwSessionId;
      if (sid && sid != 0xFFFFFFFFU) (void) vibe::host_daemon::win_session::signal_session_stop_event(sid);
      return NO_ERROR;
    }
    if (ctrl == SERVICE_CONTROL_STOP || ctrl == SERVICE_CONTROL_SHUTDOWN) {
      report_win_service_status(SERVICE_STOP_PENDING, NO_ERROR, 3000);
      g_daemon_stop.store(true, std::memory_order_release);
      if (g_svc_stop_event != nullptr) SetEvent(g_svc_stop_event);
      return NO_ERROR;
    }
    return NO_ERROR;
  }

  HANDLE spawn_session_agent_in_console(DWORD session_id) noexcept {
    HANDLE user_tok = nullptr;
    if (!WTSQueryUserToken(session_id, &user_tok) || user_tok == nullptr) {
      return nullptr;
    }
    HANDLE primary_tok = nullptr;
    if (!DuplicateTokenEx(user_tok, MAXIMUM_ALLOWED, nullptr, SecurityIdentification, TokenPrimary, &primary_tok)) {
      CloseHandle(user_tok);
      return nullptr;
    }
    CloseHandle(user_tok);

    wchar_t exe_path[MAX_PATH] = {};
    if (GetModuleFileNameW(nullptr, exe_path, MAX_PATH) == 0) {
      CloseHandle(primary_tok);
      return nullptr;
    }
    std::wstring cmd_line = L"\"";
    cmd_line += exe_path;
    cmd_line += L"\"";

    LPVOID env_block = nullptr;
    (void) CreateEnvironmentBlock(&env_block, primary_tok, FALSE);

    STARTUPINFOW si {};
    si.cb = sizeof(si);
    si.lpDesktop = const_cast<LPWSTR>(L"winsta0\\default");
    PROCESS_INFORMATION pi {};
    DWORD flags = CREATE_NO_WINDOW | (env_block != nullptr ? CREATE_UNICODE_ENVIRONMENT : 0);
    const BOOL ok = CreateProcessAsUserW(
      primary_tok, exe_path, cmd_line.data(), nullptr, nullptr, FALSE,
      flags, env_block, nullptr, &si, &pi
    );
    if (env_block != nullptr) DestroyEnvironmentBlock(env_block);
    CloseHandle(primary_tok);
    if (!ok) return nullptr;
    CloseHandle(pi.hThread);
    return pi.hProcess;
  }

  VOID WINAPI win_service_main(DWORD /*argc*/, LPWSTR * /*argv*/) {
    g_svc_status_handle = RegisterServiceCtrlHandlerExW(L"VVRemoteHostService", &win_service_ctrl_handler, nullptr);
    if (g_svc_status_handle == nullptr) return;
    report_win_service_status(SERVICE_START_PENDING, NO_ERROR, 3000);
    g_svc_stop_event = CreateEventW(nullptr, TRUE, FALSE, nullptr);
    report_win_service_status(SERVICE_RUNNING, NO_ERROR, 0);

    HANDLE child_proc = nullptr;
    DWORD child_session = 0xFFFFFFFFU;
    DWORD last_active_sid = 0xFFFFFFFFU;
    auto stop_session_child = [&](HANDLE &proc, DWORD sid) noexcept {
      if (sid != 0xFFFFFFFFU && sid != 0U) {
        (void) vibe::host_daemon::win_session::signal_session_stop_event(sid);
      }
      if (proc != nullptr) {
        if (WaitForSingleObject(proc, 2500) == WAIT_TIMEOUT) {
          TerminateProcess(proc, 0);
        }
        CloseHandle(proc);
        proc = nullptr;
      }
    };
    while (!g_daemon_stop.load(std::memory_order_acquire)) {
      if (child_proc != nullptr && WaitForSingleObject(child_proc, 0) != WAIT_TIMEOUT) {
        CloseHandle(child_proc);
        child_proc = nullptr;
        child_session = 0xFFFFFFFFU;
      }
      const DWORD active_sid = vibe::host_daemon::win_session::resolve_active_interactive_session_id();
      if (vibe::host_daemon::win_session::session_has_logged_in_user(active_sid)) {
        if (last_active_sid != 0xFFFFFFFFU && last_active_sid != active_sid) {
          stop_session_child(child_proc, child_proc != nullptr ? child_session : last_active_sid);
          child_session = 0xFFFFFFFFU;
        }
        last_active_sid = active_sid;
        if (child_proc == nullptr) {
          const std::string pipe_name = "\\\\.\\pipe\\vibepollo_local_ctrl_s" + std::to_string(active_sid);
          if (!WaitNamedPipeA(pipe_name.c_str(), 20)) {
            child_proc = spawn_session_agent_in_console(active_sid);
            if (child_proc != nullptr) child_session = active_sid;
          }
        }
      }
      if (g_svc_stop_event != nullptr && WaitForSingleObject(g_svc_stop_event, 1500) == WAIT_OBJECT_0) {
        break;
      }
    }
    stop_session_child(child_proc, child_session != 0xFFFFFFFFU ? child_session : last_active_sid);
    if (g_svc_stop_event != nullptr) {
      CloseHandle(g_svc_stop_event);
      g_svc_stop_event = nullptr;
    }
    report_win_service_status(SERVICE_STOPPED, NO_ERROR, 0);
  }
#endif

  struct DesktopStream {
    vibe::host_daemon::DisplayMode display_mode = vibe::host_daemon::DisplayMode::Mirror;
    bool stretch = false;
    vibe::host_daemon::HostScreenCapturer capturer;
    vibe::host_daemon::HostVideoEncoder encoder;
    vibe::host_daemon::CapturedDesktopFrame captured {};
    vibe::host_daemon::EncodedAccessUnit encoded {};
    vibe::video::FrameBudget budget;
    vibe::video::FramePacer pacer;
    uint32_t features = 0;
    uint32_t codec = 0;
    uint64_t reduced_full_damage = 0;
    uint64_t same_frame_skipped = 0, copy_bytes_saved = 0, multi_updates = 0, move_updates = 0;
    uint32_t frame_id = 1U;
    bool need_anchor = true;
    std::chrono::steady_clock::time_point last_idr {};
    uint32_t last_idr_frame = 0;
    uint64_t idrs = 0, video_frames = 0;
    bool gpu = true;
    uint32_t encode_failures = 0;
    vibe::video::DesktopCadence cadence;
    vibe::host_daemon::DesktopPatch patch;
    uint64_t patch_count = 0, refinements = 0, confirmed_patches = 0;
    std::chrono::steady_clock::time_point detail_pending_until {};
    bool waiting_patch = false, scroll_path = false;
    uint64_t patch_bytes = 0;
    vibe::video::VideoEngineMeter engine;
    bool meter_bound = false;
    bool idle = false;
    std::chrono::steady_clock::time_point last_report {};
    std::chrono::steady_clock::time_point next_scale_check {};
    bool force_virtual = false;
    bool display_bound = false;

    vibe::video::BudgetMetrics metrics() const {
      auto m = budget.metrics();
      m.active_fps = budget.next_rate(need_anchor);
      m.multi_updates = multi_updates;
      m.move_updates = move_updates;
      m.refinements = refinements;
      m.confirmed_patches = confirmed_patches;
      m.same_frame_skipped = same_frame_skipped;
      m.reduced_full_damage = reduced_full_damage;
      m.copy_bytes_saved = copy_bytes_saved;
      m.video_codec = codec;
      m.video_frames = video_frames;
      m.coded_width = encoder.configured_width();
      m.coded_height = encoder.configured_height();
      m.coalesced = cadence.coalesced();
      m.idrs = idrs;
      m.patch_count = patch_count;
      m.patch_bytes = patch_bytes;
      m.engine_cost_us = cadence.cost_us();
      m.video_fps_x100 = cadence.video_fps_x100();
      m.patch_fps_x100 = cadence.patch_fps_x100();
      if (const auto busy = cadence.busy_permille()) m.engine_busy_permille = static_cast<int>(*busy);
      m.idle = cadence.idle();
      m.motion = cadence.motion();
      return m;
    }
  };

  void run_media_loop(vibe::host_daemon::LiveHostDaemonBackend &backend) {
    using Clock = std::chrono::steady_clock;
    // Outlives transient reconnects so network drops and persistent Privacy Screen
    // retain the active virtual display without unplug/replug monitor storms.
    vibe::host_daemon::HostSessionDisplay persistent_display;
    std::optional<DesktopStream> stream;
    auto &coord = vibe::coordinator::VspHostCoordinator::instance();
    uint64_t streaming_session = 0, last_server = 0;
    while (!g_daemon_stop.load(std::memory_order_acquire)) {
#if defined(_WIN32)
      if (g_refresh_display.load(std::memory_order_acquire) &&
          g_refresh_display.exchange(false, std::memory_order_acq_rel)) {
        persistent_display.revalidate_after_resume();
        if (stream) {
          // The monitor name can survive a lost D3D device. Reopen both sides
          // of the texture pipeline without recycling frame IDs or the session.
          stream->display_bound = false;
          vibe::host_daemon::HostVideoEncoder fresh;
          stream->encoder.swap(fresh);
        }
      }
#endif
      const auto runtime = coord.current_runtime();
      const uint64_t srv = runtime ? runtime->raw_server_handle() : 0U;
      const uint64_t session = srv && backend.is_session_network_owner() && coord.is_client_connected()
        ? vibe_server_active_media_session_id(srv) : 0U;
      if (!session) {
        if (stream) {
          stream.reset();
          backend.record_live_frame_metrics(0, 0, "standby", "standby", {}, false);
        }
        if (backend.is_session_network_owner() && coord.should_retain_session_display()) {
          if (coord.is_privacy_screen_locked() && !persistent_display.is_exclusive()) {
            std::array<uint8_t, 16> guid_bytes {};
            const std::array<uint8_t, 16> *guid_ptr = nullptr;
            if (const auto cg = coord.active_or_held_display_guid(); cg.has_value()) {
              std::memcpy(guid_bytes.data(), &(*cg), sizeof(guid_bytes));
              guid_ptr = &guid_bytes;
            }
            (void) persistent_display.configure(
              vibe::host_daemon::DisplayMode::Exclusive,
              backend.target_width(),
              backend.target_height(),
              backend.target_fps(),
              false,
              [&coord] {
                return !g_daemon_stop.load(std::memory_order_acquire) && coord.is_privacy_screen_locked();
              },
              true,
              guid_ptr
            );
          }
          persistent_display.keep_alive();
        } else {
          persistent_display.release();
        }
        streaming_session = 0;
        std::this_thread::sleep_for(std::chrono::milliseconds(35));
        continue;
      }
      if (streaming_session != session || last_server != srv) {
        // Cached textures, references and delayed packets belong to one launch.
        stream.emplace();
        backend.interaction.clear();
        const auto plan = vibe_server_performance_plan(srv, session);
        stream->features = uint32_t(plan & 255u);
        stream->codec = uint32_t((plan >> 8) & 255u);
        streaming_session = session;
        last_server = srv;
        coord.step_once(static_cast<uint64_t>(
          std::chrono::duration_cast<std::chrono::microseconds>(Clock::now().time_since_epoch()).count()));
      }
      auto &s = *stream;
      // Keep the control session and any existing display while the user chooses.
      // Never encode a sequence of rejected keyframes while authorization is pending.
      if (vibe_server_waiting_for_relay_consent(srv) == 1) {
        s.need_anchor = true;
        std::this_thread::sleep_for(std::chrono::milliseconds(25));
        continue;
      }
      {
        const int mode = vibe_server_display_mode(srv, session);
        // A detached handle also reports mirror mode. Do not tear down a
        // retained virtual display using settings from a superseded session.
        if (vibe_server_active_media_session_id(srv) != session) continue;
        s.force_virtual = (mode & VSP_DISPLAY_MODE_PRIVACY_SCREEN_BIT) != 0 || coord.is_privacy_screen_locked();
        s.display_mode = s.force_virtual
          ? vibe::host_daemon::DisplayMode::Exclusive
          : static_cast<vibe::host_daemon::DisplayMode>(mode & 0xff);
        if (!s.force_virtual && coord.privacy_curtain().is_local_hotkey_latched_off()) {
          s.display_mode = vibe::host_daemon::DisplayMode::Mirror;
        }
        s.stretch = (mode & VSP_DISPLAY_MODE_STRETCH_BIT) != 0;
      }
      if (auto reconf = coord.consume_pending_session_reconfigure()) {
        backend.apply_session_reconfigure(*reconf);
        s.need_anchor = true;
        if (s.budget.metrics().requested_fps != backend.target_fps()) s.budget.reset(backend.target_fps());
      }
      bool recheck_idle_source = false;
      if (auto dir = coord.consume_pending_encoder_directive()) {
        if (dir->update_bitrate && dir->new_bitrate_kbps >= 1500U) {
          s.encoder.update_bitrate_kbps(std::min(dir->new_bitrate_kbps, backend.target_bitrate_kbps()));
        }
        // Suppress duplicates only while the previous IDR is unconfirmed.
        // A gap after a received IDR would otherwise freeze up to 26 frames
        // at 144 Hz. This requests the next slot, never a late admission.
        const auto anchor_age = Clock::now() - s.last_idr;
        if (!s.need_anchor && dir->recovery_kind != vibe::abr::RecoveryDirectiveKind::None &&
            (anchor_age >= std::chrono::milliseconds(180) ||
             vibe_server_peer_received_anchor(srv, session, s.last_idr_frame))) {
          s.need_anchor = true;
          recheck_idle_source = s.idle && anchor_age >= std::chrono::seconds(1);
        }
      }

      const auto fps = backend.target_fps();
      const auto width = backend.target_width(), height = backend.target_height();
      std::array<uint8_t, 16> guid_bytes {};
      const std::array<uint8_t, 16> *guid_ptr = nullptr;
      if (const auto cg = coord.active_or_held_display_guid(); cg.has_value()) {
        std::memcpy(guid_bytes.data(), &(*cg), sizeof(guid_bytes));
        guid_ptr = &guid_bytes;
      }
      const bool display_changed = persistent_display.configure(
        s.display_mode, width, height, fps, s.stretch,
        [srv, session, privacy = s.force_virtual, &coord] {
          return !g_daemon_stop.load(std::memory_order_acquire) &&
                 (!privacy || vibe_server_is_privacy_screen_locked(srv) == 1) &&
                 (vibe_server_active_media_session_id(srv) == session || coord.is_privacy_screen_locked());
        },
        s.force_virtual,
        guid_ptr
      );
      if (!persistent_display.capture_ready() || (s.force_virtual && !persistent_display.is_exclusive())) {
        s.display_bound = false;
        std::this_thread::sleep_for(std::chrono::milliseconds(35));
        continue;
      }
      if (display_changed || !s.display_bound) {
        s.display_bound = true;
        s.captured = {};
        s.gpu = true;
        s.encode_failures = 0;
        s.meter_bound = false;
        s.engine = {};
        s.cadence = {};
        s.patch.invalidate();
        s.capturer.set_stream_output(persistent_display);
        backend.os_bridge().set_stream_viewport(persistent_display.viewport());
        s.need_anchor = true;
      }
      // DisplayConfig must be called by the session that owns this output,
      // outside the video deadline. No monitor work is done without a request.
      if (const auto now = Clock::now(); now >= s.next_scale_check) {
        s.next_scale_check = now + std::chrono::milliseconds(50);
        // Only spend time searching for motion on an eligible direct path.
        // The actual send still rechecks loss, address, session and budget.
        s.scroll_path = (s.features & vibe::video::experiment::move_rect) &&
                        vibe_server_desktop_patch_limit(srv, session) > 0;
        const auto applied = vibe_server_pump_display_scale(srv, session, &persistent_display,
          [](void *context, int32_t percent, uint32_t output, VibeDisplayScaleInfo *reply) -> int32_t {
            vibe::host_daemon::DisplayScaleSnapshot scale {};
            const bool ok = static_cast<vibe::host_daemon::HostSessionDisplay *>(context)
              ->display_scale(percent, output, scale);
            *reply = {scale.current, scale.original, scale.maximum, scale.virtual_display, scale.output};
            return ok ? 1 : 0;
          });
        if (applied > 0) s.need_anchor = true;
        vibe::host_daemon::VideoSwitch change {
          s.captured, s.features, s.codec, width, height, fps, backend.target_bitrate_kbps(),
          backend.prefer_hevc(), s.capturer.owns_input(s.captured), false, nullptr,
          s.encoder.bitrate_recommendation()};
        if (const auto plan = vibe_server_pump_experiments(
              srv, session, &change, vibe::host_daemon::VideoSwitch::prepare)) {
          if (change.refresh) {
            if (change.candidate) s.encoder.swap(*change.candidate);
            s.features = uint32_t(plan & 255);
            s.codec = uint32_t((plan >> 8) & 255);
            s.need_anchor = true;
            s.encode_failures = 0;
            s.patch.invalidate();
            s.waiting_patch = false;
            s.detail_pending_until = {};
            s.capturer.committed();
          }
        }
      }
      if (fps != s.budget.metrics().requested_fps) s.budget.reset(fps);
      // No presenting desktop needs a 144 Hz polling loop. Return to
      // full cadence on the very first changed snapshot.
      if (!s.idle && s.encoder.refresh_due()) s.need_anchor = true;
      if (s.need_anchor) {
        const bool hardware = s.gpu && s.encoder.uses_gpu_input() && !s.captured.system_desktop;
        s.budget.select_encoder(hardware ? s.codec : 0U, width, height,
          (s.features & vibe::video::experiment::fixed_center) != 0,
          (s.features & vibe::video::experiment::fused_color) != 0);
      }
      const auto fps_limit = s.budget.next_rate(s.need_anchor);
      const bool idle_wait = s.idle && !s.need_anchor && !backend.interaction.recent();
      s.pacer.wait_next(fps_limit, idle_wait, idle_wait ? s.capturer.frame_ready_event() : nullptr,
                        idle_wait ? backend.interaction.wake_event() : nullptr);
      if (vibe_server_active_media_session_id(srv) != session) continue;
      auto deadline = s.budget.begin(Clock::now(), s.need_anchor);
      auto capture = backend.capture_options(s.gpu, coord.can_inject_winlogon_secure_desktop(), s.features);
      capture.recheck_idle_source = recheck_idle_source;
      capture.composite_cursor = vibe_server_cursor_mode(srv, session) == 0;
      const bool interacting = !backend.os_bridge().is_input_paused() && backend.interaction.recent(deadline.start);
      const bool fast_pan = !backend.os_bridge().is_input_paused() && backend.interaction.rapid_pan(deadline.start);
      capture.find_scroll = !fast_pan && s.scroll_path && s.patch.base() && !s.need_anchor &&
                            (interacting || s.cadence.motion());
      capture.may_coalesce = !s.need_anchor && !interacting && !s.cadence.motion() &&
                             s.cadence.may_coalesce(deadline.start);
      if (!s.capturer.capture_stream_frame(0, s.captured, capture)) {
#if defined(__APPLE__)
        // Stop Sharing in macOS revokes the current session, including
        // remote input. Do not reopen ScreenCaptureKit behind that control.
        if (s.capturer.capture_stopped_by_user() && coord.current_runtime() == runtime &&
            vibe_server_active_media_session_id(srv) == session)
          (void) vibe_server_kick_active_client(srv);
#endif
        continue;
      }
      s.copy_bytes_saved += s.captured.avoided_copy_bytes;
      s.reduced_full_damage += s.captured.reduced_full_damage;
      if (s.captured.source_changed) {
        s.budget.source_changed(deadline);
#if defined(VIBE_HAS_X11)
        // XRandR can change root geometry during a stream without changing
        // the requested output. Align subsequent input and cursor updates.
        vibe::host_daemon::StreamViewport current {0,0,int(s.captured.width),int(s.captured.height)};
        current.fit(int(width),int(height),s.stretch);
        backend.os_bridge().set_stream_viewport(current);
#endif
        s.need_anchor = true;
        s.patch.invalidate();
        s.cadence = {};
        s.meter_bound = false;
        s.engine = {};
      }
      const auto kbps = backend.target_bitrate_kbps();
      const auto report = [&](bool sent) {
        s.last_report = deadline.start;
        backend.record_live_frame_metrics(s.captured.capture_dur_us, s.encoded.encode_dur_us,
          s.captured.backend_name, s.encoder.active_encoder_name(), s.metrics(), sent);
      };
      using Action = vibe::video::DesktopCadence::Action;
      const bool moving = !s.captured.system_desktop && (interacting || fast_pan || s.captured.moves.count>0);
      const auto action = s.cadence.select(deadline.start, s.captured.changed_permille, s.need_anchor, moving);
      if (s.captured.repeated_redraw && action == Action::Unchanged) ++s.same_frame_skipped;
      if (s.idle != s.cadence.idle()) {
        s.idle = s.cadence.idle();
        coord.notify_desktop_idle_state(s.idle);
      }
      s.encoded.encode_dur_us = 0;
      // An independent update always covers the union since the last
      // encoded base. It never advances the video decoder's reference chain.
      s.patch.observe(s.captured);
      if (s.captured.changed_permille || s.need_anchor) {
        s.detail_pending_until = {};
        s.waiting_patch = false;
      }
      if ((s.features & vibe::video::experiment::frame_reuse) && action == Action::Send &&
          !s.need_anchor && !s.cadence.motion() && deadline.admits(Clock::now()) &&
          s.capturer.same_as_submitted(s.captured)) {
        ++s.same_frame_skipped;
        s.capturer.committed();
        s.cadence.discard_duplicate();
        if (deadline.start - s.last_report >= std::chrono::milliseconds(250)) report(false);
        continue;
      }
      const bool settle = action == Action::Settle && !s.captured.system_desktop &&
        (s.features & vibe::video::experiment::detail_refine);
      if (settle && s.waiting_patch) {
        if (vibe_server_patch_presented(srv,session,s.patch.base())) {
          s.waiting_patch = false;
          ++s.confirmed_patches;
          s.cadence.confirm_detail();
          report(false);
          continue;
        }
        // One attempt only. Without an application receipt, retain the
        // predictive fallback even if QUIC acknowledged all stream bytes.
        if (deadline.start < s.detail_pending_until) continue;
      }
      const bool detail = settle && !s.waiting_patch;
      // During a fast finger pan, avoid repeated GPU readback / patch upload
      // followed by a full encode, and keep one presentation path per frame.
      const bool update = !fast_pan && !s.captured.system_desktop && action != Action::Refresh &&
                          s.captured.changed_permille && s.patch.eligible(s.features);
      if ((update || detail) && vibe_server_desktop_patch_limit(srv, session) &&
          deadline.admits(Clock::now()) &&
          (detail ? s.patch.prepare_detail(s.captured, persistent_display.viewport(), s.features)
                  : s.patch.prepare(s.captured, persistent_display.viewport(), s.features)) &&
          s.capturer.can_publish(s.captured, false)) {
        const auto now = Clock::now();
        const auto remaining = std::chrono::duration_cast<std::chrono::microseconds>(deadline.expires() - now);
        // Reserve time for crossing the ABI. Rust also checks the deadline
        // before queuing and while writing the bounded QUIC stream.
        if (remaining.count() > 100) {
          const auto admitted = vibe_server_try_desktop_patch(srv, session, s.patch.base(),
            s.patch.geometry().data(), s.patch.bgra().data(), s.patch.bgra().size(),
            static_cast<uint32_t>(remaining.count()-100));
          if (admitted) {
            ++s.patch_count;
            s.patch_bytes += admitted;
            s.budget.observe(deadline,Clock::now());
            s.waiting_patch = true;
            if (detail) {
              ++s.refinements;
              s.detail_pending_until = now + std::chrono::milliseconds(100);
            }
            if (s.patch.moved()) {
              ++s.move_updates;
            }
            if (s.patch.multiple()) {
              ++s.multi_updates;
            }
            s.cadence.submitted(false, true);
            s.capturer.committed();
            if (now - s.last_report >= std::chrono::milliseconds(250)) report(false);
            continue;
          }
        }
      }
      if (action == Action::Unchanged || action == Action::Coalesce) {
        if (action == Action::Unchanged) s.budget.skip_idle();
        if (action == Action::Unchanged && s.idle && s.scroll_path && !moving)
          s.capturer.prepare_idle_scroll();
        if (deadline.start - s.last_report >= std::chrono::milliseconds(500)) report(false);
        continue;
      }
      if (action == Action::Refresh) s.need_anchor = true;
      // Keep the newest pending capture. No reference was encoded and no
      // frame number is consumed when the reliable writer is backlogged.
      if (!s.need_anchor && action == Action::Send && vibe_server_prediction_backed_up(srv, session)) {
        if (deadline.start - s.last_report >= std::chrono::milliseconds(250)) report(false);
        continue;
      }
#if defined(_WIN32)
      if (!s.meter_bound && s.captured.gpu_bgra) {
        s.meter_bound = true;
        s.engine.bind(s.captured.gpu_bgra);
      }
#endif
      s.captured.stretch_to_fit = s.stretch;
      if (!s.encoder.configure(width,height,fps,kbps,backend.prefer_hevc(),&s.captured,s.codec)) {
        s.gpu = false;
        s.need_anchor = true;
        std::this_thread::sleep_for(std::chrono::milliseconds(50));
        continue;
      }
      const auto before_encode = Clock::now();
      // Initializing a codec or changing displays can take a whole slot.
      // Keep the IDR request armed and retry in a fresh, paced slot. Even a
      // recovery image must not bypass the admission limit.
      if (!deadline.admits(before_encode)) {
        s.budget.observe(deadline, before_encode);
        // No video input has been submitted. A pending IDR stays armed,
        // but a slow acquisition alone cannot damage an existing reference.
        report(false);
        continue;
      }
      if (action == Action::Send && s.cadence.motion() && s.encoder.uses_gpu_input() &&
          s.budget.defer_delta(deadline, before_encode)) continue;
      if (s.need_anchor) s.encoder.request_idr();
      const auto work_before = s.engine.read_us();
      const bool got_unit = s.encoder.encode_bgra_frame(s.captured,s.encoded);
      const auto work_after = s.engine.read_us();
      std::optional<uint64_t> engine_us;
      if (work_before && work_after && *work_after >= *work_before) engine_us = *work_after - *work_before;
      s.cadence.encoded(deadline.start, engine_us, s.encoded.encode_dur_us);
      if (!got_unit) {
        if (++s.encode_failures >= 3 && s.encoder.uses_gpu_input()) s.gpu = false;
        s.need_anchor = true;
        continue;
      }
      s.encode_failures = 0;
      if (vibe_server_active_media_session_id(srv) != session || coord.current_runtime() != runtime) continue;
      if (!s.capturer.can_publish(s.captured, coord.can_inject_winlogon_secure_desktop())) {
        s.need_anchor = true;
        s.patch.invalidate();
        continue;
      }
      if (s.need_anchor && !s.encoded.is_keyframe) continue;
      vibe::telemetry::HostFrameStageTimings timings {};
      timings.sampled = true;
      timings.capture_dur_us = s.captured.capture_dur_us;
      timings.encode_queue_us = deadline.elapsed_us(before_encode) -
        std::min(deadline.elapsed_us(before_encode), timings.capture_dur_us);
      timings.encode_dur_us = s.encoded.encode_dur_us;

      // The last operation before transport admission is the deadline check.
      // Dropping an encoded reference invalidates subsequent deltas.
      const auto finished = Clock::now();
      bool sent = false;
      if (deadline.admits(finished)) {
        const int result = coord.on_encoded_video_access_unit(
          0U, s.frame_id, s.encoded.is_keyframe, false, s.encoded.annex_b_bytes.data(),
          s.encoded.annex_b_bytes.size(), &timings);
        // Zero means no bytes were queued. A negative failure can occur
        // after a partial datagram train; never reuse that sequence number.
        if (result != 0) ++s.frame_id;
        sent = result > 0;
      }
      s.budget.observe_video(deadline, before_encode, finished, s.encoded.is_keyframe, sent, s.cadence.motion());
      s.need_anchor = !sent;
      if (sent) {
        ++s.video_frames;
        if (s.encoded.is_keyframe) {
          s.last_idr = finished;
          s.last_idr_frame = s.frame_id - 1;
          ++s.idrs;
        }
        // Even an IDR can benefit from a final, cheap predictive refinement.
        s.cadence.submitted(action == Action::Settle);
        s.patch.commit_base(s.frame_id - 1);
        s.waiting_patch = false;
        s.capturer.committed();
      } else {
        s.patch.invalidate();
      }
      report(sent);
    }
  }

  // File writes and client persistence can block. Run them
  // on the otherwise idle daemon main thread, never in the capture budget.
  void run_sidechannels(vibe::host_daemon::LiveHostDaemonBackend &backend) {
    std::vector<uint8_t> file_chunk_buf(256U * 1024U);
    uint64_t streaming_session = 0;
    vibe::host_daemon::HostClipboard clipboard;
    vibe::host_daemon::HostCursor cursor;
    vibe::host_daemon::Win32FileTransferToast file_toast(!backend.is_self_test());
    std::string bound_transfer_dir;
    uint64_t bound_transfer_srv = 0;
    auto &coord = vibe::coordinator::VspHostCoordinator::instance();
    vibe::host_daemon::HostAudioStreamer audio_streamer(
      backend.config_dir(),
      [&coord](uint16_t ch_mask, uint16_t rms_q15, uint32_t dur_us, const uint8_t *opus, std::size_t len) {
        (void) coord.on_encoded_audio_packet(ch_mask, rms_q15, dur_us, opus, len);
      }
    );
    auto last_client_sync = std::chrono::steady_clock::now();
    auto last_session_check = std::chrono::steady_clock::now();
    while (!g_daemon_stop.load(std::memory_order_acquire)) {
      const auto now = std::chrono::steady_clock::now();
      if (now - last_session_check >= std::chrono::milliseconds(400)) {
        backend.reconcile_active_session_ownership();
        last_session_check = now;
      }
      if (now - last_client_sync >= std::chrono::seconds(1)) {
#if defined(__linux__)
        if (!backend.is_self_test() && installed_host.replaced()) {
          restart_installed_host = true;
          (void)backend.prepare_update();
          std::this_thread::sleep_for(std::chrono::milliseconds(450));
          g_daemon_stop.store(true, std::memory_order_release);
          break;
        }
#endif
        backend.sync_authorized_clients_periodic();
        last_client_sync = now;
      }
      const auto runtime = coord.current_runtime();
      const uint64_t srv = runtime ? runtime->raw_server_handle() : 0U;
      const uint64_t session = srv && backend.is_session_network_owner() && coord.is_client_connected()
        ? vibe_server_active_media_session_id(srv) : 0U;
      audio_streamer.set_target(vibe::host_daemon::resolve_host_audio_routing_target(
        backend.is_session_network_owner(),
        backend.stream_audio_enabled(),
        session,
        coord.is_privacy_screen_locked(),
        coord.should_retain_session_display(),
        session ? vibe_server_audio_output_mode(srv, session) : 0,
        srv ? vibe_server_retained_audio_output_mode(srv) : 1
      ), session);
      clipboard.attach(srv);
      if (srv != 0U) {
        const std::string cur_dl_dir = backend.os_bridge().download_directory();
        if (srv != bound_transfer_srv || cur_dl_dir != bound_transfer_dir) {
          (void) vibe_server_set_file_transfer_dir(srv, cur_dl_dir.c_str());
          bound_transfer_srv = srv;
          bound_transfer_dir = cur_dl_dir;
        }
        for (int chunk_iter = 0; chunk_iter < 16; ++chunk_iter) {
          uint64_t tid = 0;
          uint32_t act = 0;
          char *fname_ptr = nullptr;
          uint64_t total_b = 0;
          uint64_t offset_b = 0;
          const std::ptrdiff_t n = vibe_server_pop_file_chunk(
            srv, &tid, &act, &fname_ptr, &total_b, &offset_b,
            file_chunk_buf.data(), file_chunk_buf.size()
          );
          if (n < 0) {
            if (fname_ptr != nullptr) vibe_free_string(fname_ptr);
            break;
          }
          std::string fname = fname_ptr != nullptr ? std::string(fname_ptr) : std::string("transfer.bin");
          if (fname_ptr != nullptr) vibe_free_string(fname_ptr);
          if (backend.os_bridge().ingest_file_chunk(
                tid, act, fname, total_b, offset_b, file_chunk_buf.data(), static_cast<std::size_t>(n))) {
            const uint64_t done_b = offset_b + static_cast<uint64_t>(n);
            const bool done = (total_b == 0U || done_b >= total_b);
            if (backend.is_session_network_owner()) {
              const auto as_u8 = [](std::string_view s) {
                return std::filesystem::path(
                  std::u8string_view(reinterpret_cast<const char8_t *>(s.data()), s.size())
                );
              };
              const auto u8_saved = (as_u8(cur_dl_dir) / as_u8(fname).filename()).u8string();
              const std::string saved(reinterpret_cast<const char *>(u8_saved.data()), u8_saved.size());
              file_toast.publish(vibe::host_daemon::FileToastSnapshot {
                .transfer_id = tid,
                .kind = done ? 2U : 1U,
                .is_folder = false,
                .title = fname,
                .saved_path = saved,
                .folder_path = saved,
                .done_bytes = done_b,
                .total_bytes = total_b,
                .done_files = done ? 1U : 0U,
                .total_files = 1U,
              });
            }
          }
        }
        if (backend.is_session_network_owner()) {
          for (int notice_iter = 0; notice_iter < 16; ++notice_iter) {
            char *notice_js = vibe_server_pop_file_notice_json(srv);
            if (notice_js == nullptr) break;
            std::string payload(notice_js);
            vibe_free_string(notice_js);
            file_toast.notify_from_json(payload);
          }
        }
      }
      if (session != streaming_session) backend.os_bridge().bind_gamepad_session(session);
      cursor.attach(srv, session && vibe_server_cursor_mode(srv, session) == 1 ? session : 0,
                    backend.os_bridge().stream_viewport(), backend.os_bridge().take_pointer_update());
      if (!session) {
        if (streaming_session != 0) {
          backend.os_bridge().clear_held_inputs();
        }
        streaming_session = 0;
        std::this_thread::sleep_for(std::chrono::milliseconds(50));
        continue;
      }
      if (streaming_session != session) {
        backend.os_bridge().clear_held_inputs();
        streaming_session = session;
        backend.sync_authorized_clients_periodic();
      }
      backend.os_bridge().tick_held_inputs();
      std::this_thread::sleep_for(std::chrono::milliseconds(8));
    }
    audio_streamer.stop_and_restore();
  }

}  // namespace

int main(int argc, char **argv) {
#if defined(__APPLE__)
  ::umask(0077);
#endif
#if defined(VIBE_HAS_X11)
  extern void initialize_host_x11();
  initialize_host_x11();
#endif
#if defined(_WIN32)
  SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
#endif
  std::signal(SIGINT, &on_term_signal);
  std::signal(SIGTERM, &on_term_signal);

  bool self_test = false;
  bool allow_any_peer = false;
  bool run_as_service = false;
  std::string custom_ipc_endpoint;

  for (int i = 1; i < argc; ++i) {
    const std::string_view arg(argv[i]);
    if (arg == "--version") {
      std::cout << "vv-host-daemon " VV_PRODUCT_VERSION "\n";
      return 0;
    }
    if (arg == "--service") {
      run_as_service = true;
    } else if (arg == "--self-test") {
      self_test = true;
      allow_any_peer = true;
    } else if (arg == "--allow-any-local-peer") {
      allow_any_peer = true;
    } else if (arg == "--ipc-endpoint" && i + 1 < argc) {
      custom_ipc_endpoint = argv[++i];
    }
  }

#if defined(_WIN32)
  if (run_as_service) {
    wchar_t svc_name[] = L"VVRemoteHostService";
    SERVICE_TABLE_ENTRYW table[] = {
      {svc_name, &win_service_main},
      {nullptr, nullptr},
    };
    if (StartServiceCtrlDispatcherW(table)) {
      return 0;
    }
  }
#else
  (void) run_as_service;
#endif

  auto backend = std::make_shared<vibe::host_daemon::LiveHostDaemonBackend>(self_test);
  backend->set_shutdown_callback([]() noexcept {
    g_daemon_stop.store(true, std::memory_order_release);
  });
#if defined(_WIN32)
  HANDLE session_stop_ev = self_test
    ? nullptr
    : vibe::host_daemon::win_session::create_session_stop_event(
        vibe::host_daemon::win_session::current_session_id()
      );
  std::thread stop_watcher;
  HANDLE update_ev = nullptr;
  if (session_stop_ev != nullptr) {
    update_ev = vibe::host_daemon::win_session::create_session_update_event(
        vibe::host_daemon::win_session::current_session_id());
    stop_watcher = std::thread([session_stop_ev, update_ev, backend]() noexcept {
      vibe::host_daemon::win_session::DesktopEvents desktop(g_daemon_stop, g_refresh_display);
      const HANDLE events[] {session_stop_ev, update_ev};
      const DWORD count = update_ev ? 2 : 1;
      while (!g_daemon_stop.load(std::memory_order_acquire)) {
        const auto rc = MsgWaitForMultipleObjectsEx(count, events, 250, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        if (rc == WAIT_OBJECT_0 + count) {
          desktop.dispatch();
        } else if (update_ev && rc == WAIT_OBJECT_0 + 1) {
          (void)backend->prepare_update();
        } else if (rc == WAIT_OBJECT_0) {
          g_daemon_stop.store(true, std::memory_order_release);
          break;
        }
      }
    });
  }
#endif

  vibe::local_ipc::LocalIpcServerOptions ipc_opts {};
  if (!custom_ipc_endpoint.empty()) {
    ipc_opts.endpoint_path = custom_ipc_endpoint;
  }
#if defined(_WIN32)
  else if (self_test) {
    // A running installation already owns the well-known pipe.
    ipc_opts.endpoint_path = R"(\\.\pipe\vvremote-host-test-)" + std::to_string(GetCurrentProcessId());
  }
#endif
  ipc_opts.verify_windows_peer_image_name = !allow_any_peer;
  ipc_opts.allow_same_executable_peer_for_tests = allow_any_peer;

  vibe::local_ipc::VspLocalIpcServer ipc_server(backend, ipc_opts);
  if (!ipc_server.start()) {
    backend->stop_all();
    return self_test ? 1 : 0;
  }

  if (self_test) {
    const auto status = ipc_server.dispatch_json_rpc({
      {"jsonrpc", "2.0"}, {"id", 1}, {"method", "host.get_status"}
    });
    const auto diag = ipc_server.dispatch_json_rpc({
      {"jsonrpc", "2.0"}, {"id", 2}, {"method", "host.get_diagnostics"}
    });
    const auto prev = ipc_server.dispatch_json_rpc({
      {"jsonrpc", "2.0"}, {"id", 3}, {"method", "host.capture_preview"}
    });
    const bool ok = status.contains("result") &&
                    diag.contains("result") &&
                    prev.contains("result") &&
                    prev["result"].value("ok", false);
    ipc_server.stop();
    backend->stop_all();
    if (!ok) {
      std::cerr << "[FAIL] vv-host-daemon --self-test failed\n";
      return 1;
    }
    std::cout << "[PASS] vv-host-daemon --self-test passed (encoder="
              << diag["result"].value("hw_encoder", "none") << ")\n";
    return 0;
  }

#if defined(_WIN32)
  if (backend->is_session_network_owner()) {
    auto &coordinator = vibe::coordinator::VspHostCoordinator::instance();
    if (auto runtime = coordinator.current_runtime()) {
      const auto mode = vv::update::take_protection();
      if (mode == vv::update::Mode::lock) {
        (void)vibe_server_restore_update_privacy(runtime->raw_server_handle());
      } else if (mode == vv::update::Mode::cover) {
        coordinator.privacy_curtain().hold_for_update();
      }
    }
  }
#endif
  std::thread media_worker([&backend]() {
    run_media_loop(*backend);
  });

#if defined(__APPLE__)
  std::thread channels([&] { run_sidechannels(*backend); });
  run_mac_host_events(g_daemon_stop);
  channels.join();
#else
  run_sidechannels(*backend);
#endif

  g_daemon_stop.store(true, std::memory_order_release);
#if defined(_WIN32)
  if (session_stop_ev != nullptr) {
    SetEvent(session_stop_ev);
  }
  if (stop_watcher.joinable()) {
    stop_watcher.join();
  }
  if (session_stop_ev != nullptr) {
    CloseHandle(session_stop_ev);
  }
  if (update_ev != nullptr) CloseHandle(update_ev);
#endif
  ipc_server.stop();
  if (media_worker.joinable()) {
    media_worker.join();
  }
  backend->stop_all();
#if defined(__linux__)
  if (restart_installed_host) return installed_host.restart(argv);
#endif
  return 0;
}
