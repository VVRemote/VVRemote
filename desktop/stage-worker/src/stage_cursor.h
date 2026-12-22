#pragma once
#include "resize_arrow.h"
#include "stage_video_output.h"
#include "src/vibe_quic/vibe_quic_ffi.h"
#include <imgui.h>
#include <array>
#include <vector>

namespace vibe::stage {
  class StageCursor {
    std::array<int32_t, 11> m_ {};
    std::vector<uint8_t> pixels_ = std::vector<uint8_t>(256 * 256 * 4);
    bool custom_ = false;
    bool in_view_ = true;
    bool hide_system_ = false;
  public:
    bool display = true;
    bool visible() const { return display && in_view_ && m_[2] && m_[1] != 10; }
    void reset() { custom_ = false; m_ = {}; }
    void release() {
      if (hide_system_) SDL_ShowCursor(SDL_ENABLE);
      hide_system_ = false;
    }

    bool update(uint64_t client, StageVideoOutput &output, bool controls, bool locked, SDL_Window *window,
                const SDL_Rect &dst) {
      bool changed = false;
      std::array<int32_t,11> meta {};
      for (int i=0; i<32 && client; ++i) {
        auto bytes = vibe_client_take_cursor(client, meta.data(), pixels_.data(), pixels_.size());
        if (bytes < 0) break;
        if (meta[0] != 0) continue;
        const bool same = custom_ && meta[1] == 11 && (meta[7] || meta[8]) &&
            m_[5] == meta[5] && m_[6] == meta[6] && m_[7] == meta[7] && m_[8] == meta[8];
        if (!same) {
          custom_ = bytes > 0 && meta[1] == 11 && bytes == meta[5] * meta[6] * 4 &&
              output.upload_cursor(meta[5],meta[6],pixels_.data());
        }
        if (meta[9] < 0 || meta[10] < 0) { meta[9] = m_[9]; meta[10] = m_[10]; }
        m_ = meta;
        changed = true;
      }
      int x = 0, y = 0;
      SDL_GetMouseState(&x, &y);
      bool over = SDL_GetMouseFocus() == window && x >= dst.x && y >= dst.y &&
                  x < dst.x+dst.w && y < dst.y+dst.h;
      // A mouse on the PC can move the remote pointer even if the viewer
      // has no mouse or its native cursor is on another monitor.
      bool in_view = !controls;
      if (in_view != in_view_) { in_view_ = in_view; changed = true; }
      bool hide = in_view && (locked || over) && (!display || m_[1] > 0);
      if (hide != hide_system_) {
        SDL_ShowCursor(hide ? SDL_DISABLE : SDL_ENABLE);
        hide_system_ = hide;
      }
      return changed && display;
    }

    void draw(StageVideoOutput &output, const SDL_Rect &r, float scale, unsigned image_w, unsigned image_h) const {
      if (!visible()) return;
      auto list = ImGui::GetBackgroundDrawList();
      list->PushClipRect(ImVec2(float(r.x),float(r.y)),ImVec2(float(r.x+r.w),float(r.y+r.h)),true);
      const float x = std::round(r.x + (r.w-1) * (m_[9]/65535.f));
      const float y = std::round(r.y + (r.h-1) * (m_[10]/65535.f));
      const auto p = [&](float dx,float dy){ return ImVec2(x+dx*scale,y+dy*scale); };
      if (custom_) {
        const float video_scale = image_w && image_h ?
          std::min(float(r.w)/image_w,float(r.h)/image_h) : 1.f;
        if (output.draw_cursor(x-m_[3]*video_scale, y-m_[4]*video_scale, video_scale)) {
          list->PopClipRect();
          return;
        }
      }
      {
        constexpr auto ink = IM_COL32(12,23,34,255);
        constexpr auto white = IM_COL32(255,255,255,255);
        const auto line = [&](float a,float b,float c,float d) {
          list->AddLine(p(a,b),p(c,d),ink,4.0f*scale);
          list->AddLine(p(a,b),p(c,d),white,1.7f*scale);
        };
        switch (m_[1]) {
          case 2:
            line(0,-9,0,9); line(-4,-9,4,-9); line(-4,9,4,9); break;
          case 3:
            list->AddRectFilled(p(-4,6),p(10,20),ink,4*scale);
            list->AddRectFilled(p(-3,7),p(9,19),white,4*scale);
            line(0,0,0,13); line(-7,9,-3,16); break;
          case 4: line(-10,0,10,0); line(0,-10,0,10); break;
          case 5: case 6: case 7: case 8: {
            const float zoom = image_w && image_h ?
              std::min(float(r.w)/image_w,float(r.h)/image_h) : 1.f;
            const int pixels = int(std::round(m_[5] > 0 ? m_[5]*zoom : 32*scale));
            const cursor::ResizeArrow arrow(std::clamp(pixels,20,512),m_[1] >= 7);
            const auto axis = cursor::ResizeArrow::direction(m_[1]);
            const auto fill = [&](const auto &shape, ImU32 color) {
              ImVec2 points[10];
              int i = 0;
              for (auto q : shape.polygon())
                points[i++] = ImVec2(x + axis.x*q.x - axis.y*q.y, y + axis.y*q.x + axis.x*q.y);
              list->AddConcavePolyFilled(points,10,color);
            };
            fill(arrow.outer,IM_COL32(16,16,16,255));
            fill(arrow.inner,white);
            break;
          }
          case 9:
            list->AddCircle(p(0,0),8*scale,ink,20,5*scale);
            list->AddCircle(p(0,0),8*scale,white,20,2*scale); line(0,0,0,-5); line(0,0,4,1); break;
          default: {
            // A continuous outline keeps the anti-aliased shaft and tip joined.
            const ImVec2 outer[] {p(0,0),p(16.1f,13),p(9.7f,13),p(12.9f,20.3f),
                                  p(8.1f,22.4f),p(4.8f,15.1f),p(0,19.6f)};
            const ImVec2 inner[] {p(1.3f,2.7f),p(12.4f,11.7f),p(7.7f,11.7f),p(11.2f,19.6f),
                                  p(8.7f,20.7f),p(5.2f,12.9f),p(1.3f,16.6f)};
            list->AddConcavePolyFilled(outer,7,ink);
            list->AddConcavePolyFilled(inner,7,white);
            break;
          }
        }
      }
      list->PopClipRect();
    }
  };
}
