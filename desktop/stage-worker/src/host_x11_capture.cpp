#include "host_x11_capture.h"

#include "host_x11_image.h"
#include "host_x11_wake.h"

#include <xcb/damage.h>
#include <xcb/randr.h>
#include <xcb/xfixes.h>

namespace vibe::host_daemon {
  using namespace std::chrono_literals;
  using x11::owned;

  struct X11Capture::Source {
    using Clock = std::chrono::steady_clock;
    std::unique_ptr<xcb_connection_t, decltype(&xcb_disconnect)> connection {nullptr, xcb_disconnect};
    xcb_window_t root = 0;
    xcb_damage_damage_t damage = 0;
    xcb_xfixes_region_t region = 0;
    int damage_event = -1, randr_event = -1;
    bool fixes = false;
    StreamViewport area {};
    video::X11FrameWake wake {};
    x11::Image image;
    x11::Changes pending;
    x11::Cursor cursor;
    std::vector<uint8_t> background;
    Clock::time_point next_scan {};
    const uint8_t *retained = nullptr;

    bool checked(xcb_void_cookie_t request) {
      auto error = owned(xcb_request_check(connection.get(), request));
      return !error && !xcb_connection_has_error(connection.get());
    }

    static int query_damage(xcb_connection_t *c, bool &cursor_available) noexcept {
      const auto *xf = xcb_get_extension_data(c, &xcb_xfixes_id);
      if (!xf || !xf->present) {
        return -1;
      }
      auto version = owned(xcb_xfixes_query_version_reply(c, xcb_xfixes_query_version(c, 2, 0), nullptr));
      cursor_available = version && version->major_version >= 1;
      if (!cursor_available || version->major_version < 2) {
        return -1;
      }
      const auto *ext = xcb_get_extension_data(c, &xcb_damage_id);
      if (!ext || !ext->present ||
          !owned(xcb_damage_query_version_reply(c, xcb_damage_query_version(c, 1, 0), nullptr))) {
        return -1;
      }
      return ext->first_event + XCB_DAMAGE_NOTIFY;
    }

    void watch_damage(xcb_connection_t *c) {
      damage_event = query_damage(c, fixes);
      if (damage_event < 0) {
        return;
      }
      region = xcb_generate_id(c);
      if (!checked(xcb_xfixes_create_region_checked(c, region, 0, nullptr))) {
        return;
      }
      const auto id = xcb_generate_id(c);
      if (!checked(xcb_damage_create_checked(c, id, root, XCB_DAMAGE_REPORT_LEVEL_NON_EMPTY))) {
        return;
      }
      damage = id;
      wake.fd = xcb_get_file_descriptor(c);
      wake.pending = true;
    }

    bool open(std::string output, const StreamViewport &expected, uint32_t index) {
      int number = 0;
      connection.reset(xcb_connect(nullptr, &number));
      auto *c = connection.get();
      if (!c || xcb_connection_has_error(c)) {
        return false;
      }
      auto screen = xcb_setup_roots_iterator(xcb_get_setup(c));
      for (int i = 0; i < number && screen.rem; ++i) {
        xcb_screen_next(&screen);
      }
      if (!screen.rem) {
        return false;
      }
      root = screen.data->root;
      // Subscribe before resolving coordinates. A CRTC move can replace the
      // pixels under this monitor without changing the dimensions of the root.
      const uint32_t mask = XCB_EVENT_MASK_STRUCTURE_NOTIFY;
      if (!checked(xcb_change_window_attributes_checked(c, root, XCB_CW_EVENT_MASK, &mask))) {
        return false;
      }
      const auto *rr = xcb_get_extension_data(c, &xcb_randr_id);
      if (rr && rr->present) {
        auto version = owned(xcb_randr_query_version_reply(c, xcb_randr_query_version(c, 1, 3), nullptr));
        if (!version) {
          return false;
        }
        uint16_t events = XCB_RANDR_NOTIFY_MASK_SCREEN_CHANGE;
        if (version->major_version > 1 || version->minor_version >= 2) {
          events |= XCB_RANDR_NOTIFY_MASK_CRTC_CHANGE | XCB_RANDR_NOTIFY_MASK_OUTPUT_CHANGE;
        }
        if (!checked(xcb_randr_select_input_checked(c, root, events))) {
          return false;
        }
        randr_event = rr->first_event;
      }
      if (index) {
        const auto names = HostSessionDisplay::output_names();
        if (!output.empty() || index >= names.size()) {
          return false;
        }
        output = names[index];
      }
      area = HostSessionDisplay::output_viewport(output);
      if (expected.width && (expected.x != area.x || expected.y != area.y ||
                             expected.width != area.width || expected.height != area.height)) {
        return false;
      }
      if (area.width < 2 || area.height < 2 || area.x < 0 || area.y < 0 ||
          area.x + area.width > screen.data->width_in_pixels || area.y + area.height > screen.data->height_in_pixels ||
          area.x + area.width > INT16_MAX || area.y + area.height > INT16_MAX ||
          uint64_t(area.width) * area.height > 8192U * 8192U) {
        return false;
      }
      if (expected.out_w) {
        area = expected;
      }
      watch_damage(c);
      return image.open(c, *screen.data, area);
    }

    bool drain() {
      auto *c = connection.get();
      while (auto event = owned(xcb_poll_for_event(c))) {
        const int type = event->response_type & 0x7f;
        if (!type || type == XCB_CONFIGURE_NOTIFY ||
            (randr_event >= 0 && (type == randr_event || type == randr_event + XCB_RANDR_NOTIFY))) {
          return false;
        }
        if (type == damage_event) {
          wake.pending = true;
        }
      }
      return !xcb_connection_has_error(c);
    }

    // NON_EMPTY is one wake per batch, not one wake per paint operation.
    // Subtract *before* reading pixels, so later paints start a new batch.
    bool collect(x11::Changes &reads) {
      auto *c = connection.get();
      wake.pending = false;
      auto request = xcb_damage_subtract_checked(c, damage, XCB_NONE, region);
      auto reply = owned(xcb_xfixes_fetch_region_reply(c, xcb_xfixes_fetch_region(c, region), nullptr));
      if (!checked(request) || !reply) {
        return false;
      }
      const auto count = xcb_xfixes_fetch_region_rectangles_length(reply.get());
      // Complex window shapes can generate thousands of scanline runs.
      // Use their guaranteed enclosing region to bound work in the frame slot.
      if (count > 512) {
        const auto &r = reply->extents;
        reads.add(x11::clipped(area, r.x, r.y, r.width, r.height));
        return true;
      }
      const auto *rects = xcb_xfixes_fetch_region_rectangles(reply.get());
      for (int i = 0; i < count; ++i) {
        const auto &r = rects[i];
        reads.add(x11::clipped(area, r.x, r.y, r.width, r.height));
      }
      reads.compact();
      return true;
    }

    x11::Cursor locate(xcb_xfixes_get_cursor_image_reply_t *shape) const {
      if (!shape || shape->width > 512 || shape->height > 512 ||
          !shape->width || !shape->height || shape->xhot >= shape->width || shape->yhot >= shape->height ||
          xcb_xfixes_get_cursor_image_cursor_image_length(shape) < shape->width * shape->height ||
          shape->x < area.x || shape->x >= area.x + area.width ||
          shape->y < area.y || shape->y >= area.y + area.height) {
        return {};
      }
      const int x = shape->x - shape->xhot, y = shape->y - shape->yhot;
      auto bounds = x11::clipped(area, x, y, shape->width, shape->height);
      return {bounds, shape->cursor_serial, uint32_t(std::max(0, area.x - x)), uint32_t(std::max(0, area.y - y))};
    }

    bool capture(const StreamCaptureOptions &options, CapturedDesktopFrame &out) {
      if (!drain()) {
        return false;
      }
      auto *c = connection.get();
      const auto now = Clock::now();
      const DesktopRect full {0, 0, uint32_t(area.width), uint32_t(area.height)};
      const bool fresh = !retained || retained != out.bgra_pixels.data() || out.width != full.width() ||
                         out.height != full.height() || out.stride_bytes != out.width * 4 || out.bgra_pixels.size() != full.area() * 4;
      if (fresh) {
        out = {};
        out.width = full.width();
        out.height = full.height();
        out.stride_bytes = out.width * 4;
        out.bgra_pixels.resize(full.area() * 4);
        retained = out.bgra_pixels.data();
        cursor = {};
        pending = {};
      }
      x11::Changes reads;
      if (damage && wake.pending && !collect(reads)) {
        xcb_damage_destroy(c, damage);
        damage = 0;
        next_scan = {};
      }
      const bool scan = fresh || now >= next_scan || options.recheck_idle_source;
      if (scan || reads.regions.area() * 3 >= full.area() * 2) {
        reads = {};
        reads.add(full);
      }
      auto shape = owned(options.composite_cursor && fixes ? xcb_xfixes_get_cursor_image_reply(c, xcb_xfixes_get_cursor_image(c), nullptr) : nullptr);
      const auto current = locate(shape.get());
      const bool moved = cursor != current;
      if (moved || reads.regions.count) {
        cursor.restore(out, background);
        if (moved) {
          pending.add(cursor.bounds);
          pending.add(current.bounds);
        }
        bool changed = false;
        for (uint32_t i = 0; i < reads.regions.count; ++i) {
          if (!image.read(c, root, area, reads.regions.rects[i], out, fresh, pending, changed)) {
            return false;
          }
        }
        if (scan) {
          // A slow integrity refresh covers sources which bypass Damage.
          // Without the extension, cap full readbacks even at 144 Hz.
          next_scan = now + (damage ? 3s : changed ? 33ms :
                                                     100ms);
        }
        cursor = current;
        if (!cursor.bounds.empty()) {
          cursor.draw(out, background, xcb_xfixes_get_cursor_image_cursor_image(shape.get()), shape->width);
        }
      }
      pending.compact();
      pending.publish(out);
      out.source_changed = fresh;
      out.backend_name = damage ? (image.shared() ? "x11-damage-shm" : "x11-damage") : (image.shared() ? "x11-poll-shm" : "x11-poll");
      out.avoided_copy_bytes = (full.area() - reads.regions.area()) * 4;
      out.experiments = options.experiments;
      return drain();
    }
  };

  X11Capture::X11Capture() = default;
  X11Capture::~X11Capture() = default;

  bool X11Capture::supports_damage() noexcept {
    // Capability discovery must never create a capture or retain an event subscription.
    std::unique_ptr<xcb_connection_t, decltype(&xcb_disconnect)> connection {
      xcb_connect(nullptr, nullptr),
      xcb_disconnect
    };
    bool cursor = false;
    return connection && !xcb_connection_has_error(connection.get()) &&
           Source::query_damage(connection.get(), cursor) >= 0;
  }

  void X11Capture::bind(std::string output, StreamViewport expected) {
    source_.reset();
    output_ = std::move(output);
    expected_ = expected;
    next_open_ = {};
  }

  bool X11Capture::capture(uint32_t index, const StreamCaptureOptions &options, CapturedDesktopFrame &out) {
    if (index_ != index) {
      source_.reset();
      index_ = index;
      next_open_ = {};
    }
    if (!source_) {
      const auto now = std::chrono::steady_clock::now();
      if (now < next_open_) {
        return false;
      }
      auto source = std::make_unique<Source>();
      if (!source->open(output_, expected_, index)) {
        next_open_ = now + 500ms;
        return false;
      }
      source_ = std::move(source);
    }
    if (source_->capture(options, out)) {
      return true;
    }
    source_.reset();
    next_open_ = std::chrono::steady_clock::now() + 50ms;
    return false;
  }

  bool X11Capture::can_publish() noexcept {
    if (source_ && source_->drain()) {
      return true;
    }
    source_.reset();
    return false;
  }

  bool X11Capture::owns_input(const CapturedDesktopFrame &frame) noexcept {
    return can_publish() && source_->retained && source_->retained == frame.bgra_pixels.data() &&
           frame.width == uint32_t(source_->area.width) && frame.height == uint32_t(source_->area.height) &&
           frame.stride_bytes == frame.width * 4 && frame.bgra_pixels.size() == size_t(frame.stride_bytes) * frame.height;
  }

  StreamViewport X11Capture::viewport() const noexcept {
    return source_ ? source_->area : StreamViewport {};
  }

  void *X11Capture::ready_event() noexcept {
    return source_ && source_->damage ? &source_->wake : nullptr;
  }

  void X11Capture::committed() noexcept {
    if (source_) {
      source_->pending = {};
    }
  }
}  // namespace vibe::host_daemon
