#pragma once

#include "host_video_encoder.h"
#include "frame_pacer.h"
#include "desktop_cadence.h"
#include "desktop_patch.h"
#include "video_engine_meter.h"
#include "host_media_debug.h"
#include "host_gpu_upload.h"
#include "performance_features.h"
#include "virtual_display_guard.h"
#include "host_display_input.h"
#include "host_os_bridge.h"
#include "src/vibe_quic/vibe_quic_ffi.h"

namespace vibe::host_daemon {
  // State retained across frame slots, owned by exactly one media session.
  struct DesktopStream {
#if defined(_WIN32)
    explicit DesktopStream(HostOsBridge &os) : input_recovery(os.display_input) {
      capturer.on_desktop_change = [&os] { os.display_input.hold(); };
    }
#else
    explicit DesktopStream(HostOsBridge &) {}
#endif
    DisplayMode display_mode = DisplayMode::Mirror;
    bool stretch = false;
    HostScreenCapturer capturer;
    HostVideoEncoder encoder;
    HostEncoderSettings encoder_settings;
    CapturedDesktopFrame captured {};
    EncodedAccessUnit encoded {};
    video::FrameBudget budget;
    video::FramePacer pacer;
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
    video::DesktopCadence cadence;
    DesktopPatch patch;
    uint64_t patch_count = 0, refinements = 0, confirmed_patches = 0;
    std::chrono::steady_clock::time_point detail_pending_until {};
    bool waiting_patch = false, scroll_path = false;
    uint64_t patch_bytes = 0;
    video::VideoEngineMeter engine;
    bool meter_bound = false;
    bool idle = false;
    std::chrono::steady_clock::time_point last_report {};
    std::chrono::steady_clock::time_point next_scale_check {};
    bool force_virtual = false;
    bool display_bound = false;
    MediaCounters events;
    void select_budget_encoder(uint32_t width, uint32_t height) {
      const bool hardware = gpu && encoder.uses_gpu_input() && !captured.system_desktop;
      budget.select_encoder(hardware ? codec : 0U, width, height,
        (features & video::experiment::fixed_center) != 0,
        (features & video::experiment::fused_color) != 0);
    }

    template<class Backend>
    void select_render_gpu(HostSessionDisplay &display, const Backend &backend) const {
#if defined(_WIN32)
      display.set_render_adapter(backend.render_adapter(encoder_settings.avc444 ? 0 : codec,encoder_settings));
#else
      (void)display;
      (void)backend;
#endif
    }
    template<class Bridge>
    StreamViewport sync_live_viewport(const HostSessionDisplay &display, const StreamCaptureOptions &capture,
                                      uint32_t width, uint32_t height, Bridge &bridge) const {
#if defined(_WIN32)
      const bool win_mode = capture.target_mode == CaptureTargetMode::Window;
      auto vp = (captured.system_desktop || win_mode) ? capturer.active_capture_viewport() : display.viewport();
      if (vp.width > 0 && vp.height > 0) {
        vp.fit(int(width), int(height), stretch);
        if (captured.source_changed || win_mode) bridge.set_stream_viewport(vp);
      }
      return vp;
#else
      (void)capture; (void)width; (void)height; (void)bridge;
      return display.viewport();
#endif
    }
#if defined(_WIN32)
    HostGpuUpload upload;
    DisplayWaitReporter display_wait;
    // Close input before the encoder and capture devices start tearing down.
    DisplayInputRecovery input_recovery;

    void publish_wait(uint64_t server, uint64_t session) {
      display_wait.update(input_recovery.awaiting(), std::chrono::steady_clock::now(), [&](bool value) {
        return vibe_server_report_display_wait(server, session, value) == 0;
      });
    }

    void wait_for_display(uint64_t server, uint64_t session) {
      input_recovery.unavailable();
      need_anchor = true;
      publish_wait(server, session);
    }

    void check_display_input(uint64_t server, uint64_t session, bool allow_system) {
      if (input_recovery.needs_anchor(captured.system_desktop, captured.source_changed,
          std::chrono::steady_clock::now(), [&](uint32_t id) {
            return vibe_server_peer_received_anchor(server, session, id) == 1 &&
                   capturer.can_publish(captured, allow_system);
          })) need_anchor = true;
      // If the desktop switched without a failed capture, there may be no
      // previous wait notification. Renew on the first missed receipt too.
      if (display_wait.waiting() || input_recovery.missing_receipt()) publish_wait(server, session);
    }

    void display_unavailable(uint64_t server, uint64_t session, HostSessionDisplay &display) {
      if (display.waiting_for_desktop()) return wait_for_display(server, session);
      input_recovery.unavailable();
      if (display.virtual_failed()) (void)vibe_server_fail_display(server, session);
    }

    void upload_unavailable(uint64_t server, uint64_t session) {
      if (!upload.unavailable()) {
        if (captured.system_desktop) wait_for_display(server, session);
        return;
      }
      if (!captured.system_desktop && !HostSessionDisplay::waiting_for_desktop()) {
        (void)vibe_server_fail_display(server, session);
        return;
      }
      wait_for_display(server, session);
      upload.reset(); // Re-arm the bounded upload backoff on the same target.
    }
#endif

    void capture_failed(uint64_t server, uint64_t session, HostMediaDebug &media,
                        HostSessionDisplay &display) {
#if defined(_WIN32)
      // Windows may be back on Default before the first ordinary frame is
      // available. The last picture still belongs to the system desktop.
      if (capturer.waiting_for_desktop() || input_recovery.last_capture_was_system())
        wait_for_display(server, session);
#else
      (void)server;
      (void)session;
#endif
      if (!captured.is_duplicate_idle) ++events.capture_failures;
      report_stall(media, display);
    }

    const CapturedDesktopFrame *encoder_input() {
      captured.stretch_to_fit = stretch;
#if defined(_WIN32)
      const auto *input = upload.input(captured,encoder_settings.adapter_luid);
      if (input && !meter_bound && input->gpu_bgra) {
        meter_bound = true;
        engine.bind(input->gpu_bgra);
      }
      return input;
#else
      return &captured;
#endif
    }

    void report(HostMediaDebug &media, const HostSessionDisplay &display, bool sent) {
      last_report = std::chrono::steady_clock::now();
      events.virtual_display = display.is_virtual();
#if defined(_WIN32)
      events.capture_adapter = display_bound ? capturer.capture_adapter() : 0;
      events.selected_adapter = display.selected_adapter();
      events.render_request = display.render_request_status();
      events.encoder_adapter = encoder.adapter_luid();
      events.gpu_input = events.encoder_adapter && events.encoder_adapter == events.capture_adapter &&
                         capturer.owns_input(captured);
      events.driver_failures = display.driver_failures();
      events.recreates = display.recreates();
#endif
      media.record(captured.capture_dur_us, encoded.encode_dur_us, captured.backend_name,
                   encoder.active_encoder_name(), metrics(), events, sent);
    }

    void report_stall(HostMediaDebug &media, const HostSessionDisplay &display) {
      if (std::chrono::steady_clock::now() - last_report >= std::chrono::milliseconds(500))
        report(media, display, false);
    }

    video::BudgetMetrics metrics() const {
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
}
