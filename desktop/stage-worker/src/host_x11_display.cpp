#if defined(VIBE_HAS_X11) && !defined(_WIN32) && !defined(__APPLE__)
  #include "host_unix_display.h"

  #include <cstdlib>
  #include <cstring>
  #include <xcb/randr.h>
  #include <xcb/xcb.h>

namespace vibe::host_daemon::unix_display {
  namespace {
    template<class T>
    auto owned(T *ptr) {
      return std::unique_ptr<T, decltype(&std::free)>(ptr, std::free);
    }

    struct Connection {
      int screen_number = 0;
      std::unique_ptr<xcb_connection_t, decltype(&xcb_disconnect)> holder {
        xcb_connect(nullptr, &screen_number),
        xcb_disconnect
      };
      xcb_connection_t *c = holder.get();
      const xcb_screen_t *screen = nullptr;

      Connection() {
        if (!c || xcb_connection_has_error(c)) {
          return;
        }
        auto it = xcb_setup_roots_iterator(xcb_get_setup(c));
        for (int i = 0; i < screen_number && it.rem; ++i) {
          xcb_screen_next(&it);
        }
        if (it.rem) {
          screen = it.data;
        }
      }

      bool checked(xcb_void_cookie_t cookie) const {
        auto error = owned(xcb_request_check(c, cookie));
        return !error && !xcb_connection_has_error(c);
      }
    };

    bool wayland() {
      const char *session = std::getenv("XDG_SESSION_TYPE");
      const char *socket = std::getenv("WAYLAND_DISPLAY");
      return (session && std::strcmp(session, "wayland") == 0) || (socket && *socket);
    }

    uint32_t refresh(const xcb_randr_mode_info_t &m) {
      if (!m.htotal || !m.vtotal) {
        return 0;
      }
      double rate = double(m.dot_clock) / m.htotal / m.vtotal;
      if (m.mode_flags & XCB_RANDR_MODE_FLAG_INTERLACE) {
        rate *= 2;
      }
      if (m.mode_flags & XCB_RANDR_MODE_FLAG_DOUBLE_SCAN) {
        rate /= 2;
      }
      return rate >= 1 && rate <= 1000 ? uint32_t(std::lround(rate * 100)) : 0U;
    }

    constexpr int unit = 65536;

    int fixed(uint32_t scale) {
      return int((100U * unit + scale / 2) / scale);
    }

    // Only handle uniform transforms without translation, reflection, custom
    // filters or pending changes. Preserve compositor-owned transforms.
    uint32_t read_transform(const xcb_randr_get_crtc_transform_reply_t &t) {
      const auto &m = t.current_transform;
      if (m.matrix11 != m.matrix22 || m.matrix12 || m.matrix13 || m.matrix21 || m.matrix23 ||
          m.matrix31 || m.matrix32 || m.matrix33 != unit || t.current_nparams ||
          std::memcmp(&m, &t.pending_transform, sizeof(m)) != 0) {
        return 0;
      }
      if (m.matrix11 == unit && !t.current_len) {
        return 100;
      }
      if (t.current_len != 8 ||
          std::memcmp(xcb_randr_get_crtc_transform_current_filter_name(&t), "bilinear", 8)) {
        return 0;
      }
      for (int step : DisplayScaleRange::steps) {
        if (fixed(step) == m.matrix11) {
          return uint32_t(step);
        }
      }
      return 0;
    }

    uint32_t scaled_extent(uint32_t size, uint32_t scale) {
      return (size * 100U + scale - 1U) / scale;
    }

    bool fits(uint32_t width, uint32_t height, const Output &o, const std::vector<Output> &all) {
      if (o.x < 0 || o.y < 0 || width + o.x > o.root_w || height + o.y > o.root_h) {
        return false;
      }
      for (const auto &peer : all) {
        if (peer.id != o.id && o.x < peer.x + int(peer.mode.width) &&
            o.x + int(width) > peer.x && o.y < peer.y + int(peer.mode.height) &&
            o.y + int(height) > peer.y) {
          return false;
        }
      }
      return true;
    }

    bool set_mode(Connection &link, const Output &before, const Output &after) {
      const auto *root = link.screen;
      auto *c = link.c;
      auto resize = [&](uint32_t w, uint32_t h, const Output &out) {
        return w <= UINT16_MAX && h <= UINT16_MAX &&
               link.checked(xcb_randr_set_screen_size_checked(c, root->root, uint16_t(w), uint16_t(h), std::max(1U, out.mm_w), std::max(1U, out.mm_h)));
      };
      auto transform = [&](const Output &out) {
        const int k = fixed(out.mode.scale);
        const xcb_render_transform_t matrix {k, 0, 0, 0, k, 0, 0, 0, unit};
        return link.checked(xcb_randr_set_crtc_transform_checked(c, out.crtc, matrix, k == unit ? 0 : 8, k == unit ? "" : "bilinear", 0, nullptr));
      };
      auto configure = [&](const Output &out) {
        auto current = owned(xcb_randr_get_screen_resources_current_reply(c, xcb_randr_get_screen_resources_current(c, root->root), nullptr));
        if (!current) {
          return false;
        }
        auto crtc = owned(xcb_randr_get_crtc_info_reply(c, xcb_randr_get_crtc_info(c, out.crtc, current->config_timestamp), nullptr));
        if (!crtc || crtc->status || crtc->num_outputs != 1 ||
            *xcb_randr_get_crtc_info_outputs(crtc.get()) != out.id ||
            crtc->x != out.x || crtc->y != out.y || crtc->rotation != out.rotation ||
            (crtc->mode != before.mode.id && crtc->mode != after.mode.id)) {
          return false;
        }
        auto status = owned(xcb_randr_set_crtc_config_reply(c, xcb_randr_set_crtc_config(c, out.crtc, current->timestamp, current->config_timestamp, int16_t(out.x), int16_t(out.y), out.mode.id, uint16_t(out.rotation), 1, &out.id), nullptr));
        return status && status->status == XCB_RANDR_SET_CONFIG_SUCCESS;
      };
      const auto width = std::max(before.root_w, after.root_w);
      const auto height = std::max(before.root_h, after.root_h);
      const bool grow = width != before.root_w || height != before.root_h;
      const bool shrink = width != after.root_w || height != after.root_h;
      if (grow && !resize(width, height, after)) {
        return false;
      }
      const bool scaling = before.mode.scale != after.mode.scale;
      const bool prepared = !scaling || transform(after);
      const bool switched = prepared && configure(after);
      if (switched && (!shrink || resize(after.root_w, after.root_h, after))) {
        return true;
      }
      // Transform changes are pending until SetCrtcConfig. Undo these too if
      // the driver refuses the mode or framebuffer dimensions.
      if (scaling && prepared) {
        (void) transform(before);
      }
      if (switched || (scaling && prepared)) {
        (void) configure(before);
      }
      if (grow) {
        (void) resize(before.root_w, before.root_h, before);
      }
      return false;
    }
  }  // namespace

  std::vector<Output> enumerate(bool include_modes) {
    if (wayland()) {
      return {};
    }
    Connection link;
    if (!link.screen) {
      return {};
    }
    const auto root = link.screen->root;
    auto *c = link.c;
    auto version = owned(xcb_randr_query_version_reply(c, xcb_randr_query_version(c, 1, 3), nullptr));
    if (!version || (version->major_version == 1 && version->minor_version < 3)) {
      // A plain X server still permits root capture but has no mode controls.
      Output fallback;
      fallback.mode.width = link.screen->width_in_pixels;
      fallback.mode.height = link.screen->height_in_pixels;
      return {fallback};
    }
    auto res = owned(xcb_randr_get_screen_resources_current_reply(c, xcb_randr_get_screen_resources_current(c, root), nullptr));
    if (!res) {
      return {};
    }
    auto primary = owned(xcb_randr_get_output_primary_reply(c, xcb_randr_get_output_primary(c, root), nullptr));
    const auto *outputs = xcb_randr_get_screen_resources_current_outputs(res.get());
    const auto *modes = xcb_randr_get_screen_resources_current_modes(res.get());
    std::vector<Output> all;
    for (int i = 0; i < res->num_outputs; ++i) {
      auto info = owned(xcb_randr_get_output_info_reply(c, xcb_randr_get_output_info(c, outputs[i], res->config_timestamp), nullptr));
      if (!info || info->status || !info->crtc || !info->name_len ||
          info->connection == XCB_RANDR_CONNECTION_DISCONNECTED) {
        continue;
      }
      auto crtc = owned(xcb_randr_get_crtc_info_reply(c, xcb_randr_get_crtc_info(c, info->crtc, res->config_timestamp), nullptr));
      if (!crtc || crtc->status || !crtc->mode || !crtc->width || !crtc->height) {
        continue;
      }
      Output out;
      out.id = outputs[i];
      out.primary = primary && primary->output == out.id;
      out.name.assign(reinterpret_cast<const char *>(xcb_randr_get_output_info_name(info.get())), info->name_len);
      if (out.name.starts_with("XWAYLAND")) {
        continue;
      }
      out.crtc = info->crtc;
      out.rotation = crtc->rotation;
      out.x = crtc->x;
      out.y = crtc->y;
      out.root_w = link.screen->width_in_pixels;
      out.root_h = link.screen->height_in_pixels;
      out.mm_w = link.screen->width_in_millimeters;
      out.mm_h = link.screen->height_in_millimeters;
      auto transform = owned(xcb_randr_get_crtc_transform_reply(c, xcb_randr_get_crtc_transform(c, info->crtc), nullptr));
      const auto scale = transform ? read_transform(*transform) : 100U;
      out.mode = {crtc->mode, crtc->width, crtc->height, 0, scale};
      if (scale > 100) {
        out.mode.width = scaled_extent(crtc->width, scale);
        out.mode.height = scaled_extent(crtc->height, scale);
      }
      const bool writable = include_modes && crtc->num_outputs == 1 && scale;
      const auto *ids = xcb_randr_get_output_info_modes(info.get());
      const bool rotated = crtc->rotation & (XCB_RANDR_ROTATION_ROTATE_90 | XCB_RANDR_ROTATION_ROTATE_270);
      for (int m = 0; m < res->num_modes; ++m) {
        const auto &mode = modes[m];
        if (mode.id == crtc->mode) {
          out.mode.hz_x100 = refresh(mode);
        }
        if (!writable || std::find(ids, ids + info->num_modes, mode.id) == ids + info->num_modes) {
          continue;
        }
        out.choices.push_back({mode.id, rotated ? mode.height : mode.width, rotated ? mode.width : mode.height, refresh(mode), 100});
      }
      out.scalable = writable && transform && transform->has_transforms && !rotated &&
                     out.x == 0 && out.y == 0 && out.root_w == out.mode.width && out.root_h == out.mode.height;
      if (out.primary) {
        all.insert(all.begin(), std::move(out));
      } else {
        all.push_back(std::move(out));
      }
    }
    for (auto &out : all) {
      out.single = all.size() == 1 && !out.x && !out.y;
      out.scalable &= out.single;
      if (!out.single) {
        std::erase_if(out.choices, [&](const Mode &mode) {
          return out.mode.scale != 100 || !fits(mode.width, mode.height, out, all);
        });
      }
      if (out.scalable) {
        auto range = owned(xcb_randr_get_screen_size_range_reply(c, xcb_randr_get_screen_size_range(c, root), nullptr));
        if (!range) {
          out.scalable = false;
          continue;
        }
        const auto scan = std::find_if(out.choices.begin(), out.choices.end(), [&](const Mode &m) {
          return m.id == out.mode.id;
        });
        if (scan == out.choices.end()) {
          out.scalable = false;
          continue;
        }
        const auto base = *scan;
        for (int percent : DisplayScaleRange::steps) {
          if (percent <= 100) {
            continue;
          }
          const auto w = scaled_extent(base.width, percent), h = scaled_extent(base.height, percent);
          if (w >= std::max(320U, unsigned(range->min_width)) && h >= std::max(240U, unsigned(range->min_height))) {
            out.choices.push_back({base.id, w, h, base.hz_x100, uint32_t(percent)});
          }
        }
      }
    }
    return all;
  }

  bool apply(const Output &expected, const Output &desired) {
    if (!expected.same_target(desired) || !desired.mode.scale || !expected.mode.scale || wayland()) {
      return false;
    }
    const auto live = read(expected.name);
    if (!expected.matches(live) ||
        std::find(live.choices.begin(), live.choices.end(), desired.mode) == live.choices.end() ||
        (expected.mode.scale != desired.mode.scale && !live.scalable)) {
      return false;
    }
    Connection link;
    return link.screen && set_mode(link, expected, desired);
  }
}  // namespace vibe::host_daemon::unix_display
#endif
