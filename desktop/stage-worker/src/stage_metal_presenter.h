#pragma once

#if defined(__APPLE__) && defined(VIBE_HAS_SDL2) && defined(VIBE_HAS_FFMPEG)
  #include "desktop_update.h"
  #include "frame_budget.h"
  #include "stage_ffmpeg_decoder.h"

  #include <SDL.h>

namespace vibe::stage {
  void mac_display_pixels(uint32_t display_index, uint32_t &w, uint32_t &h);
  bool mac_dark_appearance();
  bool mac_edr_capable(uint32_t display_index);
  std::string mac_cjk_font();

  // SDL handles events and window lifetime. Video, overlays and the ImGui
  // controls share a single drawable and a single Metal command buffer.
  class MetalPresenter {
    struct Impl;
    std::unique_ptr<Impl> impl_;

  public:
    MetalPresenter();
    ~MetalPresenter();
    MetalPresenter(const MetalPresenter &) = delete;
    MetalPresenter &operator=(const MetalPresenter &) = delete;

    enum class Result {
      Ready,
      Busy,
      Failed
    };
    bool open(SDL_Window *window);
    Result draw(const DecodedVideoSurface *surface, const SDL_Rect &dst, std::span<const video::PatchMove> moves);
    void new_hud_frame();
    void draw_hud();
    bool upload_overlay(std::shared_ptr<void> &out, const uint8_t *bgra, unsigned w, unsigned h);
    Result present(const video::FrameDeadline *deadline, video::FrameDeadline::Time &admission);
  };
}  // namespace vibe::stage
#endif
