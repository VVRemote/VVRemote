#pragma once

#include "host_x11_pixels.h"

#include <cstdlib>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <unistd.h>
#include <xcb/shm.h>

namespace vibe::host_daemon::x11 {
  template<class T>
  auto owned(T *p) noexcept {
    return std::unique_ptr<T, decltype(&std::free)>(p, std::free);
  }

  class Image {
    PixelFormat format_ {};
    xcb_shm_seg_t segment_ = 0;
    const uint8_t *shared_ = nullptr;
    size_t capacity_ = 0;

    void release_shared() noexcept {
      if (shared_) {
        munmap(const_cast<uint8_t *>(shared_), capacity_);
      }
      shared_ = nullptr;
    }

    void open_shared(xcb_connection_t *c, uint32_t size) {
      sockaddr_storage address {};
      socklen_t length = sizeof(address);
      if (getsockname(xcb_get_file_descriptor(c), reinterpret_cast<sockaddr *>(&address), &length) ||
          address.ss_family != AF_UNIX) {
        return;
      }
      const auto *extension = xcb_get_extension_data(c, &xcb_shm_id);
      if (!extension || !extension->present) {
        return;
      }
      auto version = owned(xcb_shm_query_version_reply(c, xcb_shm_query_version(c), nullptr));
      if (!version || version->major_version != 1 || version->minor_version < 2) {
        return;
      }
      // MIT-SHM 1.2 passes a local descriptor. No globally named SysV object,
      // no cross-user permissions and no orphaned segment after a crash.
      segment_ = xcb_generate_id(c);
      auto reply = owned(xcb_shm_create_segment_reply(c, xcb_shm_create_segment(c, segment_, size, 0), nullptr));
      if (!reply) {
        return;
      }
      auto *descriptors = xcb_shm_create_segment_reply_fds(c, reply.get());

      struct stat info {};

      if (reply->nfd == 1 && !fstat(descriptors[0], &info) && info.st_size >= size) {
        void *mapping = mmap(nullptr, size, PROT_READ, MAP_SHARED, descriptors[0], 0);
        if (mapping != MAP_FAILED) {
          shared_ = static_cast<const uint8_t *>(mapping);
          capacity_ = size;
        }
      }
      for (int i = 0; i < reply->nfd; ++i) {
        close(descriptors[i]);
      }
      if (!shared_) {
        xcb_shm_detach(c, segment_);
      }
    }

  public:
    Image() = default;
    Image(const Image &) = delete;
    Image &operator=(const Image &) = delete;

    ~Image() {
      release_shared();
    }

    bool shared() const noexcept {
      return shared_ != nullptr;
    }

    bool open(xcb_connection_t *c, const xcb_screen_t &screen, const StreamViewport &v) {
      auto *setup = xcb_get_setup(c);
      for (auto f = xcb_setup_pixmap_formats_iterator(setup); f.rem; xcb_format_next(&f)) {
        if (f.data->depth != screen.root_depth) {
          continue;
        }
        format_.bytes = f.data->bits_per_pixel / 8;
        format_.alignment = f.data->scanline_pad / 8;
        format_.big_endian = setup->image_byte_order == XCB_IMAGE_ORDER_MSB_FIRST;
      }
      for (auto d = xcb_screen_allowed_depths_iterator(&screen); d.rem; xcb_depth_next(&d)) {
        if (d.data->depth != screen.root_depth) {
          continue;
        }
        for (auto vis = xcb_depth_visuals_iterator(d.data); vis.rem; xcb_visualtype_next(&vis)) {
          if (vis.data->visual_id != screen.root_visual || vis.data->_class != XCB_VISUAL_CLASS_TRUE_COLOR) {
            continue;
          }
          format_.red = vis.data->red_mask;
          format_.green = vis.data->green_mask;
          format_.blue = vis.data->blue_mask;
        }
      }
      if (!format_.valid()) {
        return false;
      }
      open_shared(c, format_.stride(v.width) * v.height);
      return true;
    }

    bool read(xcb_connection_t *c, xcb_window_t root, const StreamViewport &v, DesktopRect r, CapturedDesktopFrame &out, bool fresh, Changes &changes, bool &changed) {
      const int x = v.x + int(r.left), y = v.y + int(r.top);
      const auto bytes = format_.stride(r.width()) * r.height();
      if (shared_ && bytes <= capacity_) {
        auto reply = owned(xcb_shm_get_image_reply(c, xcb_shm_get_image(c, root, x, y, r.width(), r.height(), UINT32_MAX, XCB_IMAGE_FORMAT_Z_PIXMAP, segment_, 0), nullptr));
        if (reply && reply->size == bytes) {
          changed |= format_.update(out, r, shared_, fresh, changes);
          return true;
        }
        release_shared();
        xcb_shm_detach(c, segment_);
      }
      auto reply = owned(xcb_get_image_reply(c, xcb_get_image(c, XCB_IMAGE_FORMAT_Z_PIXMAP, root, x, y, r.width(), r.height(), UINT32_MAX), nullptr));
      if (!reply || xcb_get_image_data_length(reply.get()) < int(bytes)) {
        return false;
      }
      changed |= format_.update(out, r, xcb_get_image_data(reply.get()), fresh, changes);
      return true;
    }
  };
}  // namespace vibe::host_daemon::x11
