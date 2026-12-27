#pragma once
#include "ui_messages.h"
#include <algorithm>
#include <chrono>
#include <cstdint>
#include <future>

#if defined(VIBE_WITH_VSP_QUIC_FFI)
#include "vsp_stream_transport.h"
#endif
#if defined(VIBE_HAS_DEAR_IMGUI)
#include <imgui.h>
#endif

namespace vibe::stage {

  /**
   * Pure state machine for confirmed pre-first-frame startup privacy recovery.
   *
   * Matches Android's GamePrivacyRecovery semantics:
   * - Merely offering the recovery action never extends connect_deadline.
   * - Opening the confirmation dialog or executing recovery holds connect_deadline.
   * - Successful recovery renews the first-frame timeout window and clears startup privacy.
   */
  class StagePrivacyRecoveryState {
    bool confirming_ = false;
    bool in_flight_ = false;
    bool failed_ = false;
    bool recovered_ = false;

   public:
    bool confirming() const noexcept { return confirming_; }
    bool in_flight() const noexcept { return in_flight_; }
    bool failed() const noexcept { return failed_; }
    bool recovered() const noexcept { return recovered_; }

    bool can_offer(bool awaiting_picture, bool ready, bool reconnecting,
                   bool relay_visible, bool privacy_active,
                   bool display_controls_available) const noexcept {
      return awaiting_picture && !ready && !reconnecting && !relay_visible &&
             privacy_active && display_controls_available && !recovered_;
    }

    bool holding_timeout() const noexcept { return confirming_ || in_flight_; }

    void open_confirm() noexcept {
      if (in_flight_ || recovered_) return;
      confirming_ = true;
      failed_ = false;
    }

    void cancel_confirm() noexcept { confirming_ = false; }

    bool begin_release() noexcept {
      if (in_flight_ || recovered_) return false;
      confirming_ = false;
      in_flight_ = true;
      failed_ = false;
      return true;
    }

    bool finish_release(bool ok) noexcept {
      in_flight_ = false;
      failed_ = !ok;
      recovered_ = ok;
      return ok;
    }

    void reset() noexcept {
      confirming_ = false;
      in_flight_ = false;
      failed_ = false;
      recovered_ = false;
    }
  };

#if defined(VIBE_WITH_VSP_QUIC_FFI)
  class StagePrivacyRecovery {
    using Clock = std::chrono::steady_clock;
    using Time = Clock::time_point;
    StagePrivacyRecoveryState state_;
    uint64_t handle_ = 0, requested_ = 0;
    bool offered_ = false;
    std::future<bool> reply_;

    void start_release() {
      if (!handle_ || reply_.valid() || !state_.begin_release()) return;
      requested_ = handle_;
      reply_ = std::async(std::launch::async, [h = handle_] {
        if (vibe_client_set_privacy_screen(h, false, false) != 0) return false;
        (void)vibe_client_set_privacy_curtain(h, false);
        (void)vibe_client_request_video_repair(h);
        return true;
      });
    }

   public:
    bool active() const noexcept { return offered_ || state_.holding_timeout(); }
    bool holding_timeout() const noexcept { return state_.holding_timeout(); }

    template <typename OnCleared>
    bool tick(VspStreamTransport &transport, Time now, bool awaiting_picture, bool ready,
              bool reconnecting, bool relay_visible, bool privacy_active,
              bool display_controls_available, Time &connect_deadline,
              Time &retry_at, unsigned &first_frame_retries, OnCleared &&on_cleared) {
      bool changed = false;
      const uint64_t h = reconnecting ? 0U : transport.raw_client_handle();
      if (h != handle_ || ready) {
        handle_ = h;
        if (ready || !h) {
          changed |= active();
          state_.reset();
          offered_ = false;
        }
      }
      if (reply_.valid() && reply_.wait_for(std::chrono::seconds(0)) == std::future_status::ready) {
        const bool ok = reply_.get();
        if (handle_ && handle_ == requested_) {
          if (state_.finish_release(ok)) {
            connect_deadline = now + std::chrono::seconds(12);
            retry_at = now + std::chrono::milliseconds(900);
            first_frame_retries = 0;
            on_cleared();
          }
          changed = true;
        }
      }
      const bool next_offered = state_.can_offer(awaiting_picture, ready, reconnecting,
                                                 relay_visible, privacy_active,
                                                 display_controls_available);
      if (next_offered != offered_) {
        offered_ = next_offered;
        changed = true;
      }
      if (state_.holding_timeout()) {
        connect_deadline = std::max(connect_deadline, now + std::chrono::seconds(12));
      }
      return changed;
    }

#if defined(VIBE_HAS_DEAR_IMGUI)
    void draw(int width, int height, float scale) {
      if (!offered_ && !state_.holding_timeout()) return;
      using namespace ::vv::ui;
      if (state_.confirming()) {
        ImGui::SetNextWindowPos(ImVec2(width * 0.5f, height * 0.5f), ImGuiCond_Always, ImVec2(.5f, .5f));
        ImGui::SetNextWindowSize(ImVec2(std::min(width * .92f, 460.f * scale), 0), ImGuiCond_Always);
        ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(20.f * scale, 18.f * scale));
        if (ImGui::Begin("##privacy-recovery-confirm", nullptr, ImGuiWindowFlags_AlwaysAutoResize |
                         ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoSavedSettings)) {
          ImGui::TextUnformatted(privacy_recovery_title());
          ImGui::Spacing();
          ImGui::TextWrapped("%s", privacy_recovery_body());
          ImGui::Spacing();
          if (ImGui::Button(privacy_recovery_confirm(), ImVec2(-1, 0))) start_release();
          if (ImGui::Button(cancel(), ImVec2(-1, 0))) state_.cancel_confirm();
        }
        ImGui::End();
        ImGui::PopStyleVar();
        return;
      }
      ImGui::SetNextWindowPos(ImVec2(width * 0.5f, height * 0.5f + 78.f * scale), ImGuiCond_Always, ImVec2(.5f, 0.f));
      ImGui::SetNextWindowSize(ImVec2(std::min(width * .88f, 360.f * scale), 0), ImGuiCond_Always);
      ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(14.f * scale, 10.f * scale));
      if (ImGui::Begin("##privacy-recovery-action", nullptr, ImGuiWindowFlags_AlwaysAutoResize |
                       ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoSavedSettings)) {
        if (state_.in_flight()) {
          ImGui::TextWrapped("%s", privacy_recovery_busy());
        } else {
          if (state_.failed()) {
            ImGui::TextWrapped("%s", privacy_recovery_failed());
            ImGui::Spacing();
          }
          if (ImGui::Button(privacy_recovery_action(), ImVec2(-1, 0))) state_.open_confirm();
        }
      }
      ImGui::End();
      ImGui::PopStyleVar();
    }
#endif
  };
#endif

}  // namespace vibe::stage
