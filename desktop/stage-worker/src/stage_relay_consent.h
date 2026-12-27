#pragma once
#include "ui_messages.h"
#include "vsp_stream_transport.h"

#include <algorithm>
#include <chrono>
#include <future>
#include <nlohmann/json.hpp>
#include <string>

#if defined(VIBE_HAS_SDL2)
  #include <SDL.h>
#endif
#if defined(VIBE_HAS_DEAR_IMGUI)
  #include <imgui.h>
#endif

namespace vibe::stage {
  class StageRelayConsent {
    using Clock = std::chrono::steady_clock;
    using Time = Clock::time_point;
    Time poll_at_ {}, observed_ {};
    uint64_t handle_ = 0, requested_ = 0;
    bool eligible_ = false, showing_ = false, waiting_ = false, failed_ = false;
    bool requested_grant_ = false, restore_lock_ = false;
    std::future<bool> reply_;

#if defined(VIBE_HAS_DEAR_IMGUI) && defined(VIBE_WITH_VSP_QUIC_FFI)
    void request(bool allow, bool waiting, uint32_t cap) {
      if (!handle_ || reply_.valid()) {
        return;
      }
      failed_ = false;
      requested_ = handle_;
      requested_grant_ = allow;
      reply_ = std::async(std::launch::async, [h = handle_, cap, allow, waiting] {
        if (waiting && vibe_client_active_route_cost(h) != 3) {
          return false;
        }
        uint32_t effective = 0;
        if (vibe_client_set_relay_policy(h, allow ? 1U : 0U, cap, &effective) != 0) {
          return false;
        }
        if (waiting && allow) {
          (void) vibe_client_request_video_repair(h);
        }
        return true;
      });
    }
#endif

  public:
    explicit StageRelayConsent(const std::string &settings) {
      if (!settings.empty()) {
        const auto cfg = nlohmann::json::parse(settings, nullptr, false);
        eligible_ = cfg.is_object() && !cfg.value("strict_p2p_only", true);
      }
    }

    bool visible() const {
      return showing_;
    }

    void defer_timeout(Time now, Time &deadline, Time &retry, unsigned &repairs) const {
      deadline = now + std::chrono::seconds(12);
      retry = now + std::chrono::milliseconds(900);
      repairs = 0;
    }

#if defined(VIBE_HAS_SDL2)
    bool consume(const SDL_Event &ev, bool &quit) const {
      if (!showing_ || ev.type == SDL_WINDOWEVENT || ev.type == SDL_QUIT) {
        return false;
      }
      if ((ev.type == SDL_DROPFILE || ev.type == SDL_DROPTEXT) && ev.drop.file) {
        SDL_free(ev.drop.file);
      }
      if (ev.type == SDL_KEYDOWN && ev.key.keysym.sym == SDLK_ESCAPE) {
        quit = true;
      }
      return true;
    }

    void release_cursor(bool &locked) {
      restore_lock_ = locked;
      if (locked) {
        SDL_SetRelativeMouseMode(SDL_FALSE);
      }
      locked = false;
      SDL_ShowCursor(SDL_ENABLE);
    }

    void restore_cursor(bool &locked) {
      if (restore_lock_ && SDL_GetKeyboardFocus()) {
        locked = SDL_SetRelativeMouseMode(SDL_TRUE) == 0;
      }
      restore_lock_ = false;
    }
#endif

    bool tick(VspStreamTransport &transport, Time now, bool reconnecting) {
#if defined(VIBE_HAS_DEAR_IMGUI) && defined(VIBE_WITH_VSP_QUIC_FFI)
      if (!eligible_) {
        return false;
      }
      bool changed = false;
      const auto handle = reconnecting ? 0 : transport.raw_client_handle();
      if (handle != handle_) {
        handle_ = handle;
        poll_at_ = observed_ = {};
        changed = showing_;
        showing_ = waiting_ = failed_ = false;
      }
      if (reply_.valid() && reply_.wait_for(std::chrono::seconds(0)) == std::future_status::ready) {
        const bool granted = reply_.get();
        if (handle && handle == requested_) {
          if (granted) {
            transport.set_relay_grant(requested_grant_);
          }
          failed_ = !granted;
          changed = true;
          poll_at_ = {};
        }
      }
      if (!handle || now < poll_at_) {
        return changed;
      }
      poll_at_ = now + std::chrono::milliseconds(200);
      if (vibe_client_active_route_cost(handle) != 3) {
        changed |= showing_;
        observed_ = {};
        if (showing_) {
          failed_ = false;
        }
        showing_ = waiting_ = false;
      } else if (observed_ == Time {}) {
        observed_ = now;
      } else if (!showing_ && now - observed_ >= std::chrono::milliseconds(300)) {
        showing_ = changed = true;
      }
      return changed;
#else
      (void) transport;
      (void) now;
      (void) reconnecting;
      return false;
#endif
    }

#if defined(VIBE_HAS_DEAR_IMGUI) && defined(VIBE_WITH_VSP_QUIC_FFI)
    void draw_setting(const VspStreamTransport &transport, uint32_t cap) {
      if (!eligible_ || !handle_ || showing_) {
        return;
      }
      bool allowed = transport.relay_granted();
      ImGui::BeginDisabled(reply_.valid());
      if (ImGui::Checkbox(::vv::ui::relay_allow_session(), &allowed)) {
        request(allowed, false, cap);
      }
      ImGui::EndDisabled();
      if (failed_) {
        ImGui::TextWrapped("%s", ::vv::ui::relay_choice_failed());
      }
    }
#endif

    bool draw(int width, int height, float scale, uint32_t cap) {
#if defined(VIBE_HAS_DEAR_IMGUI) && defined(VIBE_WITH_VSP_QUIC_FFI)
      if (!showing_) {
        return false;
      }
      using namespace ::vv::ui;
      bool quit = false;
      ImGui::SetNextWindowPos(ImVec2(width * 0.5f, height * 0.5f), ImGuiCond_Always, ImVec2(.5f, .5f));
      ImGui::SetNextWindowSize(ImVec2(std::min(width * .94f, 510.f * scale), 0), ImGuiCond_Always);
      ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(20.f * scale, 18.f * scale));
      if (ImGui::Begin("##relay-consent", nullptr, ImGuiWindowFlags_AlwaysAutoResize | ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoSavedSettings)) {
        ImGui::TextUnformatted(relay_choice_title());
        ImGui::Spacing();
        ImGui::TextWrapped("%s", failed_ ? relay_choice_failed() : waiting_ ? relay_choice_waiting() :
                                                                              relay_choice_body());
        ImGui::Spacing();
        ImGui::BeginDisabled(reply_.valid());
        if (ImGui::Button(relay_choice_once(), ImVec2(-1, 0))) {
          request(true, true, cap);
        }
        ImGui::EndDisabled();
        ImGui::BeginDisabled(waiting_);
        if (ImGui::Button(relay_choice_wait(), ImVec2(ImGui::GetContentRegionAvail().x * .58f, 0))) {
          waiting_ = true;
          failed_ = false;
        }
        ImGui::EndDisabled();
        ImGui::SameLine();
        quit = ImGui::Button(::vv::ui::disconnect(), ImVec2(-1, 0));
      }
      ImGui::End();
      ImGui::PopStyleVar();
      return quit;
#else
      (void) width;
      (void) height;
      (void) scale;
      (void) cap;
      return false;
#endif
    }
  };
}  // namespace vibe::stage
