#pragma once
#if defined(VIBE_WITH_VSP_QUIC_FFI) && defined(VIBE_HAS_DEAR_IMGUI)
  #include "src/vibe_quic/vibe_quic_ffi.h"
  #include "ui_messages.h"

  #include <imgui.h>
  #include <iostream>
  #include <memory>
  #include <nlohmann/json.hpp>
  #include <SDL.h>
  #include <string>

namespace vibe::stage {
  class StageDebugLog {
    uint64_t handle_ = 0;
    std::string last_;
    bool active_ = false;

    using Text = std::unique_ptr<char, decltype(&vibe_free_string)>;

  public:
    bool active() const {
      return active_;
    }

    bool sample(uint64_t handle) {
      if (handle_ != handle) {
        handle_ = handle;
        last_.clear();
        active_ = false;
      }
      const bool before = active_;
      Text raw(handle ? vibe_client_network_debug_json(handle, 0) : nullptr, &vibe_free_string);
      active_ = raw && raw.get()[0];
      if (active_ && last_ != raw.get()) {
        auto row = nlohmann::json::parse(raw.get(), nullptr, false);
        if (row.is_object()) {
          last_ = raw.get();
          std::cout << nlohmann::json {{"event", "NETWORK_DEBUG"}, {"duplex", row}}.dump()
                    << '\n'
                    << std::flush;
        }
      }
      return before != active_;
    }

    void copy_button(std::string &feedback) const {
      if (last_.empty() || !handle_) {
        return;
      }
      if (ImGui::Button(::vv::ui::copy_network_report())) {
        Text log(vibe_client_network_debug_json(handle_, 1), &vibe_free_string);
        feedback = log && log.get()[0] && SDL_SetClipboardText(log.get()) == 0 ? ::vv::ui::copied_network_report() : ::vv::ui::probe_failed();
      }
    }
  };
}  // namespace vibe::stage
#endif
