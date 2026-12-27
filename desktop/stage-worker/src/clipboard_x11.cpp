#include "clipboard_platform.h"
#if defined(VIBE_HAS_XCB_CLIPBOARD)
#include <xcb/xcb.h>
#include <xcb/xfixes.h>
#include <poll.h>
#include <sys/eventfd.h>
#include <unistd.h>
#include <atomic>
#include <chrono>
#include <cstdlib>
#include <cstring>
#include <mutex>
#include <thread>

namespace vibe::clipboard {
  namespace {
    template<typename T> auto owned(T *p) { return std::unique_ptr<T, decltype(&std::free)>(p, &std::free); }
    struct Connection {
      xcb_connection_t *c = nullptr;
      xcb_window_t id = XCB_NONE;
      xcb_atom_t clipboard {}, utf8 {}, targets {}, value {}, password_hint {}, uri_list {};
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
        targets = atom("TARGETS");
        value = atom("_VVREMOTE_TEXT");
        password_hint = atom("x-kde-passwordManagerHint");
        uri_list = atom("text/uri-list");
        if (!clipboard || !utf8 || !targets || !value || !password_hint || !uri_list) return;
        id = xcb_generate_id(c);
        xcb_create_window(c, XCB_COPY_FROM_PARENT, id, it.data->root, 0, 0, 1, 1, 0,
                          XCB_WINDOW_CLASS_INPUT_ONLY, XCB_COPY_FROM_PARENT, 0, nullptr);
        xcb_flush(c);
      }
      ~Connection() { if (c) xcb_disconnect(c); }
      xcb_window_t owner() const {
        if (!id) return XCB_NONE;
        auto reply = owned(xcb_get_selection_owner_reply(c,xcb_get_selection_owner(c,clipboard),nullptr));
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
        thread = std::thread([this,consume=std::move(consume)] {
          pollfd fds[2] {{xcb_get_file_descriptor(x.c),POLLIN,0},{stop,POLLIN,0}};
          while (!xcb_connection_has_error(x.c)) {
            while (auto event = owned(xcb_poll_for_event(x.c))) {
              try { consume(*event); } catch (...) {}
            }
            int rc = poll(fds,2,-1);
            if (rc < 0 && errno == EINTR) continue;
            if (rc <= 0 || fds[1].revents || (fds[0].revents & (POLLERR|POLLHUP|POLLNVAL))) break;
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

    struct Owner {
      std::mutex lock;
      std::string text;
      EventLoop loop;
      Owner() {
        loop.start([this](const xcb_generic_event_t &raw) {
          if ((raw.response_type & 127) != XCB_SELECTION_REQUEST) return;
          auto &x = loop.x;
          const auto &req = reinterpret_cast<const xcb_selection_request_event_t &>(raw);
          if (req.selection != x.clipboard) return;
          const auto property = req.property ? req.property : req.target;
          xcb_selection_notify_event_t reply {};
          reply.response_type = XCB_SELECTION_NOTIFY;
          reply.time = req.time;
          reply.requestor = req.requestor;
          reply.selection = req.selection;
          reply.target = req.target;
          if (req.target == x.targets) {
            const xcb_atom_t types[] {x.targets,x.utf8};
            xcb_change_property(x.c,XCB_PROP_MODE_REPLACE,req.requestor,property,XCB_ATOM_ATOM,32,2,types);
            reply.property = property;
          } else if (req.target == x.utf8) {
            std::lock_guard guard(lock);
            xcb_change_property(x.c,XCB_PROP_MODE_REPLACE,req.requestor,property,x.utf8,8,
                                uint32_t(text.size()),text.data());
            reply.property = property;
          }
          char wire[32] {};
          std::memcpy(wire,&reply,sizeof(reply));
          xcb_send_event(x.c,false,req.requestor,0,wire);
          xcb_flush(x.c);
        });
      }
    };
    enum class NotifyStatus { Ok, Refused, Timeout };

    NotifyStatus wait_selection_notify(
        Connection &x,
        xcb_atom_t expected_target,
        std::chrono::steady_clock::time_point end) {
      pollfd fd {xcb_get_file_descriptor(x.c), POLLIN, 0};
      while (!xcb_connection_has_error(x.c)) {
        while (auto event = owned(xcb_poll_for_event(x.c))) {
          if ((event->response_type & 127) != XCB_SELECTION_NOTIFY) continue;
          const auto *note = reinterpret_cast<xcb_selection_notify_event_t *>(event.get());
          if (note->selection != x.clipboard || note->target != expected_target) continue;
          return note->property == x.value ? NotifyStatus::Ok : NotifyStatus::Refused;
        }
        const auto now = std::chrono::steady_clock::now();
        if (now >= end) break;
        const auto remaining_ms = std::chrono::duration_cast<std::chrono::milliseconds>(end - now).count();
        const int wait_ms = remaining_ms > 50 ? 50 : (remaining_ms > 0 ? int(remaining_ms) : 1);
        if (poll(&fd, 1, wait_ms) < 0 && errno != EINTR) break;
      }
      return NotifyStatus::Timeout;
    }

    Owner &local_owner() { static Owner owner; return owner; }
  }

  std::optional<std::string> read_text(bool automatic) {
    Connection x;
    auto source = x.owner();
    if (!source) return {};
    auto &own = local_owner();
    if (source == own.loop.x.id) {
      if (automatic) return {};
      std::lock_guard guard(own.lock);
      return own.text;
    }
    const auto end = std::chrono::steady_clock::now() + std::chrono::milliseconds(300);

    xcb_convert_selection(x.c, x.id, x.clipboard, x.targets, x.value, XCB_CURRENT_TIME);
    xcb_flush(x.c);
    const auto targets_status = wait_selection_notify(x, x.targets, end);
    if (targets_status == NotifyStatus::Timeout) return {};
    if (targets_status == NotifyStatus::Ok) {
      auto reply = owned(xcb_get_property_reply(x.c, xcb_get_property(x.c, true, x.id, x.value,
          XCB_ATOM_ATOM, 0, 1024), nullptr));
      if (!reply || reply->type != XCB_ATOM_ATOM || reply->format != 32 || reply->bytes_after) return {};
      const auto *atoms = static_cast<const xcb_atom_t *>(xcb_get_property_value(reply.get()));
      const auto count = size_t(xcb_get_property_value_length(reply.get())) / sizeof(xcb_atom_t);
      bool has_utf8 = false;
      for (size_t i = 0; i < count; ++i) {
        if (atoms[i] == x.password_hint || atoms[i] == x.uri_list) return {};
        if (atoms[i] == x.utf8) has_utf8 = true;
      }
      if (!has_utf8) return {};
    }

    xcb_convert_selection(x.c, x.id, x.clipboard, x.utf8, x.value, XCB_CURRENT_TIME);
    xcb_flush(x.c);
    if (wait_selection_notify(x, x.utf8, end) != NotifyStatus::Ok) return {};
    auto reply = owned(xcb_get_property_reply(x.c, xcb_get_property(x.c, true, x.id, x.value,
        x.utf8, 0, max_text_bytes / 4), nullptr));
    if (!reply || reply->type != x.utf8 || reply->format != 8 || reply->bytes_after) return {};
    int n = xcb_get_property_value_length(reply.get());
    if (n <= 0 || size_t(n) > max_text_bytes) return {};
    return std::string(static_cast<const char *>(xcb_get_property_value(reply.get())), size_t(n));
  }

  bool write_text(std::string_view text, bool) {
    if (text.empty() || text.size() > max_text_bytes || text.find('\0') != std::string_view::npos) return false;
    auto &own = local_owner();
    auto &x = own.loop.x;
    if (!own.loop.thread.joinable() || xcb_connection_has_error(x.c)) return false;
    std::lock_guard guard(own.lock);
    own.text.assign(text);
    xcb_set_selection_owner(x.c,x.id,x.clipboard,XCB_CURRENT_TIME);
    xcb_flush(x.c);
    return x.owner() == x.id;
  }

  struct Listener::Impl {
    EventLoop loop;
    explicit Impl(std::function<void()> fn) {
      auto &x = loop.x;
      if (!x.id) return;
      const auto *plugin = xcb_get_extension_data(x.c, &xcb_xfixes_id);
      if (!plugin || !plugin->present) return;
      auto version = owned(xcb_xfixes_query_version_reply(x.c,xcb_xfixes_query_version(x.c,2,0),nullptr));
      if (!version) return;
      xcb_xfixes_select_selection_input(x.c,x.id,x.clipboard,XCB_XFIXES_SELECTION_EVENT_MASK_SET_SELECTION_OWNER);
      xcb_flush(x.c);
      loop.start([notify=std::move(fn), event=plugin->first_event](const xcb_generic_event_t &raw) {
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
