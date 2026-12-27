#pragma once
#if defined(VIBE_WITH_VSP_QUIC_FFI) && defined(VIBE_HAS_SDL2)

  #include "imgui_stage_hud.h"
  #include "stage_clipboard.h"
  #include "stage_cursor.h"
  #include "stage_debug_log.h"
  #include "stage_display_transition.h"
  #include "stage_file_bridge.h"
  #include "stage_file_picker.h"
  #include "stage_microphone.h"
  #include "stage_peripheral_input.h"
  #include "stage_preferences.h"
  #include "stage_remote_files.h"
  #include "stage_scale_state.h"
  #include "ui_messages.h"
  #include "vsp_stream_transport.h"

  #include <functional>
  #include <future>

namespace vibe::stage {
  class StageControls {
    VspStreamTransport &transport_;
    uint64_t client_;
    StagePreferences prefs_;
    StageClipboard clipboard_;
    StageFileBridge files_;
  #if defined(_WIN32)
    StageFilePicker picker_;
  #endif
    StageRemoteFiles remote_files_;
    StageDebugLog debug_log_;
    bool probe_started_ = false, started_ = false, debug_ = false, debug_pending_ = false, clipboard_pending_ = false;
    std::future<bool> debugging_;
    std::future<uint64_t> scaling_;
    std::future<int64_t> experiments_;
    uint64_t host_mode_ = 0, frames_ = 0, requested_plan_ = 0;
    StageScaleSession scale_;
    unsigned scale_revision_ = 0, scale_retries_ = 0;
    bool manual_scale_ = false, scale_panel_open_ = false;
    int scale_target_ = 0;
    bool restart_ = false, awaiting_ = false, recovering_ = false;
    std::chrono::steady_clock::time_point restart_deadline_ {};
    bool retry_scale_ = false;
    std::chrono::steady_clock::time_point sample_time_ {}, scale_retry_at_ {};
    char stats_[256] {};
    double presented_fps_ = -1.;
    int64_t network_sample_ = -1;
    int quality_ = 0;
    int route_ = -1;
    bool pending_route_profile_sync_ = false;
    unsigned route_retries_ = 0;
    bool microphone_requested_ = false;
    bool microphone_allowed_ = false;
    char timing_[256] {};
    std::string notice_;
    int bitrate_ = 0, proposed_experiments_ = -1;
    bool local_muted_ = false;
    bool mouse_tab_ = false;
    void toggle_probe(bool on);
    void scale(int value, uint32_t output, bool manual = false);
    void poll_scale(std::chrono::steady_clock::time_point now, bool panel_visible);

  public:
    StagePeripheralInput input;
    StageMicrophone microphone;
    StageDisplayTransition display_transition;
    StageCursor cursor;
    StageControls(VspStreamTransport &transport, const StageLaunchConfig &launch);

    bool debug() const {
      return debug_;
    }

    bool stats() const {
      return prefs_.stats;
    }

    bool has_quality_hint() const {
      return quality_ != 0 || debug_log_.active();
    }

    bool stretch() const {
      return prefs_.stretch;
    }

    bool privacy_screen() const {
      return prefs_.privacy_screen;
    }

    bool display_controls_available() const {
      return (host_mode_ & (1ULL << 49)) == 0;
    }

    bool route_known() const {
      return route_ >= 0 && route_ <= 3;
    }

    const char *route_label() const {
      switch (route_) {
        case 0:
          return ::vv::ui::direct();
        case 1:
          return ::vv::ui::p2p();
        case 2:
          return ::vv::ui::relay();
        case 3:
          return ::vv::ui::limited_relay();
        default:
          return ::vv::ui::checking_route();
      }
    }

    bool base_curtain() const {
      return prefs_.curtain;
    }

    bool should_play_local_audio() const {
      if (local_muted_) {
        return false;
      }
      const uint32_t eff = prefs_.privacy_screen ? 0U : prefs_.audio_output_code();
      return eff != 1U;
    }

    const StagePreferences &preferences() const {
      return prefs_;
    }

    bool experiments_busy() const {
      return experiments_.valid() || awaiting_;
    }

    bool pause_video() const {
      return restart_ && experiments_.valid();
    }

    bool update_experiments();
    bool rollback();

    void new_picture() {
      awaiting_ = recovering_ = false;
    }

    void save_curtain(bool enabled);
    void save_privacy_screen(bool enabled);
    void save_audio_output_mode(uint32_t mode);
    void suspend_for_reconnect();
    void rebind_client(uint64_t next_client);
    void send_dropped_path(const char *utf8_path);
    void scale_menu();
    void audio_menu();
    void advanced();
    bool input_options(bool locked);
    void transfer_options();
    void network_options();
    void draw_notice() const;

    bool muted() const {
      return local_muted_;
    }

    void toggle_mute() {
      local_muted_ = !local_muted_;
    }

    void toggle_fit();

    double presented_fps() const {
      return presented_fps_;
    }

    int64_t network_sample() const {
      return network_sample_;
    }

    void draw_summary(int w, int h, bool allow_hint);
    bool tick(uint64_t frames, uint32_t decode_us, VibeCE2eDiagnostic &diag, bool panel_visible);
    bool sync_route_tier_profile(HudTelemetryModel &tm, uint32_t mon_w, uint32_t mon_h);

    void monitor_changed() {
      if (prefs_.effective_resolution_for_tier(route_cost_to_tier(route_)) == "native") {
        route_retries_ = 3;
        pending_route_profile_sync_ = true;
      }
    }

    void video_controls(HudTelemetryModel &tm, uint32_t w, uint32_t h, const std::function<void()> &applied);
    void output_changed();
  };
}  // namespace vibe::stage
#endif
