#include "clipboard_platform.h"
#if defined(VIBE_HAS_XCB_CLIPBOARD)
#include <xcb/xcb.h>
#include <xcb/xfixes.h>
#include <poll.h>
#include <sys/eventfd.h>
#include <unistd.h>
#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstdlib>
#include <cstring>
#include <mutex>
#include <thread>
#include <vector>

namespace vibe::clipboard {
  namespace {
    template<typename T> auto owned(T *p) { return std::unique_ptr<T, decltype(&std::free)>(p, &std::free); }

    struct Connection {
      xcb_connection_t *c = nullptr;
      xcb_window_t id = XCB_NONE;
      xcb_atom_t clipboard {}, utf8 {}, png {}, targets {}, incr {}, uri_list {}, value {};
      std::size_t max_chunk = 256u * 1024u;

      xcb_atom_t atom(const char *name) const {
        auto reply = owned(xcb_intern_atom_reply(c,
            xcb_intern_atom(c, false, uint16_t(std::strlen(name)), name), nullptr));
        return reply ? reply->atom : XCB_NONE;
      }

      Connection() {
        int screen = 0;
        c = xcb_connect(nullptr, &screen);
        if (!c || xcb_connection_has_error(c)) return;
        auto it = xcb_setup_roots_iterator(xcb_get_setup(c));
        while (screen-- && it.rem) xcb_screen_next(&it);
        if (!it.rem) return;
        clipboard = atom("CLIPBOARD");
        utf8 = atom("UTF8_STRING");
        png = atom("image/png");
        targets = atom("TARGETS");
        incr = atom("INCR");
        uri_list = atom("text/uri-list");
        value = atom("_VVREMOTE_CLIP");
        if (!clipboard || !utf8 || !png || !targets || !incr || !value) return;
        const std::size_t max_req = std::size_t(xcb_get_maximum_request_length(c)) * 4u;
        if (max_req > 4096u) {
          max_chunk = std::min<std::size_t>(256u * 1024u, max_req / 4u);
        } else {
          max_chunk = 64u * 1024u;
        }
        id = xcb_generate_id(c);
        const uint32_t mask = XCB_CW_EVENT_MASK;
        const uint32_t mask_val = XCB_EVENT_MASK_PROPERTY_CHANGE;
        xcb_create_window(c, XCB_COPY_FROM_PARENT, id, it.data->root, 0, 0, 1, 1, 0,
                          XCB_WINDOW_CLASS_INPUT_ONLY, XCB_COPY_FROM_PARENT, mask, &mask_val);
        xcb_flush(c);
      }
      ~Connection() { if (c) xcb_disconnect(c); }
      xcb_window_t owner() const {
        if (!id) return XCB_NONE;
        auto reply = owned(xcb_get_selection_owner_reply(c, xcb_get_selection_owner(c, clipboard), nullptr));
        return reply ? reply->owner : XCB_NONE;
      }
    };

    // Separate connections for requests and notifications let a callback
    // read the selection without blocking the selection owner's event loop.
    struct EventLoop {
      Connection x;
      int stop = eventfd(0, EFD_CLOEXEC | EFD_NONBLOCK);
      std::thread thread;
      void start(std::function<void(const xcb_generic_event_t &)> consume) {
        if (!x.id || stop < 0) return;
        thread = std::thread([this, consume = std::move(consume)] {
          pollfd fds[2] {{xcb_get_file_descriptor(x.c), POLLIN, 0}, {stop, POLLIN, 0}};
          while (!xcb_connection_has_error(x.c)) {
            while (auto event = owned(xcb_poll_for_event(x.c))) {
              try { consume(*event); } catch (...) {}
            }
            int rc = poll(fds, 2, -1);
            if (rc < 0 && errno == EINTR) continue;
            if (rc <= 0 || fds[1].revents || (fds[0].revents & (POLLERR | POLLHUP | POLLNVAL))) break;
          }
        });
      }
      ~EventLoop() {
        if (stop >= 0) {
          uint64_t one = 1;
          (void)::write(stop, &one, sizeof(one));
          if (thread.joinable()) thread.join();
          ::close(stop);
        }
      }
    };

    struct OutgoingIncr {
      xcb_window_t requestor = XCB_NONE;
      xcb_atom_t property = XCB_NONE;
      xcb_atom_t target = XCB_NONE;
      std::vector<uint8_t> data;
      std::size_t offset = 0;
      std::chrono::steady_clock::time_point last_activity = std::chrono::steady_clock::now();
    };

    struct Owner {
      std::mutex lock;
      ClipboardPayload payload;
      std::vector<OutgoingIncr> transfers;
      EventLoop loop;

      void prune_stale(std::chrono::steady_clock::time_point now) {
        std::erase_if(transfers, [&](const OutgoingIncr &t) {
          return now - t.last_activity > std::chrono::seconds(10);
        });
      }

      Owner() {
        loop.start([this](const xcb_generic_event_t &raw) {
          const uint8_t kind = raw.response_type & 127;
          auto &x = loop.x;
          if (kind == XCB_PROPERTY_NOTIFY) {
            const auto &prop = reinterpret_cast<const xcb_property_notify_event_t &>(raw);
            if (prop.state != XCB_PROPERTY_DELETE) return;
            const auto now = std::chrono::steady_clock::now();
            prune_stale(now);
            for (auto it = transfers.begin(); it != transfers.end(); ++it) {
              if (it->requestor != prop.window || it->property != prop.atom) continue;
              it->last_activity = now;
              if (it->offset < it->data.size()) {
                const std::size_t chunk = std::min(x.max_chunk, it->data.size() - it->offset);
                xcb_change_property(x.c, XCB_PROP_MODE_REPLACE, it->requestor, it->property,
                                    it->target, 8, uint32_t(chunk), it->data.data() + it->offset);
                it->offset += chunk;
              } else {
                xcb_change_property(x.c, XCB_PROP_MODE_REPLACE, it->requestor, it->property,
                                    it->target, 8, 0, nullptr);
                transfers.erase(it);
              }
              xcb_flush(x.c);
              return;
            }
            return;
          }
          if (kind != XCB_SELECTION_REQUEST) return;
          const auto &req = reinterpret_cast<const xcb_selection_request_event_t &>(raw);
          if (req.selection != x.clipboard) return;
          const auto property = req.property ? req.property : req.target;
          xcb_selection_notify_event_t reply {};
          reply.response_type = XCB_SELECTION_NOTIFY;
          reply.time = req.time;
          reply.requestor = req.requestor;
          reply.selection = req.selection;
          reply.target = req.target;

          ClipboardPayload snap;
          {
            std::lock_guard guard(lock);
            snap = payload;
          }
          if (req.target == x.targets) {
            xcb_atom_t types[2] {x.targets, XCB_NONE};
            uint32_t count = 1;
            if (snap.is_text() && !snap.data.empty()) {
              types[count++] = x.utf8;
            } else if (snap.is_png() && !snap.data.empty()) {
              types[count++] = x.png;
            }
            xcb_change_property(x.c, XCB_PROP_MODE_REPLACE, req.requestor, property,
                                XCB_ATOM_ATOM, 32, count, types);
            reply.property = property;
          } else if ((req.target == x.utf8 && snap.is_text()) ||
                     (req.target == x.png && snap.is_png())) {
            if (!snap.data.empty()) {
              if (snap.data.size() <= x.max_chunk) {
                xcb_change_property(x.c, XCB_PROP_MODE_REPLACE, req.requestor, property,
                                    req.target, 8, uint32_t(snap.data.size()), snap.data.data());
              } else {
                const uint32_t ev_mask = XCB_EVENT_MASK_PROPERTY_CHANGE;
                xcb_change_window_attributes(x.c, req.requestor, XCB_CW_EVENT_MASK, &ev_mask);
                const uint32_t lower_bound = uint32_t(snap.data.size());
                xcb_change_property(x.c, XCB_PROP_MODE_REPLACE, req.requestor, property,
                                    x.incr, 32, 1, &lower_bound);
                prune_stale(std::chrono::steady_clock::now());
                std::erase_if(transfers, [&](const OutgoingIncr &t) {
                  return t.requestor == req.requestor && t.property == property;
                });
                transfers.push_back(OutgoingIncr {
                  req.requestor, property, req.target, std::move(snap.data), 0,
                  std::chrono::steady_clock::now()
                });
              }
              reply.property = property;
            }
          }
          char wire[32] {};
          std::memcpy(wire, &reply, sizeof(reply));
          xcb_send_event(x.c, false, req.requestor, 0, wire);
          xcb_flush(x.c);
        });
      }
    };
    Owner &local_owner() { static Owner owner; return owner; }

    bool wait_selection_notify(Connection &x, xcb_atom_t expected_target, int timeout_ms) {
      pollfd fd {xcb_get_file_descriptor(x.c), POLLIN, 0};
      const auto end = std::chrono::steady_clock::now() + std::chrono::milliseconds(timeout_ms);
      while (std::chrono::steady_clock::now() < end && !xcb_connection_has_error(x.c)) {
        while (auto event = owned(xcb_poll_for_event(x.c))) {
          if ((event->response_type & 127) != XCB_SELECTION_NOTIFY) continue;
          const auto *note = reinterpret_cast<xcb_selection_notify_event_t *>(event.get());
          if (note->selection != x.clipboard || note->target != expected_target) continue;
          return note->property == x.value;
        }
        if (poll(&fd, 1, 25) < 0 && errno != EINTR) break;
      }
      return false;
    }

    std::optional<std::vector<uint8_t>> read_selection_bytes(
      Connection &x, xcb_atom_t target, std::size_t max_bytes
    ) {
      xcb_delete_property(x.c, x.id, x.value);
      xcb_convert_selection(x.c, x.id, x.clipboard, target, x.value, XCB_CURRENT_TIME);
      xcb_flush(x.c);
      if (!wait_selection_notify(x, target, 500)) return {};

      auto reply = owned(xcb_get_property_reply(
        x.c, xcb_get_property(x.c, true, x.id, x.value, XCB_GET_PROPERTY_TYPE_ANY, 0,
                              uint32_t(max_bytes / 4u + 1u)), nullptr));
      if (!reply) return {};
      if (reply->type == target && reply->format == 8 && reply->bytes_after == 0) {
        const int n = xcb_get_property_value_length(reply.get());
        if (n <= 0 || std::size_t(n) > max_bytes) return {};
        const auto *src = static_cast<const uint8_t *>(xcb_get_property_value(reply.get()));
        return std::vector<uint8_t>(src, src + std::size_t(n));
      }
      if (reply->type != x.incr || reply->format != 32) return {};
      if (xcb_get_property_value_length(reply.get()) >= int(sizeof(uint32_t))) {
        const auto lower_bound = *static_cast<const uint32_t *>(xcb_get_property_value(reply.get()));
        if (lower_bound > max_bytes) return {};
      }
      xcb_flush(x.c);

      std::vector<uint8_t> out;
      pollfd fd {xcb_get_file_descriptor(x.c), POLLIN, 0};
      auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(1500);
      while (std::chrono::steady_clock::now() < deadline && !xcb_connection_has_error(x.c)) {
        while (auto event = owned(xcb_poll_for_event(x.c))) {
          if ((event->response_type & 127) != XCB_PROPERTY_NOTIFY) continue;
          const auto *prop = reinterpret_cast<xcb_property_notify_event_t *>(event.get());
          if (prop->window != x.id || prop->atom != x.value ||
              prop->state != XCB_PROPERTY_NEW_VALUE) continue;
          const std::size_t remaining = max_bytes - out.size();
          auto chunk = owned(xcb_get_property_reply(
            x.c, xcb_get_property(x.c, true, x.id, x.value, XCB_GET_PROPERTY_TYPE_ANY, 0,
                                  uint32_t(remaining / 4u + 1u)), nullptr));
          xcb_flush(x.c);
          if (!chunk || chunk->bytes_after != 0) return {};
          const int n = xcb_get_property_value_length(chunk.get());
          if (n == 0) {
            if (out.empty()) return {};
            return out;
          }
          if (chunk->format != 8 || std::size_t(n) > remaining) return {};
          const auto *src = static_cast<const uint8_t *>(xcb_get_property_value(chunk.get()));
          out.insert(out.end(), src, src + std::size_t(n));
          deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(1500);
        }
        if (poll(&fd, 1, 25) < 0 && errno != EINTR) break;
      }
      return {};
    }
  }

  std::optional<ClipboardPayload> read_payload(bool automatic) {
    Connection x;
    auto source = x.owner();
    if (!source) return {};
    auto &own = local_owner();
    if (source == own.loop.x.id) {
      if (automatic) return {};
      std::lock_guard guard(own.lock);
      if (own.payload.data.empty()) return {};
      return own.payload;
    }

    xcb_atom_t chosen = x.utf8;
    xcb_delete_property(x.c, x.id, x.value);
    xcb_convert_selection(x.c, x.id, x.clipboard, x.targets, x.value, XCB_CURRENT_TIME);
    xcb_flush(x.c);
    if (wait_selection_notify(x, x.targets, 300)) {
      auto reply = owned(xcb_get_property_reply(
        x.c, xcb_get_property(x.c, true, x.id, x.value, XCB_ATOM_ATOM, 0, 256), nullptr));
      if (reply && reply->type == XCB_ATOM_ATOM && reply->format == 32) {
        const auto *atoms = static_cast<const xcb_atom_t *>(xcb_get_property_value(reply.get()));
        const std::size_t count = std::size_t(xcb_get_property_value_length(reply.get())) / sizeof(xcb_atom_t);
        bool has_utf8 = false;
        bool has_png = false;
        for (std::size_t i = 0; i < count; ++i) {
          if (x.uri_list && atoms[i] == x.uri_list) return {};
          if (atoms[i] == x.utf8) has_utf8 = true;
          if (atoms[i] == x.png) has_png = true;
        }
        if (has_png) {
          chosen = x.png;
        } else if (has_utf8) {
          chosen = x.utf8;
        } else {
          return {};
        }
      }
    }

    const std::size_t cap = chosen == x.png ? max_image_png_bytes : max_text_bytes;
    auto bytes = read_selection_bytes(x, chosen, cap);
    if (!bytes) return {};
    if (chosen == x.png) {
      if (!has_png_signature(bytes->data(), bytes->size())) return {};
      return ClipboardPayload {std::string(mime_image_png), std::move(*bytes)};
    }
    if (std::memchr(bytes->data(), '\0', bytes->size()) != nullptr) return {};
    return ClipboardPayload {std::string(mime_text_utf8), std::move(*bytes)};
  }

  bool write_payload(const ClipboardPayload &payload, bool) {
    if (payload.is_text()) {
      if (payload.data.empty() || payload.data.size() > max_text_bytes ||
          std::memchr(payload.data.data(), '\0', payload.data.size()) != nullptr) return false;
    } else if (payload.is_png()) {
      if (!has_png_signature(payload.data.data(), payload.data.size()) ||
          payload.data.size() > max_image_png_bytes) return false;
    } else {
      return false;
    }
    auto &own = local_owner();
    auto &x = own.loop.x;
    if (!own.loop.thread.joinable() || xcb_connection_has_error(x.c)) return false;
    {
      std::lock_guard guard(own.lock);
      own.payload = payload;
    }
    xcb_set_selection_owner(x.c, x.id, x.clipboard, XCB_CURRENT_TIME);
    xcb_flush(x.c);
    return x.owner() == x.id;
  }

  std::optional<std::string> read_text(bool automatic) {
    auto payload = read_payload(automatic);
    if (!payload || !payload->is_text()) return {};
    return std::string(reinterpret_cast<const char *>(payload->data.data()), payload->data.size());
  }

  bool write_text(std::string_view text, bool remote) {
    ClipboardPayload payload;
    payload.mime_type = std::string(mime_text_utf8);
    payload.data.assign(text.begin(), text.end());
    return write_payload(payload, remote);
  }

  struct Listener::Impl {
    EventLoop loop;
    explicit Impl(std::function<void()> fn) {
      auto &x = loop.x;
      if (!x.id) return;
      const auto *plugin = xcb_get_extension_data(x.c, &xcb_xfixes_id);
      if (!plugin || !plugin->present) return;
      auto version = owned(xcb_xfixes_query_version_reply(x.c, xcb_xfixes_query_version(x.c, 2, 0), nullptr));
      if (!version) return;
      xcb_xfixes_select_selection_input(x.c, x.id, x.clipboard, XCB_XFIXES_SELECTION_EVENT_MASK_SET_SELECTION_OWNER);
      xcb_flush(x.c);
      loop.start([notify = std::move(fn), event = plugin->first_event](const xcb_generic_event_t &raw) {
        if ((raw.response_type & 127) != event + XCB_XFIXES_SELECTION_NOTIFY) return;
        const auto &change = reinterpret_cast<const xcb_xfixes_selection_notify_event_t &>(raw);
        if (change.owner && change.owner != local_owner().loop.x.id) notify();
      });
    }
  };
  Listener::Listener(std::function<void()> cb) : impl_(std::make_unique<Impl>(std::move(cb))) {}
  Listener::~Listener() = default;
  bool Listener::ready() const noexcept { return impl_->loop.thread.joinable(); }
}
#endif
