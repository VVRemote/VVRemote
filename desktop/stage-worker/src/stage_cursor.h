#pragma once
#include "resize_arrow.h"
#include "src/vibe_quic/vibe_quic_ffi.h"
#include "stage_video_output.h"

#include <array>
#include <imgui.h>
#include <vector>

namespace vibe::stage {
  class StageCursor {
    struct CachedShape {
      uint64_t hash = 0;
      int32_t w = 0, h = 0;
      std::vector<uint8_t> rgba;
    };

    static constexpr std::size_t kMaxCachedShapes = 32U;
    std::array<int32_t, 11> m_ {};
    std::vector<uint8_t> pixels_ = std::vector<uint8_t>(256 * 256 * 4);
    std::vector<CachedShape> shape_cache_;
    int resize_kind_ = 0, resize_pixels_ = 0;
    std::vector<uint8_t> resize_image_;
    bool custom_ = false;
    bool in_view_ = true;
    bool hide_system_ = false;

    static uint64_t meta_shape_hash(const std::array<int32_t, 11> &meta) noexcept {
      return (static_cast<uint64_t>(static_cast<uint32_t>(meta[8])) << 32U) |
             static_cast<uint64_t>(static_cast<uint32_t>(meta[7]));
    }

    void cache_custom_shape(uint64_t hash, int32_t w, int32_t h, const uint8_t *rgba, std::size_t len) {
      if (hash == 0U || w <= 0 || h <= 0 || rgba == nullptr || len != static_cast<std::size_t>(w * h * 4)) {
        return;
      }
      for (auto it = shape_cache_.begin(); it != shape_cache_.end(); ++it) {
        if (it->hash == hash) {
          CachedShape entry = std::move(*it);
          shape_cache_.erase(it);
          entry.w = w;
          entry.h = h;
          entry.rgba.assign(rgba, rgba + len);
          shape_cache_.push_back(std::move(entry));
          return;
        }
      }
      if (shape_cache_.size() >= kMaxCachedShapes) {
        shape_cache_.erase(shape_cache_.begin());
      }
      shape_cache_.push_back(CachedShape {hash, w, h, std::vector<uint8_t>(rgba, rgba + len)});
    }

    const CachedShape *lookup_custom_shape(uint64_t hash, int32_t w, int32_t h) {
      if (hash == 0U || w <= 0 || h <= 0) {
        return nullptr;
      }
      for (auto it = shape_cache_.begin(); it != shape_cache_.end(); ++it) {
        if (it->hash == hash && it->w == w && it->h == h &&
            it->rgba.size() == static_cast<std::size_t>(w * h * 4)) {
          CachedShape entry = std::move(*it);
          shape_cache_.erase(it);
          shape_cache_.push_back(std::move(entry));
          return &shape_cache_.back();
        }
      }
      return nullptr;
    }

  public:
    bool display = true;

    bool visible() const {
      return display && in_view_ && m_[2] && m_[1] != 10;
    }

    void reset() {
      custom_ = false;
      resize_kind_ = 0;
      m_ = {};
      shape_cache_.clear();
    }

    void release() {
      if (hide_system_) {
        SDL_ShowCursor(SDL_ENABLE);
      }
      hide_system_ = false;
    }

    bool update(uint64_t client, StageVideoOutput &output, bool controls, bool locked, SDL_Window *window, const SDL_Rect &dst) {
      bool changed = false;
      std::array<int32_t, 11> meta {};
      for (int i = 0; i < 32 && client; ++i) {
        auto bytes = vibe_client_take_cursor(client, meta.data(), pixels_.data(), pixels_.size());
        if (bytes < 0) {
          break;
        }
        if (meta[0] != 0) {
          continue;
        }
        const uint64_t shape_hash = meta_shape_hash(meta);
        const bool same = custom_ && meta[1] == 11 && shape_hash != 0U &&
                          m_[5] == meta[5] && m_[6] == meta[6] && m_[7] == meta[7] && m_[8] == meta[8];
        if (!same) {
          if (meta[1] == 11 && bytes > 0 && bytes == meta[5] * meta[6] * 4) {
            cache_custom_shape(shape_hash, meta[5], meta[6], pixels_.data(), static_cast<std::size_t>(bytes));
            custom_ = output.upload_cursor(meta[5], meta[6], pixels_.data());
          } else if (meta[1] == 11 && bytes == 0 && shape_hash != 0U) {
            const CachedShape *cached = lookup_custom_shape(shape_hash, meta[5], meta[6]);
            custom_ = cached != nullptr && output.upload_cursor(cached->w, cached->h, cached->rgba.data());
          } else {
            custom_ = false;
          }
          if (custom_) {
            resize_kind_ = 0;
          }
        }
        if (meta[9] < 0 || meta[10] < 0) {
          meta[9] = m_[9];
          meta[10] = m_[10];
        }
        m_ = meta;
        changed = true;
      }
      int x = 0, y = 0;
      SDL_GetMouseState(&x, &y);
      bool over = SDL_GetMouseFocus() == window && x >= dst.x && y >= dst.y &&
                  x < dst.x + dst.w && y < dst.y + dst.h;
      // A mouse on the PC can move the remote pointer even if the viewer
      // has no mouse or its native cursor is on another monitor.
      bool in_view = !controls;
      if (in_view != in_view_) {
        in_view_ = in_view;
        changed = true;
      }
      bool hide = in_view && (locked || over) && (!display || m_[1] > 0);
      if (hide != hide_system_) {
        SDL_ShowCursor(hide ? SDL_DISABLE : SDL_ENABLE);
        hide_system_ = hide;
      }
      return changed && display;
    }

    void draw(StageVideoOutput &output, const SDL_Rect &r, float scale, unsigned image_w, unsigned image_h) {
      if (!visible()) {
        return;
      }
      auto list = ImGui::GetBackgroundDrawList();
      list->PushClipRect(ImVec2(float(r.x), float(r.y)), ImVec2(float(r.x + r.w), float(r.y + r.h)), true);
      const auto fb = ImGui::GetIO().DisplayFramebufferScale;
      const float px = fb.x > 0 ? fb.x : 1.f, py = fb.y > 0 ? fb.y : 1.f;
      const float x = std::round((r.x + (r.w - 1) * (m_[9] / 65535.f)) * px) / px;
      const float y = std::round((r.y + (r.h - 1) * (m_[10] / 65535.f)) * py) / py;
      const float zoom = image_w && image_h ? std::min(float(r.w) / image_w, float(r.h) / image_h) : 1.f;
      if (custom_ && output.draw_cursor(x - m_[3] * zoom, y - m_[4] * zoom, zoom)) {
        list->PopClipRect();
        return;
      }
      if (m_[5] > 0 && m_[1] >= 1 && m_[1] <= 9) {
        scale = std::max(20.f / px, m_[5] * zoom) / 32.f;
      }
      const auto p = [&](float dx, float dy) {
        return ImVec2(x + dx * scale, y + dy * scale);
      };
      {
        constexpr auto ink = IM_COL32(12, 23, 34, 255);
        constexpr auto white = IM_COL32(255, 255, 255, 255);
        switch (m_[1]) {
          case 2:
          case 4:
            {
              const int stem = std::max(1, int(std::round(scale * px)));
              const int span = int(std::round((m_[1] == 2 ? 10 : 11) * scale * px));
              const int cap = int(std::round(4 * scale * px));
              const int lo = -stem / 2, hi = lo + stem;
              const auto bars = [&](int pad, ImU32 color) {
                const auto rect = [&](int l, int t, int r, int b) {
                  list->AddRectFilled({x + (l - pad) / px, y + (t - pad) / py}, {x + (r + pad) / px, y + (b + pad) / py}, color);
                };
                rect(lo, -span, hi, span);
                if (m_[1] == 2) {
                  rect(-cap, -span, cap, -span + stem);
                  rect(-cap, span - stem, cap, span);
                } else {
                  rect(-span, lo, span, hi);
                }
              };
              bars(std::max(1, int(std::round(scale * px * .57f))), white);
              bars(0, ink);
              break;
            }
          case 3:
            {
              const auto outline = [&]() {
                list->PathLineTo(p(-2, 11));
                list->PathLineTo(p(-2, 2));
                list->PathBezierCubicCurveTo(p(-2, -.6f), p(2, -.6f), p(2, 2));
                list->PathLineTo(p(2, 7));
                list->PathBezierCubicCurveTo(p(2.8f, 5.6f), p(5.4f, 5.8f), p(5.7f, 7.8f));
                list->PathBezierCubicCurveTo(p(7.2f, 6.5f), p(9.2f, 7.4f), p(9.4f, 9));
                list->PathBezierCubicCurveTo(p(11.6f, 8), p(13, 9.5f), p(13, 11.3f));
                list->PathLineTo(p(13, 14));
                list->PathBezierCubicCurveTo(p(13, 17.5f), p(11, 19), p(10.7f, 22));
                list->PathLineTo(p(-.2f, 22));
                list->PathBezierCubicCurveTo(p(-.7f, 19.7f), p(-5.5f, 15), p(-6.9f, 12.3f));
                list->PathBezierCubicCurveTo(p(-8.5f, 9.4f), p(-5.8f, 8.2f), p(-3.8f, 10.4f));
                list->PathLineTo(p(-2, 12.2f));
              };
              outline();
              list->PathFillConcave(white);
              outline();
              list->PathStroke(ink, ImDrawFlags_Closed, 1.35f * scale);
              list->AddLine(p(2, 7), p(2, 11.6f), ink, scale);
              list->AddLine(p(5.7f, 7.8f), p(5.7f, 12), ink, scale);
              list->AddLine(p(9.4f, 9), p(9.4f, 13), ink, scale);
              break;
            }
          case 5:
          case 6:
          case 7:
          case 8:
            {
              // Match the Android coverage mask at the final framebuffer size.
              const int side = std::clamp(int(std::round(32 * scale * px)), 20, 256);
              if (resize_kind_ != m_[1] || resize_pixels_ != side) {
                cursor::draw_resize_rgba(m_[1], side, resize_image_);
                if (output.upload_cursor(side, side, resize_image_.data())) {
                  resize_kind_ = m_[1];
                  resize_pixels_ = side;
                }
              }
              output.draw_cursor(x - float(side / 2) / px, y - float(side / 2) / py, 1.f / px);
              break;
            }
          case 9:
            list->AddCircle({x, y}, 8 * scale, white, 0, 5 * scale);
            list->AddCircle({x, y}, 8 * scale, IM_COL32(17, 90, 175, 255), 0, 3 * scale);
            list->PathArcTo({x, y}, 8 * scale, -2.618f, -.942f);
            list->PathStroke(IM_COL32(82, 203, 255, 255), 0, 3 * scale);
            break;
          default:
            {
              // A continuous outline keeps the anti-aliased shaft and tip joined.
              const ImVec2 outer[] {p(0, 0), p(16.1f, 13), p(9.7f, 13), p(12.9f, 20.3f), p(8.1f, 22.4f), p(4.8f, 15.1f), p(0, 19.6f)};
              const ImVec2 inner[] {p(1.3f, 2.7f), p(12.4f, 11.7f), p(7.7f, 11.7f), p(11.2f, 19.6f), p(8.7f, 20.7f), p(5.2f, 12.9f), p(1.3f, 16.6f)};
              list->AddConcavePolyFilled(outer, 7, ink);
              list->AddConcavePolyFilled(inner, 7, white);
              break;
            }
        }
      }
      list->PopClipRect();
    }
  };
}  // namespace vibe::stage
