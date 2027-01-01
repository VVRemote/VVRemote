#include "ui_messages.h"
#include "stage_controls.h"
#include "performance_features.h"
#include "stage_drawer_layout.h"
#include "stage_sidebar_widgets.h"
#if defined(VIBE_WITH_VSP_QUIC_FFI) && defined(VIBE_HAS_SDL2)
#include <cstdio>
#include <iostream>
#include <algorithm>
#include <nlohmann/json.hpp>
#include <cmath>

namespace vibe::stage {
  using namespace std::chrono_literals;
  using Clock = std::chrono::steady_clock;
  namespace {
    void publish(const nlohmann::json &changes) {
      std::cout << nlohmann::json({{"event", "CONTROLLER_SETTINGS"}, {"changes", changes}}).dump()
                << '\n' << std::flush;
    }
    template <class T> bool done(const std::future<T> &future) {
      return future.valid() && future.wait_for(0s) == std::future_status::ready;
    }
  }

  StageControls::StageControls(VspStreamTransport &transport, const StageLaunchConfig &launch):
      transport_(transport), client_(transport.raw_client_handle()), prefs_(launch.preferences),
      clipboard_(client_), bitrate_(int(launch.target_max_bitrate_kbps)) {
    cursor.display = prefs_.render_cursor;
    microphone_requested_ = launch.enable_duplex_mic;
    microphone_allowed_ = microphone_requested_ && vibe_client_mic_uplink_active(client_) == 1;
    host_mode_ = vibe_client_host_display_mode(client_);
    route_ = vibe_client_active_route_cost(client_);
    if (route_ >= 0) {
      const int tier_kbps = prefs_.effective_bitrate_for_tier(route_cost_to_tier(route_));
      if (tier_kbps != bitrate_ || prefs_.has_route_profiles()) {
        bitrate_ = tier_kbps;
        route_retries_ = 2;
        pending_route_profile_sync_ = true;
      }
    }
    prefs_.privacy_screen = transport_.remote_privacy_screen_enabled();
    display_transition.start(host_mode_, prefs_);
    proposed_experiments_ = prefs_.experiments;
  }

  void StageControls::startup_privacy_released(uint64_t client) {
    if (!client || client != client_ || client != transport_.raw_client_handle()) return;
    host_mode_ = vibe_client_host_display_mode(client_);
    if (host_mode_ & VSP_HOST_PRIVACY_LOCKED) return;
    prefs_.privacy_screen = prefs_.curtain = false;
    transport_.startup_privacy_released();
    output_changed();
    std::cout << "{\"event\":\"STARTUP_PRIVACY_RELEASED\"}\n" << std::flush;
  }

  void StageControls::toggle_probe(bool on) {
    debug_pending_ = on;
    if (!on) { debug_ = false; timing_[0] = 0; }
    if (debugging_.valid()) return;
    probe_started_ = on;
    debugging_ = std::async(std::launch::async, [client = client_, on] {
      return vibe_client_set_observability(client, on, on ? 1 : 0) == 0;
    });
  }

  void StageControls::save_curtain(bool enabled) {
    if (!display_controls_available()) return;
    if (prefs_.privacy_screen) {
      notice_ = ::vv::ui::curtain_locked();
      return;
    }
    if (transport_.set_remote_privacy_curtain(enabled) == 0) {
      prefs_.curtain = enabled;
      publish({{"privacyCurtain", enabled}});
      notice_.clear();
    } else notice_ = ::vv::ui::curtain_failed();
  }

  void StageControls::save_privacy_screen(bool enabled) {
    if (!display_controls_available()) return;
    if (transport_.set_remote_privacy_screen(enabled, prefs_.curtain) == 0) {
      prefs_.privacy_screen = enabled;
      output_changed();
      publish({{"privacyScreen", enabled}});
      notice_.clear();
    } else {
      notice_ = ::vv::ui::privacy_failed();
    }
  }

  void StageControls::save_audio_output_mode(uint32_t mode) {
    if (prefs_.privacy_screen) {
      notice_ = ::vv::ui::privacy_audio();
      return;
    }
    if (mode > 2U) return;
    if (prefs_.audio_output_code() == mode) return;
    if (transport_.set_remote_audio_output_mode(mode) == 0) {
      prefs_.audio_output = StagePreferences::audio_output_name(mode);
      publish({{"audioOutputMode", prefs_.audio_output}});
      notice_.clear();
    } else {
      notice_ = ::vv::ui::audio_failed();
    }
  }

  void StageControls::audio_menu() {
    const bool locked = prefs_.privacy_screen;
    const uint32_t eff = locked ? 0U : prefs_.audio_output_code();
    ImGui::TextUnformatted(::vv::ui::play_audio());
    const char *labels[3] = {::vv::ui::controller(), ::vv::ui::host(), ::vv::ui::both()};
    const float button_w = (ImGui::GetContentRegionAvail().x - ImGui::GetStyle().ItemSpacing.x*2)/3;
    for (uint32_t m = 0U; m < 3U; ++m) {
      if (m) ImGui::SameLine();
      const bool active = (eff == m);
      const bool disabled = locked && m != 0U;
      ImGui::BeginDisabled(disabled);
      if (active) {
        ImGui::PushStyleColor(ImGuiCol_Button, ImGui::GetStyleColorVec4(ImGuiCol_HeaderActive));
        ImGui::PushStyleColor(ImGuiCol_ButtonHovered, ImGui::GetStyleColorVec4(ImGuiCol_HeaderHovered));
      }
      if (ImGui::Button(labels[m],{button_w,0}) && !disabled) {
        save_audio_output_mode(m);
      }
      if (active) {
        ImGui::PopStyleColor(2);
      }
      ImGui::EndDisabled();
      if (ImGui::IsItemHovered(ImGuiHoveredFlags_AllowWhenDisabled) && locked) {
        ImGui::SetTooltip(::vv::ui::host_muted());
      }
    }
    if (microphone_requested_) {
      bool active = microphone.active();
      ImGui::BeginDisabled(!microphone_allowed_);
      if (panel::toggle(::vv::ui::send_mic(), &active)) {
        if (!active) microphone.close();
        else if (!microphone.open(client_)) notice_ = ::vv::ui::mic_open_failed();
        else notice_.clear();
      }
      ImGui::EndDisabled();
      if (!microphone_allowed_) ImGui::TextDisabled(::vv::ui::mic_denied());
    }
  }

  void StageControls::suspend_for_reconnect() {
    display_transition.cancel();
    input.disable_gamepads(transport_);
    scale_.invalidate(true);
    retry_scale_ = false;
    cursor.reset();
    microphone.close();
    microphone_allowed_ = false;
    client_ = 0U;
    quality_ = 0;
    size_warning_ = false;
    pending_route_profile_sync_ = false;
    route_retries_ = 0;
    awaiting_ = false;
    remote_files_.reset();
    picker_.reset();
    recovering_ = false;
    clipboard_.rebind(0U, false);
  }

  void StageControls::send_dropped_path(const char *utf8_path) {
    if (!prefs_.file_drop || client_ == 0U || utf8_path == nullptr || *utf8_path == '\0') return;
    notice_ = files_.enqueue_upload(client_, utf8_path) ? ::vv::ui::drop_sent() : ::vv::ui::send_failed();
  }

  void StageControls::rebind_client(uint64_t next_client) {
    if (client_ != next_client) {
      picker_.reset();
      remote_files_.reset();
    }
    network_sample_ = -1;
    presented_fps_ = -1.;
    stats_[0] = timing_[0] = '\0';
    microphone.close();
    microphone_allowed_ = microphone_requested_ && next_client && vibe_client_mic_uplink_active(next_client) == 1;
    client_ = next_client;
    route_ = client_ ? vibe_client_active_route_cost(client_) : -1;
    pending_route_profile_sync_ = false;
    route_retries_ = 0;
    quality_ = 0;
    size_warning_ = false;
    if (client_ == 0U) {
      clipboard_.rebind(0U, false);
      return;
    }
    host_mode_ = vibe_client_host_display_mode(client_);
    prefs_.privacy_screen = transport_.remote_privacy_screen_enabled();
    bitrate_ = static_cast<int>(transport_.active_target_bitrate_kbps());
    if (route_ >= 0) {
      const int tier_kbps = prefs_.effective_bitrate_for_tier(route_cost_to_tier(route_));
      if (tier_kbps != bitrate_ || prefs_.has_route_profiles()) {
        bitrate_ = tier_kbps;
        route_retries_ = 2;
        pending_route_profile_sync_ = true;
      }
    }
    if (!cursor.display) {
      (void) vibe_client_set_cursor_mode(client_, false);
    }
    if (debug_ || debug_pending_) {
      debug_ = false;
      probe_started_ = false;
      toggle_probe(true);
    }
    clipboard_.rebind(client_, prefs_.auto_clipboard);
    output_changed();
    notice_.clear();
  }

  void StageControls::output_changed() {
    scale_.invalidate();
    scale_retries_ = 2;
    display_transition.start(host_mode_, prefs_);
    retry_scale_ = true;
    scale_retry_at_ = Clock::now() + 650ms;
  }

  void StageControls::scale(int value, uint32_t output, bool manual) {
    // The virtual display capability does not determine whether a physical
    // Windows monitor supports DPI control. Ask the actual session output.
    if (!client_ || scaling_.valid() || (value && (!output || output != scale_.value.output))) return;
    scale_revision_ = scale_.revision;
    manual_scale_ = manual;
    scale_target_ = value;
    scaling_ = std::async(std::launch::async, [client = client_, value, output] {
      uint32_t desktop[2] {};
      const auto packed = vibe_client_display_scale(client, value, output, desktop);
      return StageScale::unpack(packed, desktop[0], desktop[1]);
    });
  }

  void StageControls::scale_menu() {
    const auto &s=scale_.value;
    const int saved=s.virtual_screen ? prefs_.virtual_scale : prefs_.physical_scale;
    const int next=panel::scale_card(s,saved,scaling_.valid() || retry_scale_);
    if (next==-2) return;
    if (!next) scale_retries_=1;
    scale(next,next ? s.output : 0,true);
  }

  void StageControls::poll_scale(Clock::time_point now, bool panel_visible) {
    const bool opening=panel_visible && !scale_panel_open_;
    scale_panel_open_=panel_visible;
    if (done(scaling_)) {
      const StageScale reply=scaling_.get();
      if (scale_revision_==scale_.revision && !retry_scale_) {
        const StageScale previous=scale_.value;
        // A live resize can be acknowledged before Windows commits the mode.
        // Spend only the existing retry budget, then show the actual read-back.
        const bool waiting = !scale_target_ && !previous.output && reply.output && scale_retries_ &&
            display_controls_available() && (prefs_.privacy_screen || prefs_.secondary || prefs_.display == "virtual") &&
            reply.awaiting_virtual(transport_.active_width(), transport_.active_height());
        if (!waiting) scale_.value=reply;
        if (!reply.output || waiting) {
          if (scale_target_) notice_=::vv::ui::scale_failed();
          if (scale_retries_) {
            --scale_retries_;
            retry_scale_=true;
            scale_retry_at_=now+420ms;
          }
        } else if (!scale_target_) {
          if (!reply.virtual_screen) display_transition.cancel();
          const int saved=reply.virtual_screen ? prefs_.virtual_scale : prefs_.physical_scale;
          if (const int restore=scale_.restore_once(saved)) scale(restore,reply.output);
        } else if (!reply.confirms(scale_target_,previous)) {
          notice_=reply.output==previous.output ? ::vv::ui::scale_failed() : ::vv::ui::output_changed();
        } else if (manual_scale_) {
          const int saved=std::max(scale_target_,0);
          (reply.virtual_screen ? prefs_.virtual_scale : prefs_.physical_scale)=saved;
          publish({{reply.virtual_screen ? "virtualScale" : "physicalScale",saved}});
          notice_.clear();
        }
      }
    }
    if (scaling_.valid()) return;
    if (retry_scale_) {
      if (now<scale_retry_at_) return;
      retry_scale_=false;
      scale(0,0);
    } else if (opening) {
      scale_retries_=1;
      scale(0,0);
    }
  }

  bool StageControls::tick(uint64_t frames, uint32_t decode_us, VibeCE2eDiagnostic &diag, bool panel_visible) {
    auto now = Clock::now();
    if (client_ && (panel_visible || now - sample_time_ >= 1s)) {
      host_mode_ = vibe_client_host_display_mode(client_);
      display_transition.observe_live_mode(host_mode_);
      const bool locked = host_mode_ & VSP_HOST_PRIVACY_LOCKED;
      if (locked != prefs_.privacy_screen) {
        prefs_.privacy_screen = locked;
        output_changed();
      }
    }
    if (microphone_allowed_ && (microphone.active() || panel_visible) &&
        vibe_client_mic_uplink_active(client_) != 1) {
      microphone.close();
      microphone_allowed_ = false;
      notice_ = ::vv::ui::mic_denied();
    }
    if (!microphone.pump(transport_)) {
      notice_ = ::vv::ui::mic_stopped();
      return true;
    }
    if (!started_) {
      started_ = true;
      sample_time_ = now;
      frames_ = frames;
      if (prefs_.auto_clipboard) clipboard_.enable(true);
      scale_retries_=2;
      scale(0,0);
    }
    if (client_ != 0U) files_.poll(client_, prefs_.download_dir);
    remote_files_.poll_picker(client_);
    if (picker_.busy() && client_) {
      for (const auto &path:picker_.take())
        notice_=files_.enqueue_upload(client_,path.c_str()) ? ::vv::ui::drop_sent() : ::vv::ui::send_failed();
    }
    if (done(debugging_)) {
      bool ok = debugging_.get();
      debug_ = ok && prefs_.stats && debug_pending_;
      if (!ok) notice_ = ::vv::ui::probe_failed();
      if (!debug_pending_ && probe_started_) toggle_probe(false);
    }
    poll_scale(now,panel_visible);
    if (clipboard_pending_ && clipboard_.ready()) {
      clipboard_pending_ = false;
      publish({{"autoSyncClipboard", true}});
    }
    if (now - sample_time_ < 1s) return false;
    const auto before = quality_, previous_route = route_;
    const bool old_size_warning = size_warning_;
    size_warning_ = client_ && prefs_.stream_warnings && (host_mode_ & VSP_HOST_DISPLAY_MISMATCH);
    route_ = client_ ? vibe_client_active_route_cost(client_) : -1;
    // The transport monitors the OS route even when the displayed route
    // tier stays P2P. Consent changes and a healthy LAN need no handover.
    if (client_ && route_ != 0 && route_ != -1) {
      if (const auto epoch = vibe_client_pending_network_handover(client_))
        (void)vibe_client_notify_path_handover_ex(client_, 0, epoch, nullptr);
    }
    if (previous_route != route_ && route_ >= 0) {
      bitrate_ = prefs_.effective_bitrate_for_tier(route_cost_to_tier(route_));
      if (previous_route < 0 || route_cost_to_tier(previous_route) != route_cost_to_tier(route_)) {
        route_retries_ = 3;
      }
    }
    // Re-arm only on the one-second sample, never once per rendered frame.
    if (route_retries_ > 0 && route_ >= 0) pending_route_profile_sync_ = true;
    quality_ = client_ && prefs_.stream_warnings && !experiments_busy() ? vibe_client_stream_quality(client_) : 0;
    const double fps = frames >= frames_ ? (frames - frames_) / std::chrono::duration<double>(now-sample_time_).count() : 0.;
    presented_fps_ = fps;
    sample_time_ = now;
    frames_ = frames;
    const bool debug_changed = debug_log_.sample(client_);
    if (debug_changed && !debugging_.valid()) {
      debug_ = debug_pending_ = debug_log_.active();
      if (debug_) notice_ = ::vv::ui::shared_network_report();
      else { timing_[0] = 0; notice_.clear(); }
    }
    if (panel_visible || prefs_.stats) network_sample_ = vibe_client_network_timing(client_);
    if (!prefs_.stats) return old_size_warning != size_warning_ || debug_changed || quality_ != before || previous_route != route_;
    const auto net = network_sample_;
    char rtt[32]="â€”", jitter[32]="â€”";
    if (net >= 0) {
      std::snprintf(rtt,sizeof(rtt),"%.2f ms", (uint64_t(net)>>32)/1000.);
      if (uint32_t(net) != UINT32_MAX)
        std::snprintf(jitter,sizeof(jitter),"%.2f ms", uint32_t(net)/1000.);
    }
    std::snprintf(stats_,sizeof(stats_),::vv::ui::performance(),
                  route_label(), fps, decode_us/1000., rtt, jitter);
    if (debug_) {
      VibeDeliveryMetrics delivery {};
      diag = {};
      if (vibe_client_live_delivery(client_, &diag, &delivery) != 1) {
        std::snprintf(timing_, sizeof(timing_), ::vv::ui::waiting_samples());
        return true;
      }
      std::snprintf(timing_,sizeof(timing_),::vv::ui::timings(),
          diag.client_decode_queue_us/1000., diag.client_decode_dur_us/1000., delivery.present_us/1000.,
          diag.total_glass_to_glass_us/1000., delivery.p95_us/1000.);
      auto log = nlohmann::json{{"event","NETWORK_DEBUG"}, {"frame",diag.frame_id},
          {"rttUs", net < 0 ? -1LL : int64_t(uint64_t(net)>>32)},
          {"jitterUs", net < 0 || uint32_t(net) == UINT32_MAX ? -1LL : int64_t(uint32_t(net))},
          {"queueUs",diag.client_decode_queue_us},{"decodeUs",diag.client_decode_dur_us},
          {"submittedUs",delivery.present_us},{"p50Us",delivery.p50_us},{"p95Us",delivery.p95_us},
          {"p99Us",delivery.p99_us},{"maxSubmitGapUs",delivery.max_submit_gap_us},
          {"frameGapPpm",delivery.video_gap_ppm},{"samples",delivery.samples},
          {"queueDrops",delivery.receive_drops},{"renderDrops",delivery.presentation_drops},
          {"maxQueueUs",delivery.max_queue_us},{"peakPending",delivery.peak_pending},
          {"repairCount",delivery.stale_repairs},{"captureUs",diag.host_capture_dur_us},{"encodeUs",diag.host_encode_dur_us},
          {"flightUs",diag.calibrated_net_flight_us},{"totalUs",diag.total_glass_to_glass_us}};
      if (!debug_log_.active()) std::cout << log.dump() << '\n' << std::flush;
    }
    return true;
  }

  bool StageControls::sync_route_tier_profile(HudTelemetryModel &tm, uint32_t mon_w, uint32_t mon_h) {
    if (!pending_route_profile_sync_ || client_ == 0U || route_ < 0 || experiments_busy()) return false;
    pending_route_profile_sync_ = false;
    if (route_retries_ > 0) --route_retries_;
    uint32_t target_w = tm.width, target_h = tm.height, target_fps = tm.fps_x100;
    prefs_.resolve_post_connect_mode(route_, host_mode_, mon_w, mon_h, target_w, target_h, target_fps);
    const auto target_kbps = static_cast<uint32_t>(prefs_.effective_bitrate_for_tier(route_cost_to_tier(route_)));
    if (target_w == tm.width && target_h == tm.height &&
        target_fps == tm.fps_x100 && target_kbps == tm.bitrate_kbps) {
      route_retries_ = 0;
      bitrate_ = static_cast<int>(target_kbps);
      return false;
    }
    if (transport_.reconfigure_live_video(target_w, target_h, target_fps, target_kbps, tm.hdr10_active) != 0) {
      return false;
    }
    route_retries_ = 0;
    if (tm.width != target_w || tm.height != target_h) output_changed();
    tm.width = target_w;
    tm.height = target_h;
    tm.fps_x100 = target_fps;
    tm.bitrate_kbps = target_kbps;
    bitrate_ = static_cast<int>(target_kbps);
    return true;
  }

  void StageControls::draw_summary(int width, int height, bool allow_hint) {
    if (allow_hint && (size_warning_ || quality_)) {
      const char *message = size_warning_ ? ::vv::ui::display_mismatch() : quality_ == 1 ? ::vv::ui::warn_network() :
                            quality_ == 3 ? ::vv::ui::warn_decoder() :
                            ::vv::ui::warn_gaps();
      ImGui::SetNextWindowPos(ImVec2(width * .5f, 42.f), ImGuiCond_Always, ImVec2(.5f, 0));
      ImGui::SetNextWindowBgAlpha(.92f);
      ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(14, 9));
      if (ImGui::Begin("##stream_quality", nullptr, ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_AlwaysAutoResize |
          ImGuiWindowFlags_NoInputs | ImGuiWindowFlags_NoFocusOnAppearing | ImGuiWindowFlags_NoSavedSettings)) {
        ImGui::PushTextWrapPos(ImGui::GetCursorPosX() + std::clamp(width - 60, 120, 560));
        ImGui::TextUnformatted(message);
        ImGui::PopTextWrapPos();
      }
      ImGui::End();
      ImGui::PopStyleVar();
    }
    if (microphone.active()) {
      ImGui::SetNextWindowPos(ImVec2(width-12.f,12.f),ImGuiCond_Always,ImVec2(1,0));
      if (ImGui::Begin("##mic_active", nullptr, ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoInputs |
          ImGuiWindowFlags_AlwaysAutoResize | ImGuiWindowFlags_NoFocusOnAppearing))
        ImGui::TextUnformatted(::vv::ui::mic_active());
      ImGui::End();
    }
    if (debug_log_.active() && !prefs_.stats) {
      ImGui::SetNextWindowPos(ImVec2(12.f,12.f),ImGuiCond_Always);
      if (ImGui::Begin("##network_debug_active",nullptr,ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoInputs |
          ImGuiWindowFlags_AlwaysAutoResize | ImGuiWindowFlags_NoFocusOnAppearing))
        ImGui::TextUnformatted(::vv::ui::shared_network_report());
      ImGui::End();
    }
    if (!prefs_.stats || !stats_[0]) return;
    ImGui::SetNextWindowPos(ImVec2(width*0.5f, height-8.f), ImGuiCond_Always, ImVec2(0.5f,1.f));
    ImGui::SetNextWindowBgAlpha(.68f);
    ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(9,4));
    if (ImGui::Begin("##stream_stats", nullptr, ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_AlwaysAutoResize |
        ImGuiWindowFlags_NoInputs | ImGuiWindowFlags_NoFocusOnAppearing | ImGuiWindowFlags_NoNav)) {
      ImGui::TextUnformatted(stats_);
      if (debug_ && timing_[0]) ImGui::TextUnformatted(timing_);
    }
    ImGui::End();
    ImGui::PopStyleVar();
  }

  void StageControls::advanced() {
    if (ImGui::Button(::vv::ui::advanced())) {
      proposed_experiments_ = prefs_.experiments;
      ImGui::OpenPopup("###experiments");
    }
    const auto screen = ImGui::GetIO().DisplaySize;
    ImGui::SetNextWindowSizeConstraints(ImVec2(0,0),
        ImVec2(std::max(240.f,screen.x-32.f),std::max(180.f,screen.y*.8f)));
    const std::string exp_popup = std::string(::vv::ui::experiments()) + "###experiments";
    if (!ImGui::BeginPopup(exp_popup.c_str())) return;
    ImGui::BeginDisabled(experiments_busy());
    const int active = int(transport_.plan() & 255);
    namespace xp = video::experiment;
    const int global = std::clamp(prefs_.default_experiments, 0, 255) & ~int(xp::codec_auto);
    if (proposed_experiments_ >= 0) proposed_experiments_ &= ~int(xp::codec_auto);
    bool inherit = proposed_experiments_ < 0;
    if (ImGui::Checkbox(::vv::ui::inherit_settings(), &inherit))
      proposed_experiments_ = inherit ? -1 : global;
    ImGui::TextDisabled(::vv::ui::feature_limits());
    ImGui::TextDisabled(::vv::ui::feature_conflict());
    ImGui::Separator();
    constexpr int bits[] = {xp::parallel_damage, xp::frame_reuse, xp::fused_color, xp::multi_rect,
                            xp::move_rect, xp::detail_refine, xp::fixed_center};
    const char *labels[] = {::vv::ui::parallel_damage(), ::vv::ui::skip_duplicates(), ::vv::ui::fused_scaling(),
      ::vv::ui::lossless_regions(), ::vv::ui::scroll_reuse(), ::vv::ui::refine_text(), ::vv::ui::center_compression()};
    const char *tips[] = {
        ::vv::ui::parallel_hint(),
        ::vv::ui::duplicates_hint(),
        ::vv::ui::fused_hint(),
        ::vv::ui::regions_hint(),
        ::vv::ui::scroll_hint(),
        ::vv::ui::refine_hint(),
        ::vv::ui::center_hint()
    };
    static_assert(std::size(bits) == std::size(labels) && std::size(bits) == std::size(tips));
    for (size_t i = 0; i < std::size(bits); ++i) {
      const int bit = bits[i];
      const int desired = proposed_experiments_ < 0 ? global : proposed_experiments_;
      const bool known = (transport_.plan() & (1ULL << 56)) != 0;
      const bool supported = !known || ((transport_.plan() >> 48) & bit);
      bool selected = supported && (desired & bit) != 0;
      ImGui::BeginDisabled(!supported);
      std::string label = std::to_string(i+1) + ". " + labels[i] + " · Beta";
      if (ImGui::Checkbox(label.c_str(), &selected)) {
        const int exclude = bit == 128 ? 104 : (bit & 104) ? 128 : 0;
        proposed_experiments_ = selected ? (desired & ~exclude) | bit : desired & ~bit;
      }
      ImGui::SameLine(std::max(ImGui::GetCursorPosX(), ImGui::GetFontSize()*18.f));
      const bool excludes = ((active & 128) && (bit & 104)) || ((active & 104) && bit == 128);
      ImGui::TextDisabled("%s", !supported ? ::vv::ui::unsupported() : (active & bit) ? ::vv::ui::enabled() :
          !known ? ::vv::ui::unchecked() : excludes ? ::vv::ui::exclusive() : selected ? ::vv::ui::conditions() : ::vv::ui::disabled());
      ImGui::PushTextWrapPos(ImGui::GetFontSize()*30.f);
      ImGui::TextDisabled("%s",tips[i]);
      ImGui::PopTextWrapPos();
      ImGui::EndDisabled();
    }
    ImGui::Separator();
    const bool restart = ImGui::Button(::vv::ui::save_reconnect());
    ImGui::SameLine();
    if (ImGui::Button(::vv::ui::cancel())) ImGui::CloseCurrentPopup();
    if (restart) {
      prefs_.experiments = proposed_experiments_;
      publish({{"experimentRequests", prefs_.experiments}});
      int value = prefs_.experiments < 0 ? prefs_.default_experiments : prefs_.experiments;
      const unsigned command = unsigned(std::clamp(value, 0, 255)) | 0x100u;
      requested_plan_ = transport_.plan();
      recovering_ = false;
      restart_ = restart;
      notice_ = restart ? ::vv::ui::updating() : ::vv::ui::applying();
      experiments_ = std::async(std::launch::async, [client = client_, command] {
        return vibe_client_apply_experiments(client,command);
      });
      ImGui::CloseCurrentPopup();
    }
    ImGui::EndDisabled();
    ImGui::EndPopup();
  }

  bool StageControls::rollback() {
    if (!awaiting_ || recovering_ || experiments_.valid()) return false;
    awaiting_ = false;
    recovering_ = restart_ = true;
    notice_ = ::vv::ui::restoring();
    experiments_ = std::async(std::launch::async, [client = client_, old = requested_plan_] {
      return vibe_client_apply_experiments(client, unsigned(old & 255) | 0x100u);
    });
    return true;
  }

  bool StageControls::update_experiments() {
    if (awaiting_ && Clock::now() > restart_deadline_) {
      if (!rollback()) {
        notice_ = ::vv::ui::restore_failed();
        awaiting_ = false;
      }
    }
    if (!done(experiments_)) return false;
    auto result = experiments_.get();
    if (result <= 0) {
      notice_ = ::vv::ui::apply_failed();
      return false;
    }
    const uint64_t previous = transport_.plan();
    transport_.set_plan(uint64_t(result));
    if (uint64_t(result) & (1ULL << 56)) {
      std::cout << nlohmann::json({{"event","CAPABILITIES"},
          {"experimentCapabilities", (uint64_t(result) >> 48) & 255}}).dump() << '\n' << std::flush;
    }
    if (recovering_) notice_ = ::vv::ui::restored();
    else notice_ = ::vv::ui::updated();
    awaiting_ = restart_;
    if (awaiting_) restart_deadline_ = Clock::now() + 3500ms;
    return restart_ && (recovering_ || ((previous ^ uint64_t(result)) & 0xffb0ULL) != 0);
  }

  void StageControls::save_viewport(const ViewportState &view) {
    nlohmann::json patch = nlohmann::json::object();
    if (view.mode != prefs_.viewport.mode) patch["viewportMode"] = viewport_mode_name(view.mode);
    if (view.zoom_percent != prefs_.viewport.zoom_percent) patch["viewportZoomPercent"] = view.zoom_percent;
    prefs_.viewport = view;
    if (!patch.empty()) publish(patch);
  }

  bool StageControls::input_options(bool locked) {
    const float w=(ImGui::GetContentRegionAvail().x-ImGui::GetStyle().ItemSpacing.x)*.5f;
    auto tab=[&](const char *label,bool mouse) {
      const bool chosen=mouse_tab_==mouse;
      if (chosen) ImGui::PushStyleColor(ImGuiCol_Button,ImGui::GetStyleColorVec4(ImGuiCol_HeaderActive));
      if (ImGui::Button(label,{w,0})) mouse_tab_=mouse;
      if (chosen) ImGui::PopStyleColor();
    };
    tab(::vv::ui::session_touch_tab(),false);
    ImGui::SameLine();
    tab(::vv::ui::session_mouse_tab(),true);
    if (!mouse_tab_) {
      if (panel::toggle(::vv::ui::direct_touch(), &prefs_.direct_touch)) {
        if (!prefs_.direct_touch) input.cancel(transport_);
        publish({{"directTouch", prefs_.direct_touch}});
      }
      if (panel::toggle(::vv::ui::gamepad(), &prefs_.gamepad_input)) {
        if (!prefs_.gamepad_input) input.disable_gamepads(transport_);
        publish({{"gamepadInput", prefs_.gamepad_input}});
      }
      if (prefs_.gamepad_input) {
        using Motion = StagePeripheralInput::Motion;
        const auto status = input.motion_status();
        bool motion = input.motion_requested();
        ImGui::BeginDisabled(status == Motion::Unsupported);
        if (panel::toggle(::vv::ui::gamepad_motion(), &motion)) input.request_motion(motion);
        ImGui::EndDisabled();
        if (status == Motion::Unsupported) panel::hint(::vv::ui::gamepad_motion_unavailable());
        else if (motion && status == Motion::Waiting) panel::hint(::vv::ui::gamepad_motion_waiting());
        else if (motion && status == Motion::Failed) panel::hint(::vv::ui::gamepad_motion_failed());
        else panel::hint(::vv::ui::gamepad_motion_hint());
      }
      return false;
    }
    bool render = cursor.display;
    if (panel::toggle(::vv::ui::local_cursor(),&render)) {
      if (vibe_client_set_cursor_mode(client_, render) == 0) {
        cursor.display = render;
        prefs_.render_cursor = render;
        publish({{"renderCursor",render}});
      } else notice_ = ::vv::ui::cursor_rejected();
    }
    if (ImGui::IsItemHovered()) ImGui::SetTooltip(::vv::ui::cursor_hint());
    return panel::toggle(::vv::ui::lock_mouse(),&locked);
  }

  void StageControls::network_options() {
    if (panel::toggle(::vv::ui::warnings(), &prefs_.stream_warnings)) {
      if (!prefs_.stream_warnings) quality_ = 0;
      publish({{"streamWarnings", prefs_.stream_warnings}});
    }
    if (panel::toggle(::vv::ui::show_stats(),&prefs_.stats)) {
      publish({{"showStats",prefs_.stats}});
      if (!prefs_.stats && (debug_ || debug_pending_)) toggle_probe(false);
      stats_[0] = 0;
    }
    if (prefs_.stats || debug_log_.active()) {
      ImGui::BeginDisabled(debugging_.valid());
      bool desired = debug_ || (debug_pending_ && debugging_.valid());
      if (panel::toggle(::vv::ui::network_debug(),&desired)) toggle_probe(desired);
      ImGui::EndDisabled();
      if (ImGui::IsItemHovered()) ImGui::SetTooltip(::vv::ui::probe_hint());
    }
    debug_log_.copy_button(notice_);
  }

  void StageControls::transfer_options() {
    const float width=(ImGui::GetContentRegionAvail().x-ImGui::GetStyle().ItemSpacing.x)*.5f;
    ImGui::BeginDisabled(!client_ || picker_.busy());
    if (ImGui::Button(::vv::ui::send_files(),{width,0})) ImGui::OpenPopup("##pick_upload");
    if (ImGui::BeginPopup("##pick_upload")) {
      if (ImGui::Selectable(::vv::ui::choose_files()) && !picker_.open(false)) notice_=::vv::ui::send_failed();
      if (ImGui::Selectable(::vv::ui::choose_folder()) && !picker_.open(true)) notice_=::vv::ui::send_failed();
      ImGui::EndPopup();
    }
    ImGui::EndDisabled();
    ImGui::SameLine();
    remote_files_.show(client_, prefs_.download_dir,width);
    if (panel::toggle(::vv::ui::drag_drop(), &prefs_.file_drop))
      publish({{"dragDropTransfer", prefs_.file_drop}});
    if (prefs_.file_drop) panel::hint(::vv::ui::drop_hint());
#if defined(_WIN32) || defined(__APPLE__) || defined(VIBE_HAS_XCB_CLIPBOARD)
    bool active = clipboard_.enabled();
    if (panel::toggle(::vv::ui::clipboard(),&active)) {
      clipboard_pending_ = active;
      clipboard_.enable(active);
      if (!active) publish({{"autoSyncClipboard",false}});
    }
    if (ImGui::Button(::vv::ui::send_text())) clipboard_.transfer(true);
    next_control(::vv::ui::get_text());
    if (ImGui::Button(::vv::ui::get_text())) clipboard_.transfer(false);
    switch (clipboard_.result()) {
      case 1: ImGui::TextDisabled(::vv::ui::text_sent()); break;
      case 2: ImGui::TextDisabled(::vv::ui::text_copied()); break;
      case -1: ImGui::TextDisabled(::vv::ui::subscribe_failed()); break;
      case -2: ImGui::TextDisabled(::vv::ui::clipboard_empty()); break;
    }
#elif !defined(__linux__)
    // Linux requires the XCB metadata checks even for an explicit transfer.
    if (ImGui::Button(::vv::ui::send_clipboard())) {
      if (auto *text = SDL_GetClipboardText()) {
        if (*text) (void)clipboard_.send_text_async(text);
        SDL_free(text);
      }
    }
#endif
  }

  void StageControls::draw_notice() const {
    if (!notice_.empty()) ImGui::TextWrapped("%s",notice_.c_str());
  }

  void StageControls::video_controls(HudTelemetryModel &tm, uint32_t w, uint32_t h, const std::function<void()> &applied) {
    const int tier = route_cost_to_tier(route_);
    const char *res_field = tier == kRouteTierRelay ? "relayResolution"
      : (tier == kRouteTierP2p ? "p2pResolution" : "resolution");
    const char *fps_field = tier == kRouteTierRelay ? "relayFps"
      : (tier == kRouteTierP2p ? "p2pFps" : "fps");
    const char *br_field = tier == kRouteTierRelay ? "relayBitrateKbps"
      : (tier == kRouteTierP2p ? "p2pBitrateKbps" : "bitrateKbps");
    const unsigned hw = (host_mode_ >> 32) & 65535, hh = (host_mode_ >> 16) & 65535, rate = host_mode_ & 65535;
    auto resolve_res_dims = [&](const std::string &choice, uint32_t &out_w, uint32_t &out_h) -> bool {
      const std::string &eff = (choice.empty() || choice == "lan") ? prefs_.resolution : choice;
      if (eff == "host") { out_w = hw; out_h = hh; }
      else if (eff == "native") { out_w = w; out_h = h; }
      else if (!parse_w_x_h(eff, out_w, out_h)) return false;
      return out_w >= 320 && out_w <= 4096 && out_h >= 240 && out_h <= 4096;
    };
    auto resolve_fps_x100 = [&](int choice) -> uint32_t {
      const int eff = choice < 0 ? prefs_.lan_fps : choice;
      if (eff == 0) return (rate >= 1500 && rate <= 24000) ? rate : tm.fps_x100;
      return static_cast<uint32_t>(std::clamp(eff * 100, 1500, 24000));
    };
    auto change = [&](uint32_t width, uint32_t height, uint32_t fps, uint32_t kbps, const nlohmann::json &patch) {
      if (transport_.reconfigure_live_video(width, height, fps, kbps, tm.hdr10_active) != 0) {
        bitrate_ = int(tm.bitrate_kbps);
        notice_ = ::vv::ui::change_rejected();
        return false;
      }
      if (tm.width != width || tm.height != height) output_changed();
      tm.width = width; tm.height = height; tm.fps_x100 = fps; tm.bitrate_kbps = kbps;
      bitrate_ = int(kbps);
      publish(patch);
      notice_.clear();
      applied();
      return true;
    };

    ImGui::BeginDisabled(experiments_busy());
    const std::string &cur_res_raw = prefs_.raw_resolution_for_tier(tier);
    std::string res_preview = (tier != kRouteTierLan && (cur_res_raw.empty() || cur_res_raw == "lan"))
      ? ::vv::ui::follow_lan()
      : (cur_res_raw == "host" ? ::vv::ui::follow_host()
         : (cur_res_raw == "native" ? ::vv::ui::local()
            : std::to_string(tm.width) + "Ã—" + std::to_string(tm.height)));
    const auto field_w = std::min(ImGui::GetContentRegionAvail().x * .57f, 14.f * ImGui::GetFontSize());
    auto set_res_choice = [&](const char *key, uint32_t width, uint32_t height) {
      if (!change(width & ~1U, height & ~1U, tm.fps_x100, tm.bitrate_kbps, {{res_field, key}})) return;
      if (tier == kRouteTierRelay) prefs_.relay_resolution = key;
      else if (tier == kRouteTierP2p) prefs_.p2p_resolution = key;
      else prefs_.resolution = key;
    };
    // Existing profiles may have an intentional fixed resolution. Let the user
    // opt in for this device/route without rewriting the global preference.
    if (w>=320 && h>=240 && w<=4096 && h<=4096 && (tm.width!=w || tm.height!=h)) {
      char match[112];
      std::snprintf(match,sizeof(match),"%s Â· %u Ã— %u",::vv::ui::match_local(),w,h);
      const auto label = ImGui::CalcTextSize(match).x + ImGui::GetStyle().FramePadding.x*2.f
          <= ImGui::GetContentRegionAvail().x ? match : ::vv::ui::match_local();
      if (ImGui::Button(label,{-1,0})) set_res_choice("native",w,h);
    }
    const auto area=ImGui::GetIO().DisplaySize;
    ImGui::SetNextWindowSizeConstraints({std::min(area.x*.91f,panel::dp(360)),0},
                                         {area.x*.94f,area.y*.86f});
    if (!ImGui::BeginPopup("##stream_edit")) {
      ImGui::EndDisabled();
      return;
    }
    ImGui::TextUnformatted(::vv::ui::session_profile());
    ImGui::Separator();
    ImGui::SetNextItemWidth(field_w);
    if (ImGui::BeginCombo(::vv::ui::resolution(), res_preview.c_str())) {
      if (tier != kRouteTierLan) {
        uint32_t lw = tm.width, lh = tm.height;
        const bool lan_ok = resolve_res_dims("lan", lw, lh);
        if (lan_ok && ImGui::Selectable(::vv::ui::follow_lan(), cur_res_raw.empty() || cur_res_raw == "lan")) {
          set_res_choice("lan", lw, lh);
        }
      }
      auto size = [&](const char *label, const char *key, uint32_t width, uint32_t height) {
        if (width < 320 || width > 4096 || height < 240 || height > 4096) return;
        if (ImGui::Selectable(label, cur_res_raw == key)) set_res_choice(key, width, height);
      };
      size(::vv::ui::follow_host(), "host", hw, hh);
      size(::vv::ui::match_local(), "native", w, h);
      size("1280 Ã— 720", "1280x720", 1280, 720);
      size("1920 Ã— 1080", "1920x1080", 1920, 1080);
      size("2560 Ã— 1440", "2560x1440", 2560, 1440);
      size("3840 Ã— 2160", "3840x2160", 3840, 2160);
      ImGui::EndCombo();
    }

    ImGui::SetNextItemWidth(field_w);
    const int cur_fps_raw = prefs_.raw_fps_for_tier(tier);
    std::string fps_preview = (tier != kRouteTierLan && cur_fps_raw < 0)
      ? ::vv::ui::follow_lan()
      : (cur_fps_raw == 0 ? ::vv::ui::follow_host() : std::to_string(tm.fps_x100 / 100) + " Hz");
    if (ImGui::BeginCombo(::vv::ui::fps(), fps_preview.c_str())) {
      if (tier != kRouteTierLan) {
        if (ImGui::Selectable(::vv::ui::follow_lan(), cur_fps_raw < 0)) {
          const uint32_t lfps = resolve_fps_x100(-1);
          if (change(tm.width, tm.height, lfps, tm.bitrate_kbps, {{fps_field, -1}})) {
            if (tier == kRouteTierRelay) prefs_.relay_fps = -1;
            else prefs_.p2p_fps = -1;
          }
        }
      }
      for (int hz : {0, 30, 60, 90, 120, 144, 165, 240}) {
        if (!hz && (rate < 1500 || rate > 24000)) continue;
        const std::string lbl = hz ? (std::to_string(hz) + " Hz") : std::string(::vv::ui::follow_host());
        if (ImGui::Selectable(lbl.c_str(), cur_fps_raw == hz)) {
          const uint32_t tfps = hz ? static_cast<uint32_t>(hz * 100) : rate;
          if (change(tm.width, tm.height, tfps, tm.bitrate_kbps, {{fps_field, hz}})) {
            if (tier == kRouteTierRelay) prefs_.relay_fps = hz;
            else if (tier == kRouteTierP2p) prefs_.p2p_fps = hz;
            else { prefs_.lan_fps = hz; prefs_.follow_rate = !hz; }
          }
        }
      }
      ImGui::EndCombo();
    }

    const int cur_br_raw = prefs_.raw_bitrate_for_tier(tier);
    const bool has_tier_br = (tier != kRouteTierLan && cur_br_raw >= 1500);
    const char *br_label = tier == kRouteTierLan ? ::vv::ui::bitrate()
      : (has_tier_br
         ? (tier == kRouteTierRelay ? ::vv::ui::bitrate_relay() : ::vv::ui::bitrate_p2p())
         : ::vv::ui::bitrate_lan_shared());
    ImGui::TextWrapped("%s", br_label);
    ImGui::SetNextItemWidth(field_w);
    float mbps = bitrate_ / 1000.f;
    ImGui::InputFloat("##tier_bitrate", &mbps, 1, 10, "%.2f");
    bool enter = ImGui::IsItemFocused() && ImGui::IsKeyPressed(ImGuiKey_Enter);
    if (std::isfinite(mbps)) bitrate_ = int(std::lround(std::clamp(mbps, 1.5f, 250.f) * 1000.f));
    next_control(::vv::ui::apply_bitrate());
    const bool should_apply_br = (ImGui::Button(::vv::ui::apply_bitrate()) || enter)
      && (int(tm.bitrate_kbps) != bitrate_ || (tier != kRouteTierLan && !has_tier_br));
    if (should_apply_br && change(tm.width, tm.height, tm.fps_x100, uint32_t(bitrate_), {{br_field, bitrate_}})) {
      if (tier == kRouteTierRelay) prefs_.relay_bitrate_kbps = bitrate_;
      else if (tier == kRouteTierP2p) prefs_.p2p_bitrate_kbps = bitrate_;
      else prefs_.lan_bitrate_kbps = bitrate_;
    }
    if (tier != kRouteTierLan && has_tier_br) {
      char follow_btn[64] {};
      std::snprintf(follow_btn, sizeof(follow_btn), ::vv::ui::follow_lan_bitrate(),
                    std::max(1, prefs_.lan_bitrate_kbps / 1000));
      next_control(follow_btn);
      if (ImGui::Button(follow_btn) &&
          change(tm.width, tm.height, tm.fps_x100, uint32_t(prefs_.lan_bitrate_kbps), {{br_field, 0}})) {
        if (tier == kRouteTierRelay) prefs_.relay_bitrate_kbps = 0;
        else prefs_.p2p_bitrate_kbps = 0;
      }
    }
    if (ImGui::Button(::vv::ui::close(),{-1,0})) ImGui::CloseCurrentPopup();
    ImGui::EndPopup();
    ImGui::EndDisabled();
  }
} // namespace vibe::stage
#endif
