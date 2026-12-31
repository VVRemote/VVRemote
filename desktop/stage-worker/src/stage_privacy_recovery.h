#pragma once

#include "../../../server/Vibepollo/src/vibe_quic/vibe_quic_ffi.h"
#include <algorithm>
#include <chrono>
#include <cstdint>
#include <future>

#if defined(VIBE_HAS_DEAR_IMGUI) && defined(VIBE_WITH_VSP_QUIC_FFI) && defined(VIBE_HAS_SDL2)
#include "stage_controls.h"
#include "ui_messages.h"
#include <imgui.h>
#include <SDL.h>
#endif

namespace vibe::stage {
  class StartupPrivacyConsent {
    uint64_t offered_ = 0;
    bool confirming_ = false;

  public:
    static bool eligible(uint64_t client, uint64_t host, bool waiting, bool blocked) {
      return client && waiting && !blocked && (host & VSP_HOST_PRIVACY_LOCKED) &&
             !(host & VSP_HOST_PRIVACY_UNSUPPORTED);
    }

    bool update(uint64_t client, uint64_t host, bool waiting, bool blocked) {
      const auto next = eligible(client, host, waiting, blocked) ? client : 0;
      if (next == offered_) return false;
      offered_ = next;
      confirming_ = false;
      return true;
    }

    bool visible() const { return offered_ != 0; }
    bool confirming() const { return confirming_; }
    void ask() { confirming_ = visible(); }
    void cancel() { confirming_ = false; }
    bool confirm(uint64_t client) {
      const bool accepted = confirming_ && client && client == offered_;
      confirming_ = false;
      return accepted;
    }
  };

#if defined(VIBE_HAS_DEAR_IMGUI) && defined(VIBE_WITH_VSP_QUIC_FFI) && defined(VIBE_HAS_SDL2)
  class StagePrivacyRecovery {
    using Time = std::chrono::steady_clock::time_point;
    StartupPrivacyConsent consent_;
    std::future<bool> reply_;
    uint64_t request_ = 0;
    bool failed_ = false, dirty_ = false, restore_relative_ = false, waiting_for_windows_ = false;

    static bool blocked(uint64_t handle) {
      const auto route = vibe_client_active_route_cost(handle);
      return !SDL_GetKeyboardFocus() || route < 0 || route >= 3;
    }

  public:
    bool visible() const { return consent_.visible(); }

    bool tick(StageControls &controls, uint64_t client, bool waiting, bool unavailable,
              Time now, Time &deadline, Time &retry_at, unsigned &retries) {
      if (!waiting && !visible() && !reply_.valid()) return false;
      bool changed = dirty_;
      dirty_ = false;
      // Merely showing the action does not extend the first-frame timeout.
      if (consent_.confirming()) deadline = now + std::chrono::seconds(12);
      // StageControls::tick starts only after presentation, so read the
      // session-local display report here while waiting for the first image.
      const auto mode = client && waiting && !unavailable ? vibe_client_host_display_mode(client) : 0;
      waiting_for_windows_ = (mode & VSP_HOST_DISPLAY_WAIT) != 0;
      if (waiting && !unavailable && !consent_.confirming())
        controls.display_transition.update_wait(mode, now, deadline, retry_at, retries);
      const bool allowed = client && waiting && !unavailable && !blocked(client);
      if (consent_.update(client, allowed ? mode : 0, waiting, !allowed)) {
        failed_ = false;
        changed = true;
        if (visible()) {
          restore_relative_ = restore_relative_ || SDL_GetRelativeMouseMode() == SDL_TRUE;
          if (restore_relative_) SDL_SetRelativeMouseMode(SDL_FALSE);
          SDL_ShowCursor(SDL_ENABLE);
        } else if (restore_relative_) {
          if (!unavailable && SDL_GetKeyboardFocus()) SDL_SetRelativeMouseMode(SDL_TRUE);
          restore_relative_ = false;
        }
      }
      if (reply_.valid() && reply_.wait_for(std::chrono::seconds(0)) == std::future_status::ready) {
        const bool ok = reply_.get();
        if (client == request_) {
          failed_ = !ok;
          if (ok) controls.startup_privacy_released(client);
          deadline = now + std::chrono::seconds(12);
          retry_at = now + std::chrono::milliseconds(900);
          retries = 0;
        }
        changed = true;
      }
      return changed;
    }

    bool consume(const SDL_Event &ev, bool &quit) {
      if (!visible() || ev.type == SDL_WINDOWEVENT || ev.type == SDL_QUIT) return false;
      if ((ev.type == SDL_DROPFILE || ev.type == SDL_DROPTEXT) && ev.drop.file) SDL_free(ev.drop.file);
      if (ev.type == SDL_KEYDOWN && !ev.key.repeat) {
        if (ev.key.keysym.sym == SDLK_ESCAPE) {
          if (consent_.confirming()) consent_.cancel();
          else quit = true;
        }
        constexpr int mods[] = {KMOD_CTRL, KMOD_ALT, KMOD_SHIFT};
        const auto held = ev.key.keysym.mod;
        if (ev.key.keysym.sym == SDLK_q && (held & mods[0]) && (held & mods[1]) && (held & mods[2])) quit = true;
      }
      return true;
    }

    bool draw(uint64_t client, int width, int height, float scale) {
      namespace ui = ::vv::ui;
      bool quit = false;
      ImGui::SetNextWindowPos({width * .5f, height * .5f}, ImGuiCond_Always, {.5f, .5f});
      ImGui::SetNextWindowSize({std::min(width * .94f, 510.f * scale), 0}, ImGuiCond_Always);
      ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(20.f * scale, 18.f * scale));
      if (ImGui::Begin("##startup-privacy", nullptr, ImGuiWindowFlags_AlwaysAutoResize |
                       ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoSavedSettings)) {
        if (reply_.valid()) {
          ImGui::TextWrapped("%s", ui::privacy_releasing());
        } else if (!consent_.confirming()) {
          ImGui::TextWrapped("%s", failed_ ? ui::privacy_release_failed() : ui::privacy_first_frame());
          if (waiting_for_windows_) ImGui::TextWrapped("%s", ui::waiting_for_windows());
          ImGui::Spacing();
          if (ImGui::Button(ui::privacy_release(), {-1, 0})) {
            consent_.ask();
            dirty_ = true;
          }
          quit = ImGui::Button(ui::disconnect(), {-1, 0});
        } else {
          ImGui::TextWrapped("%s", ui::privacy_release_warning());
          ImGui::Spacing();
          if (ImGui::Button(ui::cancel(), {-1, 0})) {
            consent_.cancel();
            dirty_ = true;
          }
          if (ImGui::Button(ui::privacy_release_confirm(), {-1, 0}) &&
              consent_.confirm(client) && !blocked(client)) {
            dirty_ = true;
            request_ = client;
            reply_ = std::async(std::launch::async, [client]() {
              const auto route = vibe_client_active_route_cost(client);
              if (!StartupPrivacyConsent::eligible(client, vibe_client_host_display_mode(client),
                    true, route < 0 || route >= 3)) return false;
              if (vibe_client_set_privacy_screen(client, false, false) != 0) return false;
              (void)vibe_client_request_video_repair(client);
              return true;
            });
          }
        }
      }
      ImGui::End();
      ImGui::PopStyleVar();
      return quit;
    }
  };
#endif
}
