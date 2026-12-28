#pragma once
#if defined(VIBE_HAS_SDL2)

#include "d3d11_presenter.h"
#include "stage_metal_presenter.h"
#include "desktop_update.h"
#include "frame_budget.h"
#include <array>
#include <SDL.h>

namespace vibe::stage {

  class StageVideoOutput {
    SDL_Window *window_ = nullptr;
    SDL_Renderer *renderer_ = nullptr;
    SDL_Texture *texture_ = nullptr;
    uint32_t width_ = 0, height_ = 0;
    DecodedSurfaceFormat format_ = DecodedSurfaceFormat::None;
#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
    std::unique_ptr<D3D11Presenter> native_;
#elif defined(__APPLE__) && defined(VIBE_HAS_FFMPEG)
    std::unique_ptr<MetalPresenter> native_;
#endif
    bool open_sdl();
    bool upload(const DecodedVideoSurface &surface);
    bool draw_inverse(const DecodedVideoSurface &surface,const SDL_Rect &dst);
    std::vector<SDL_Vertex> mesh_;
    std::vector<int> indices_;
    SDL_Rect mesh_dst_ {};
    uint32_t mesh_w_ = 0, mesh_h_ = 0;
    bool hud_ready_ = false;
    bool yuv444_ = false;
    bool hdr10_ = false;
    bool patch_visible_ = false;
    struct PatchTexture {
      video::PatchRect geometry {};
      SDL_Texture *texture = nullptr;
#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
      Microsoft::WRL::ComPtr<ID3D11Texture2D> gpu;
      Microsoft::WRL::ComPtr<ID3D11ShaderResourceView> srv;
#elif defined(__APPLE__) && defined(VIBE_HAS_FFMPEG)
      std::shared_ptr<void> metal;
#endif
    };
    PatchTexture cursor_ {};
    std::vector<uint8_t> cursor_source_, cursor_filtered_;
    int cursor_w_ = 0, cursor_h_ = 0;
    bool cursor_dirty_ = false;
    std::vector<uint8_t> patch_data_;
    std::array<PatchTexture, video::max_patch_rects> patches_ {};
    std::array<video::PatchMove, video::max_patch_moves> moves_ {};
    unsigned patch_count_ = 0, move_count_ = 0;
    uint64_t patch_handle_ = 0;
    uint32_t patch_base_ = 0, patch_serial_ = 0;
    void confirm_patch() noexcept;
    bool upload_patch(PatchTexture &slot, const video::PatchRect &rect, const uint8_t *pixels);
  public:
    enum class Result { Ready, Busy, Failed };
    StageVideoOutput() = default;
    StageVideoOutput(const StageVideoOutput &) = delete;
    StageVideoOutput &operator=(const StageVideoOutput &) = delete;
    ~StageVideoOutput() { close(); }

    bool open(SDL_Window *window, StageFfmpegVideoDecoder &decoder,
              uint32_t video_width = 0, uint32_t video_height = 0, uint64_t plan = 0, bool hdr10 = false);
    bool restart_stream(StageFfmpegVideoDecoder &decoder, uint64_t plan);
    void close();
    void invalidate_hud_fonts();
    void new_hud_frame();
    void draw_hud();
    bool poll_patch(uint64_t handle, uint32_t base);
    void draw_patch(const SDL_Rect &dst) const;
    bool upload_cursor(int w, int h, const uint8_t *rgba);
    bool draw_cursor(float x, float y, float scale);
    void clear_patch() noexcept { patch_visible_ = false; move_count_ = patch_count_ = patch_serial_ = 0; }
    [[nodiscard]] bool has_patch() const noexcept { return patch_visible_; }
    Result draw(StageFfmpegVideoDecoder &decoder, const DecodedVideoSurface *surface,
                bool fresh, const SDL_Rect &dst);
    Result present(const video::FrameDeadline *deadline, video::FrameDeadline::Time &admission);
    [[nodiscard]] bool native() const noexcept;
  };

}  // namespace vibe::stage
#endif
