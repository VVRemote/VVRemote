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
#include "host_display_owner.h"
#include "host_uplink_mic.h"
#include "host_daemon_backend.h"
#include "host_unix_actions.h"
#if !defined(_WIN32)
  #include "host_unix_recovery.h"
#endif
#include "host_desktop_events.h"
#include "host_win_service.h"
#include "host_linux_update.h"
#include "host_update_handoff.h"
#include "host_experiment_switch.h"
#include "host_clipboard.h"
#include "host_cursor.h"
#include "win32_file_transfer_toast.h"
#include "host_desktop_stream.h"

#if defined(__APPLE__)
#include <functional>
#include <sys/stat.h>
void run_mac_host_events(const std::atomic<bool> &stop, const std::function<void()> &on_session_deactivate);
#endif

#if defined(_WIN32)
  #ifndef NOMINMAX
    #define NOMINMAX
  #endif
  #include <windows.h>
  #include <winsvc.h>
  #include <userenv.h>
  #include <wtsapi32.h>
  #include "src/platform/windows/winlogon_broker_client.h"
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
#endif

  void run_media_loop(vibe::host_daemon::LiveHostDaemonBackend &backend) {
    using Clock = std::chrono::steady_clock;
#if !defined(_WIN32)
    // Acquire only after the IPC endpoint and session ownership are confirmed.
    std::optional<vibe::host_daemon::unix_display::Recovery> recovery;
    if (backend.is_session_network_owner() && !backend.is_self_test())
      (void)recovery.emplace(backend.config_dir()).start();
#endif
    // Outlives transient reconnects so network drops and persistent Privacy Screen
    // retain the active virtual display without unplug/replug monitor storms.
    auto &coord = vibe::coordinator::VspHostCoordinator::instance();
    vibe::host_daemon::HostDisplayOwner<vibe::host_daemon::HostSessionDisplay> displays(coord.vdd_lifecycle());
    auto &persistent_display = displays.output;
#if !defined(_WIN32)
    vibe::host_daemon::HostUnixActions actions {backend, displays};
#endif
    std::optional<vibe::host_daemon::DesktopStream> stream;
    uint64_t streaming_session = 0, last_server = 0;
    while (!g_daemon_stop.load(std::memory_order_acquire)) {
#if defined(_WIN32)
      if (g_refresh_display.load(std::memory_order_acquire) &&
          g_refresh_display.exchange(false, std::memory_order_acq_rel)) {
        if (vibe::host_daemon::win_session::is_current_session_wts_active()) {
          if (!coord.is_privacy_screen_locked()) {
            (void) platf::display_recovery::reconcile_console_session_display();
          }
          platf::winlogon_broker::WinlogonBrokerClient::instance().flush_pending_local_releases_if_possible(true);
        }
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
#if !defined(_WIN32)
      // Apply an authorized launch or resize before acknowledging it. This
      // runs on the display owner outside the capture/encode deadline.
      if (actions.pump(srv)) {
#if defined(VIBE_HAS_X11)
        backend.os_bridge().set_stream_viewport({});
#endif
        if (stream) stream->display_bound = false;
        std::this_thread::sleep_for(std::chrono::milliseconds(2));
        continue;
      }
      if (actions.pending) {
        actions.pending = false;
        coord.step_once(static_cast<uint64_t>(
          std::chrono::duration_cast<std::chrono::microseconds>(Clock::now().time_since_epoch()).count()));
      }
#endif
      const uint64_t session = srv && backend.is_session_network_owner() && coord.is_client_connected()
        ? vibe_server_active_media_session_id(srv) : 0U;
      if (!session) {
        if (stream) {
          stream.reset();
#if defined(VIBE_HAS_X11)
          backend.os_bridge().set_stream_viewport({});
#endif
          backend.media.stop();
        }
        if (backend.is_session_network_owner() && coord.should_retain_session_display()) {
          displays.sync();
          if (vibe::host_daemon::win_session::is_current_session_wts_active() &&
              coord.is_privacy_screen_locked() && !persistent_display.is_exclusive()) {
            (void) displays.configure(
              vibe::host_daemon::DisplayMode::Exclusive,
              backend.target_width(),
              backend.target_height(),
              backend.target_fps(),
              false,
              [&coord] {
                return !g_daemon_stop.load(std::memory_order_acquire) && coord.is_privacy_screen_locked();
              },
              true
            );
          }
          if (!persistent_display.keep_alive()) {
            coord.restore_default_display_from_host();
          }
        } else {
          displays.release();
#if !defined(_WIN32)
          // The controller may leave before the first capture is bound.
          persistent_display.release();
#endif
        }
        streaming_session = 0;
        std::this_thread::sleep_for(std::chrono::milliseconds(35));
        continue;
      }
      if (streaming_session != session || last_server != srv) {
        // Cached textures, references and delayed packets belong to one launch.
        stream.emplace();
#if defined(VIBE_HAS_X11)
        persistent_display.set_output_name(backend.output_name());
        backend.os_bridge().set_stream_viewport({});
#endif
        backend.interaction.clear();
        backend.clear_stream_hdr10();
        const auto plan = vibe_server_performance_plan(srv, session);
        // Chroma is fixed on launch, including across an in-session IDR restart.
        stream->encoder_settings = backend.stream_encoder_settings((plan & (1ULL << 57)) != 0);
        stream->features = uint32_t(plan & 255u);
        stream->codec = uint32_t((plan >> 8) & 255u);
        stream->select_render_gpu(persistent_display,backend);
        streaming_session = session;
        last_server = srv;
        coord.step_once(static_cast<uint64_t>(
          std::chrono::duration_cast<std::chrono::microseconds>(Clock::now().time_since_epoch()).count()));
        displays.sync();
      }
      auto &s = *stream;
      // Keep the control session and any existing display while the user chooses.
      // Never encode a sequence of rejected keyframes while authorization is pending.
      if (vibe_server_waiting_for_relay_consent(srv) == 1) {
        if (!persistent_display.keep_alive()) coord.restore_default_display_from_host();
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
        if (reconf->codec >= 1U && reconf->codec <= 3U) s.codec = reconf->codec;
        s.need_anchor = true;
        if (s.budget.metrics().requested_fps != backend.target_fps()) s.budget.reset(backend.target_fps());
      }
      bool recheck_idle_source = false;
      if (auto dir = coord.consume_pending_encoder_directive()) {
        if (dir->update_bitrate && dir->new_bitrate_kbps >= 1500U) {
          s.events.directive_kbps = std::min(dir->new_bitrate_kbps, backend.target_bitrate_kbps());
          s.encoder.update_bitrate_kbps(s.events.directive_kbps);
        }
        // Suppress duplicates only while the previous IDR is unconfirmed.
        // A gap after a received IDR would otherwise freeze up to 26 frames
        // at 144 Hz. This requests the next slot, never a late admission.
        const auto anchor_age = Clock::now() - s.last_idr;
        if (!s.need_anchor && dir->recovery_kind != vibe::abr::RecoveryDirectiveKind::None &&
            (anchor_age >= std::chrono::milliseconds(180) ||
             vibe_server_peer_received_anchor(srv, session, s.last_idr_frame))) {
          s.need_anchor = true;
          ++s.events.recovery_requests;
          recheck_idle_source = s.idle && anchor_age >= std::chrono::seconds(1);
        }
      }

      const auto fps = backend.target_fps();
      const auto width = backend.target_width(), height = backend.target_height();
      bool display_changed = false;
      if (!vibe::host_daemon::win_session::is_current_session_wts_active()) {
#if defined(_WIN32)
        if (vibe::host_daemon::needs_virtual_output(s.display_mode)) {
          // Do not let the broker substitute a physical desktop while this
          // session cannot validate its own target. Rebind after activation.
          if (s.display_bound) persistent_display.revalidate_after_resume();
          if (!persistent_display.keep_alive()) coord.restore_default_display_from_host();
          s.display_bound = false;
          std::this_thread::sleep_for(std::chrono::milliseconds(35));
          continue;
        }
#endif
        if (!s.force_virtual) {
          if (persistent_display.is_virtual() || persistent_display.is_exclusive() ||
              !coord.should_retain_session_display()) {
            displays.release();
          }
        } else if (!persistent_display.keep_alive()) {
          coord.restore_default_display_from_host();
        }
        if (s.force_virtual && !persistent_display.is_exclusive()) {
          s.display_bound = false;
          std::this_thread::sleep_for(std::chrono::milliseconds(35));
          continue;
        }
        if (!s.display_bound) {
          s.display_bound = true;
          s.need_anchor = true;
        }
      } else {
        display_changed = displays.configure(
          s.display_mode, width, height, fps, s.stretch,
          [srv, session, privacy = s.force_virtual] {
            return !g_daemon_stop.load(std::memory_order_acquire) &&
                   (!privacy || vibe_server_is_privacy_screen_locked(srv) == 1) &&
                   vibe_server_active_media_session_id(srv) == session;
          },
          s.force_virtual
        );
        if (!persistent_display.capture_ready() || (s.force_virtual && !persistent_display.is_exclusive())) {
#if defined(_WIN32)
          if (s.display_bound || s.captured.width) {
            s.captured = {};
            s.patch.invalidate();
            backend.os_bridge().set_stream_viewport({});
          }
          s.report_stall(backend.media, persistent_display);
          if (persistent_display.virtual_failed()) (void)vibe_server_fail_display(srv, session);
#endif
#if defined(VIBE_HAS_X11)
          if (s.display_bound || s.captured.width) {
            s.capturer.set_output_name({});
            s.captured = {};
            backend.os_bridge().set_stream_viewport({});
          }
#endif
          s.display_bound = false;
          std::this_thread::sleep_for(std::chrono::milliseconds(35));
          continue;
        }
        if (display_changed || !s.display_bound) {
          ++s.events.display_rebinds;
          s.display_bound = true;
          s.captured = {};
          s.gpu = true;
#if defined(_WIN32)
          s.upload.reset();
#endif
          s.encode_failures = 0;
          s.meter_bound = false;
          s.engine = {};
          s.cadence = {};
          s.patch.invalidate();
          s.capturer.set_stream_output(persistent_display);
#if defined(VIBE_HAS_X11)
          // Publish input coordinates only after capture validates this output.
          backend.os_bridge().set_stream_viewport({});
#else
          backend.os_bridge().set_stream_viewport(persistent_display.viewport());
#endif
          s.need_anchor = true;
        }
      }
      const auto hdr = backend.hdr_policy(s.codec);
      if (s.display_bound && vibe::host_daemon::win_session::is_current_session_wts_active()) {
        persistent_display.set_hdr_policy(hdr.request_display_hdr, hdr.force_display_sdr);
      }
      // DisplayConfig must be called by the session that owns this output,
      // outside the video deadline. No monitor work is done without a request.
      if (const auto now = Clock::now(); now >= s.next_scale_check) {
        s.next_scale_check = now + std::chrono::milliseconds(50);
        // Only spend time searching for motion on an eligible direct path.
        // The actual send still rechecks loss, address, session and budget.
        s.scroll_path = !hdr.stream_hdr10 && (s.features & vibe::video::experiment::move_rect) &&
                        vibe_server_desktop_patch_limit(srv, session) > 0;
        const auto applied = vibe_server_pump_display_scale(srv, session, &persistent_display,
          [](void *context, int32_t percent, uint32_t output, VibeDisplayScaleInfo *reply) -> int32_t {
            vibe::host_daemon::DisplayScaleSnapshot scale {};
            auto &display = *static_cast<vibe::host_daemon::HostSessionDisplay *>(context);
            const bool ok = display.display_scale(percent, output, scale);
            const auto &area = display.viewport();
            *reply = {scale.current, scale.original, scale.maximum, scale.virtual_display, scale.output,
                      uint32_t(std::max(0, area.width)), uint32_t(std::max(0, area.height))};
            return ok ? 1 : 0;
          });
        if (applied > 0) s.need_anchor = true;
        vibe::host_daemon::VideoSwitch change {
          s.captured, s.features, s.codec, width, height, fps, backend.target_bitrate_kbps(),
          s.codec == 0 && backend.prefer_hevc(), s.capturer.owns_input(s.captured), false, nullptr,
          s.encoder.bitrate_recommendation(), s.encoder_settings};
#if defined(_WIN32)
        change.upload = &s.upload;
#endif
        if (const auto plan = vibe_server_pump_experiments(
              srv, session, &change, vibe::host_daemon::VideoSwitch::prepare)) {
          if (change.refresh) {
            if (change.candidate) s.encoder.swap(*change.candidate);
            s.features = uint32_t(plan & 255);
            s.codec = uint32_t((plan >> 8) & 255);
            s.select_render_gpu(persistent_display,backend);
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
      // The D3D11 encoder surface is NV12. Read the original BGRA pixels for
      // both verified 444 encoders, even after a display rebind resets s.gpu.
      auto capture = backend.capture_options(s.gpu && !s.encoder_settings.avc444,
                                             coord.can_capture_system_desktop(), s.features);
      capture.hdr10 = hdr.stream_hdr10 && !s.encoder_settings.avc444;
      capture.recheck_idle_source = recheck_idle_source;
      capture.composite_cursor = vibe_server_cursor_mode(srv, session) == 0;
      const bool interacting = !backend.os_bridge().is_input_paused() && backend.interaction.recent(deadline.start);
      const bool fast_pan = !backend.os_bridge().is_input_paused() && backend.interaction.rapid_pan(deadline.start);
      capture.find_scroll = !fast_pan && s.scroll_path && s.patch.base() && !s.need_anchor &&
                            (interacting || s.cadence.motion());
      capture.may_coalesce = !s.need_anchor && !interacting && !s.cadence.motion() &&
                             s.cadence.may_coalesce(deadline.start);
      if (!s.capturer.capture_stream_frame(0, s.captured, capture)) {
        if (!s.captured.is_duplicate_idle) ++s.events.capture_failures;
        s.report_stall(backend.media, persistent_display);
#if defined(__APPLE__)
        // Stop Sharing in macOS revokes the current session, including
        // remote input. Do not reopen ScreenCaptureKit behind that control.
        if (s.capturer.capture_stopped_by_user() && coord.current_runtime() == runtime &&
            vibe_server_active_media_session_id(srv) == session)
          (void) vibe_server_kick_active_client(srv);
#elif defined(VIBE_HAS_X11)
        backend.os_bridge().set_stream_viewport({});
#endif
        continue;
      }
      s.copy_bytes_saved += s.captured.avoided_copy_bytes;
      s.reduced_full_damage += s.captured.reduced_full_damage;
      if (s.captured.source_changed) {
        ++s.events.source_changes;
        s.budget.source_changed(deadline);
#if defined(_WIN32)
        auto active_vp = s.captured.system_desktop
          ? s.capturer.active_capture_viewport()
          : persistent_display.viewport();
        active_vp.fit(int(width), int(height), s.stretch);
        backend.os_bridge().set_stream_viewport(active_vp);
#elif defined(VIBE_HAS_X11)
        // The same physical-pixel origin drives capture, input and both cursor modes.
        backend.os_bridge().set_stream_viewport(s.capturer.active_capture_viewport());
#endif
        s.need_anchor = true;
        s.patch.invalidate();
        s.cadence = {};
        s.meter_bound = false;
        s.engine = {};
      }
      const auto kbps = backend.target_bitrate_kbps();
      const auto report = [&](bool sent) { s.report(backend.media, persistent_display, sent); };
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
      const bool update = !fast_pan && !s.captured.system_desktop &&
                          (action == Action::Send || action == Action::Coalesce) &&
                          s.captured.changed_permille && s.patch.eligible(s.features);
      if (!hdr.stream_hdr10 && (update || detail) && vibe_server_desktop_patch_limit(srv, session) &&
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
            s.budget.observe_patch(deadline,Clock::now());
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
            s.cadence.submitted_patch();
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
      if (!s.need_anchor && vibe_server_prediction_backed_up(srv, session)) {
        if (deadline.start - s.last_report >= std::chrono::milliseconds(250)) report(false);
        continue;
      }
      const auto *input = s.encoder_input();
#if defined(_WIN32)
      if (!input && s.upload.unavailable()) (void)vibe_server_fail_display(srv, session);
#endif
      if (!input || !s.encoder.configure(width,height,fps,kbps,s.codec == 0 && backend.prefer_hevc(),
                                         input,s.codec,s.encoder_settings,hdr.stream_hdr10)) {
        ++s.events.encode_failures;
        s.report_stall(backend.media, persistent_display);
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
      const bool got_unit = s.encoder.encode_bgra_frame(*input,s.encoded);
      const auto work_after = s.engine.read_us();
      std::optional<uint64_t> engine_us;
      if (work_before && work_after && *work_after >= *work_before) engine_us = *work_after - *work_before;
      s.cadence.encoded(deadline.start, engine_us, s.encoded.encode_dur_us);
      if (!got_unit) {
        ++s.events.encode_failures;
        s.report_stall(backend.media, persistent_display);
        if (++s.encode_failures >= 3) {
          if (s.encoder.uses_gpu_input()) s.gpu = false;
          auto &avc444 = s.encoder_settings.avc444;
          if (avc444 && avc444->software && s.encoder.is_hardware_encoder()) avc444->nvenc = false;
        }
        s.need_anchor = true;
        continue;
      }
      s.encode_failures = 0;
      if (vibe_server_active_media_session_id(srv) != session || coord.current_runtime() != runtime) continue;
      if (!s.capturer.can_publish(s.captured, coord.can_capture_system_desktop())) {
#if defined(VIBE_HAS_X11)
        backend.os_bridge().set_stream_viewport({});
#endif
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
        if (!sent) ++s.events.send_failures;
      } else ++s.events.late_frames;
      s.budget.observe_video(deadline, before_encode, finished, s.encoded.is_keyframe, sent, s.cadence.motion());
      s.need_anchor = !sent;
      if (sent) {
        displays.submitted();
        ++s.video_frames;
        if (s.encoded.is_keyframe) {
          s.last_idr = finished;
          s.last_idr_frame = s.frame_id - 1;
          ++s.idrs;
        }
        s.cadence.submitted_video(deadline.start, action, s.encoded.annex_b_bytes.size(),
                                  s.encoded.is_keyframe);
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
#if defined(_WIN32)
    HANDLE active_stream_ev = backend.is_self_test()
      ? nullptr
      : vibe::host_daemon::win_session::create_session_active_stream_event(
          vibe::host_daemon::win_session::current_session_id()
        );
    bool last_stream_signaled = false;
    vibe::host_daemon::HostCurtainReporter curtain_report;
#endif
    vibe::host_daemon::HostUplinkMic microphone(
      coord.uplink_mic_sink(),
      [&backend, &coord]() -> uint64_t {
        if (!backend.is_session_network_owner() || !coord.is_client_connected()) return 0;
        auto rt = coord.current_runtime();
        return rt ? vibe_server_mic_uplink_session(rt->raw_server_handle()) : 0;
      },
      [&coord](uint64_t id) {
        auto rt = coord.current_runtime();
        if (rt) (void) vibe_server_mic_device_lost(rt->raw_server_handle(), id);
      }
    );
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
      if (srv) backend.pump_enrollment(srv);
      const uint64_t session = srv && backend.is_session_network_owner() && coord.is_client_connected()
        ? vibe_server_active_media_session_id(srv) : 0U;
#if defined(_WIN32)
      if (!backend.is_self_test()) curtain_report.update(srv, session, coord.privacy_curtain());
      if (active_stream_ev != nullptr) {
        const bool should_signal = backend.is_session_network_owner() &&
                                   (coord.is_client_connected() || coord.should_retain_session_display());
        if (should_signal != last_stream_signaled) {
          if (should_signal) SetEvent(active_stream_ev);
          else ResetEvent(active_stream_ev);
          last_stream_signaled = should_signal;
        }
      }
#endif
      const bool audio_owner = backend.is_session_network_owner() && !backend.is_self_test();
      const bool waiting = session && vibe_server_waiting_for_relay_consent(srv) == 1;
      const bool locked = coord.is_privacy_screen_locked() || (srv && vibe_server_is_privacy_screen_locked(srv) == 1);
      backend.os_bridge().pump_gamepads(srv, session,
        !waiting && !locked && (coord.active_client_permissions() & VSP_PERM_INPUT), streaming_session != session);
      audio_streamer.set_target(vibe::host_daemon::resolve_host_audio_routing_target(
        audio_owner,
        backend.stream_audio_enabled(),
        waiting ? 0U : session,
        locked,
        locked || (!waiting && coord.should_retain_session_display()),
        session ? vibe_server_audio_output_mode(srv, session) : 0,
        srv ? vibe_server_retained_audio_output_mode(srv) : 1
      ), session, audio_owner);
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
    backend.os_bridge().pump_gamepads(0, 0, false, true);
    audio_streamer.stop_and_restore();
#if defined(_WIN32)
    if (active_stream_ev != nullptr) {
      ResetEvent(active_stream_ev);
      CloseHandle(active_stream_ev);
    }
#endif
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
  bool run_as_winlogon_agent = false;
  bool grant_service_dacl = false;
  std::string custom_ipc_endpoint;

  for (int i = 1; i < argc; ++i) {
    const std::string_view arg(argv[i]);
    if (arg == "--version") {
      std::cout << "vv-host-daemon " VV_PRODUCT_VERSION "\n";
      return 0;
    }
    if (arg == "--service") {
      run_as_service = true;
    } else if (arg == "--winlogon-agent") {
      run_as_winlogon_agent = true;
    } else if (arg == "--grant-service-start-dacl") {
      grant_service_dacl = true;
    } else if (arg == "--self-test") {
      self_test = true;
      allow_any_peer = true;
    } else if (arg == "--allow-any-local-peer") {
      allow_any_peer = true;
    } else if (arg == "--ipc-endpoint" && i + 1 < argc) {
      custom_ipc_endpoint = argv[++i];
    }
  }

  if (run_as_winlogon_agent) return vibe::host_daemon::win_service::run_winlogon_agent_cli();
  if (grant_service_dacl) return vibe::host_daemon::win_service::grant_service_user_start_dacl_cli();
  if (run_as_service && vibe::host_daemon::win_service::try_run_windows_host_service(g_daemon_stop)) return 0;

  vibe::host_daemon::win_service::register_host_daemon_with_winlogon_broker(self_test);

  std::shared_ptr<vibe::host_daemon::LiveHostDaemonBackend> backend;
  try {
    backend = std::make_shared<vibe::host_daemon::LiveHostDaemonBackend>(self_test);
  } catch (const std::exception &) {
    std::cerr << "[FAIL] Could not initialize host or protect host state\n";
    return 1;
  }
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
      {"jsonrpc", "2.0"}, {"id", 2}, {"method", "host.get_diagnostics"}, {"params",{{"include_gpu_debug",true}}}
    });
    const auto light = ipc_server.dispatch_json_rpc({{"jsonrpc","2.0"},{"id",4},{"method","host.get_diagnostics"},
      {"params",{{"include_gpu_debug",true},{"debug_only",true}}}});
    const auto prev = ipc_server.dispatch_json_rpc({
      {"jsonrpc", "2.0"}, {"id", 3}, {"method", "host.capture_preview"}
    });
    const bool ok = status.contains("result") &&
                    diag.contains("result") && diag["result"].contains("gpu_debug") &&
                    light.contains("result") && light["result"].size() == 1 && light["result"].contains("gpu_debug") &&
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
    if (!coordinator.is_privacy_screen_locked() &&
        vibe::host_daemon::win_session::is_current_session_wts_active()) {
      (void) platf::display_recovery::reconcile_console_session_display(true);
    }
  }
#endif
  std::thread media_worker([&backend]() {
    run_media_loop(*backend);
  });

#if defined(__APPLE__)
  std::atomic<bool> channels_done {false};
  std::thread channels([&] {
    run_sidechannels(*backend);
    channels_done.store(true, std::memory_order_release);
  });
  run_mac_host_events(channels_done, [&backend]() noexcept {
    backend->os_bridge().clear_held_inputs();
  });
  channels.join();
#else
  run_sidechannels(*backend);
#endif

  g_daemon_stop.store(true, std::memory_order_release);
#if defined(_WIN32)
  if (session_stop_ev != nullptr) SetEvent(session_stop_ev);
  if (stop_watcher.joinable()) stop_watcher.join();
  if (session_stop_ev != nullptr) CloseHandle(session_stop_ev);
  if (update_ev != nullptr) CloseHandle(update_ev);
#endif
  ipc_server.stop();
  if (media_worker.joinable()) media_worker.join();
  backend->stop_all();
#if defined(__linux__)
  if (restart_installed_host) return installed_host.restart(argv);
#endif
  return 0;
}
