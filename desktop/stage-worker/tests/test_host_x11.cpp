// Only run under the isolated Xvfb display set up by CTest.
#include "clipboard_platform.h"
#include "host_os_bridge.h"
#include "host_screen_capture.h"
#include <atomic>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <memory>
#include <mutex>
#include <thread>
#include <vector>
#include <poll.h>
#include <sys/eventfd.h>
#include <unistd.h>
#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <X11/keysym.h>
#include <xcb/xcb.h>

using namespace vibe::host_daemon;
using namespace std::chrono_literals;

#define CHECK(c) do { if (!(c)) { std::fprintf(stderr,"X11 check failed at %d: %s\n",__LINE__,#c); return 1; } } while(false)

template<class F> static bool until(F test) {
  const auto deadline = std::chrono::steady_clock::now() + 2s;
  do {
    if (test()) return true;
    std::this_thread::sleep_for(5ms);
  } while (std::chrono::steady_clock::now() < deadline);
  return false;
}

struct MockClipboardOwner {
  xcb_connection_t *c = nullptr;
  xcb_window_t win = XCB_NONE;
  int stop_fd = -1;
  std::thread thread;

  static xcb_atom_t intern(xcb_connection_t *conn, const char *name) {
    auto *r = xcb_intern_atom_reply(
        conn, xcb_intern_atom(conn, 0, uint16_t(std::strlen(name)), name), nullptr);
    const xcb_atom_t a = r ? r->atom : XCB_NONE;
    std::free(r);
    return a;
  }

  MockClipboardOwner(std::vector<std::string> extra_target_names, std::string payload) {
    int screen = 0;
    c = xcb_connect(nullptr, &screen);
    if (!c || xcb_connection_has_error(c)) return;
    auto it = xcb_setup_roots_iterator(xcb_get_setup(c));
    while (screen-- && it.rem) xcb_screen_next(&it);
    if (!it.rem) return;
    const xcb_atom_t clip = intern(c, "CLIPBOARD");
    const xcb_atom_t targets = intern(c, "TARGETS");
    const xcb_atom_t utf8 = intern(c, "UTF8_STRING");
    std::vector<xcb_atom_t> offered {targets, utf8};
    for (const auto &name : extra_target_names) {
      offered.push_back(intern(c, name.c_str()));
    }
    win = xcb_generate_id(c);
    xcb_create_window(c, XCB_COPY_FROM_PARENT, win, it.data->root, 0, 0, 1, 1, 0,
                      XCB_WINDOW_CLASS_INPUT_ONLY, XCB_COPY_FROM_PARENT, 0, nullptr);
    xcb_set_selection_owner(c, win, clip, XCB_CURRENT_TIME);
    xcb_flush(c);
    stop_fd = eventfd(0, EFD_CLOEXEC | EFD_NONBLOCK);
    thread = std::thread([this, clip, targets, utf8, offered = std::move(offered), payload = std::move(payload)] {
      pollfd fds[2] {{xcb_get_file_descriptor(c), POLLIN, 0}, {stop_fd, POLLIN, 0}};
      while (!xcb_connection_has_error(c)) {
        while (auto *raw = xcb_poll_for_event(c)) {
          if ((raw->response_type & 127) == XCB_SELECTION_REQUEST) {
            const auto &req = *reinterpret_cast<const xcb_selection_request_event_t *>(raw);
            if (req.selection == clip) {
              const xcb_atom_t prop = req.property ? req.property : req.target;
              xcb_selection_notify_event_t reply {};
              reply.response_type = XCB_SELECTION_NOTIFY;
              reply.time = req.time;
              reply.requestor = req.requestor;
              reply.selection = req.selection;
              reply.target = req.target;
              if (req.target == targets) {
                xcb_change_property(c, XCB_PROP_MODE_REPLACE, req.requestor, prop, XCB_ATOM_ATOM, 32,
                                    uint32_t(offered.size()), offered.data());
                reply.property = prop;
              } else if (req.target == utf8) {
                xcb_change_property(c, XCB_PROP_MODE_REPLACE, req.requestor, prop, utf8, 8,
                                    uint32_t(payload.size()), payload.data());
                reply.property = prop;
              }
              char wire[32] {};
              std::memcpy(wire, &reply, sizeof(reply));
              xcb_send_event(c, 0, req.requestor, 0, wire);
              xcb_flush(c);
            }
          }
          std::free(raw);
        }
        const int rc = poll(fds, 2, 50);
        if (rc < 0 && errno == EINTR) continue;
        if (fds[1].revents || (fds[0].revents & (POLLERR | POLLHUP | POLLNVAL))) break;
      }
    });
  }

  ~MockClipboardOwner() {
    if (stop_fd >= 0) {
      uint64_t one = 1;
      const auto wrote = ::write(stop_fd, &one, sizeof(one));
      (void)wrote;
      if (thread.joinable()) thread.join();
      ::close(stop_fd);
    }
    if (c) xcb_disconnect(c);
  }
};

int main() {
  const auto *allow = std::getenv("VIBE_TEST_X11");
  CHECK(allow && std::string_view(allow) == "1");
  CHECK(XInitThreads());
  auto *display = XOpenDisplay(nullptr);
  CHECK(display);
  const auto root = DefaultRootWindow(display);
  auto mode = HostSessionDisplay::physical_mode();
  CHECK(mode[0] == 640 && mode[1] == 480);
  HostScreenCapturer capture;
  CapturedDesktopFrame frame;
  auto paint = [&](unsigned long color) {
    XSetWindowBackground(display,root,color);
    XClearWindow(display,root);
    XSync(display,False);
  };
  paint(0x00b597);
  CHECK(capture.capture_stream_frame(0,frame,{}));
  CHECK(frame.source_changed && frame.width == 640 && frame.height == 480 && !frame.is_duplicate_idle);
  CHECK(frame.bgra_pixels[0] == 0x97 && frame.bgra_pixels[1] == 0xb5 && frame.bgra_pixels[2] == 0);
  capture.committed();
  CHECK(capture.capture_stream_frame(0,frame,{}) && frame.is_duplicate_idle);
  paint(0xca7031);
  CHECK(capture.capture_stream_frame(0,frame,{}) && !frame.is_duplicate_idle);
  // The first copy exceeded its deadline. An unchanged X11 screen must be retried.
  CHECK(capture.capture_stream_frame(0,frame,{}) && !frame.is_duplicate_idle);
  capture.committed();
  CHECK(capture.capture_stream_frame(0,frame,{}) && frame.is_duplicate_idle);
  StreamCaptureOptions with_cursor {};
  with_cursor.composite_cursor = true;
  CHECK(capture.capture_stream_frame(0,frame,with_cursor) && !frame.is_duplicate_idle);
  capture.committed();
  CHECK(capture.capture_stream_frame(0,frame,with_cursor) && frame.is_duplicate_idle);

  HostOsBridge bridge;
  auto sinks = bridge.make_live_input_sinks({});
  StreamViewport view {0,0,640,480};
  view.fit(1280,720);
  bridge.set_stream_viewport(view);
  XSelectInput(display,root,ButtonPressMask|ButtonReleaseMask|KeyPressMask|KeyReleaseMask);
  XSetInputFocus(display,root,RevertToPointerRoot,CurrentTime);
  XSync(display,False);
  auto pointer = [&](int x, int y, bool down) {
    Window r, child;
    int px,py,wx,wy;
    unsigned mask;
    return XQueryPointer(display,root,&r,&child,&px,&py,&wx,&wy,&mask) &&
        std::abs(px-x)<=1 && std::abs(py-y)<=1 && bool(mask & Button1Mask)==down;
  };
  vibe::quic::TouchFramePacket touch {};
  VibeCTouchContact finger {};
  finger.pointer_id = 118;
  finger.phase = VSP_TOUCH_PHASE_DOWN;
  finger.tool_type = VSP_TOUCH_TOOL_FINGER;
  finger.norm_x = .125f;
  finger.norm_y = .25f;
  touch.contacts.push_back(finger);
  sinks.on_touch_frame(touch);
  CHECK(until([&]{return pointer(0,120,true);}));
  touch.contacts.front().phase = VSP_TOUCH_PHASE_MOVE;
  touch.contacts.front().norm_x = .875f;
  sinks.on_touch_frame(touch);
  CHECK(until([&]{return pointer(639,120,true);}));
  bridge.set_input_paused(true);
  CHECK(until([&]{return pointer(639,120,false);}));
  bridge.inject_absolute_mouse(10,10);
  CHECK(pointer(639,120,false));
  bridge.set_input_paused(false);
  XEvent e {};
  for (auto [vk,key] : {std::pair{0x41,XK_a}, {0xbe,XK_period}, {0x10d,XK_KP_Enter}}) {
    bridge.inject_keyboard_key(vk,false,0);
    bridge.inject_keyboard_key(vk,true,0);
    CHECK(until([&]{return XCheckTypedEvent(display,KeyPress,&e);}));
    CHECK(e.xkey.keycode == XKeysymToKeycode(display,key));
    CHECK(until([&]{return XCheckTypedEvent(display,KeyRelease,&e);}));
  }
  XSync(display,True);
  for (int i=0;i<3;++i) bridge.inject_vertical_scroll(30);
  CHECK(!XCheckTypedEvent(display,ButtonPress,&e));
  bridge.inject_vertical_scroll(30);
  CHECK(until([&]{return XCheckTypedEvent(display,ButtonPress,&e);}));
  CHECK(e.xbutton.button == 4);
  CHECK(until([&]{return XCheckTypedEvent(display,ButtonRelease,&e);}));
  CHECK(!XCheckTypedEvent(display,ButtonPress,&e));

  std::atomic<unsigned> changes {};
  vibe::clipboard::Listener listener([&]{++changes;});
  CHECK(listener.ready());
  CHECK(std::system("printf 'local' | xclip -selection clipboard -in") == 0);
  CHECK(until([&]{return changes.load()>0;}));
  CHECK(vibe::clipboard::read_text(true).value_or("") == "local");
  const auto count = changes.load();
  CHECK(vibe::clipboard::write_text("remote",true));
  CHECK(std::system("test \"$(xclip -selection clipboard -out)\" = remote") == 0);
  CHECK(!vibe::clipboard::read_text(true).has_value() && changes.load()==count);
  CHECK(vibe::clipboard::read_text(false).value_or("") == "remote");

  // 1. Clipboard TARGETS secret & file URI filtering
  {
    MockClipboardOwner secret_owner({"x-kde-passwordManagerHint"}, "TopSecretPassword");
    CHECK(until([&] { return !vibe::clipboard::read_text(true).has_value(); }));
    CHECK(!vibe::clipboard::read_text(false).has_value());
  }
  {
    MockClipboardOwner uri_owner({"text/uri-list"}, "file:///tmp/example.txt");
    CHECK(!vibe::clipboard::read_text(true).has_value());
    CHECK(!vibe::clipboard::read_text(false).has_value());
  }
  {
    MockClipboardOwner normal_owner({}, "plain-utf8-ok");
    const auto t0 = std::chrono::steady_clock::now();
    const auto got = vibe::clipboard::read_text(true);
    const auto elapsed_ms = std::chrono::duration_cast<std::chrono::milliseconds>(
        std::chrono::steady_clock::now() - t0).count();
    CHECK(got.has_value() && *got == "plain-utf8-ok" && elapsed_ms < 300);
  }

  // 2. Native X11 Unicode typing (ASCII, shifted, Latin-1, CJK, emoji) without touching clipboard
  {
    CHECK(std::system("printf 'keep-clipboard-intact' | xclip -selection clipboard -in") == 0);
    CHECK(vibe::clipboard::read_text(true).value_or("") == "keep-clipboard-intact");

    XSync(display, True);
    std::atomic<bool> listen_stop {false};
    std::mutex ev_mtx;
    std::vector<KeySym> received_syms;
    std::atomic<unsigned> key_releases {0};
    std::thread listener_thread([&] {
      auto *dpy2 = XOpenDisplay(nullptr);
      if (!dpy2) return;
      const auto root2 = DefaultRootWindow(dpy2);
      XSelectInput(dpy2, root2, KeyPressMask | KeyReleaseMask);
      XSync(dpy2, False);
      const KeyCode shift_l = XKeysymToKeycode(dpy2, XK_Shift_L);
      const KeyCode shift_r = XKeysymToKeycode(dpy2, XK_Shift_R);
      pollfd pfd {ConnectionNumber(dpy2), POLLIN, 0};
      while (!listen_stop.load(std::memory_order_acquire)) {
        while (XPending(dpy2) > 0) {
          XEvent ev {};
          XNextEvent(dpy2, &ev);
          if (ev.type == MappingNotify) {
            XRefreshKeyboardMapping(&ev.xmapping);
          } else if (ev.type == KeyPress) {
            if (ev.xkey.keycode == shift_l || ev.xkey.keycode == shift_r) continue;
            const int level = (ev.xkey.state & ShiftMask) ? 1 : 0;
            KeySym ks = XLookupKeysym(&ev.xkey, level);
            if (ks == NoSymbol && level == 1) {
              KeySym base = XLookupKeysym(&ev.xkey, 0);
              KeySym lower = NoSymbol, upper = NoSymbol;
              XConvertCase(base, &lower, &upper);
              ks = upper;
            }
            std::lock_guard<std::mutex> guard(ev_mtx);
            received_syms.push_back(ks);
          } else if (ev.type == KeyRelease) {
            if (ev.xkey.keycode == shift_l || ev.xkey.keycode == shift_r) continue;
            key_releases.fetch_add(1, std::memory_order_relaxed);
          }
        }
        (void)poll(&pfd, 1, 10);
      }
      XCloseDisplay(dpy2);
    });
    std::this_thread::sleep_for(30ms);

    bridge.inject_unicode_utf8("Hi! \xC3\xA9\xE4\xB8\xAD\xE6\x96\x87\xF0\x9F\x98\x80");
    const std::vector<KeySym> expected {
      XK_H, XK_i, XK_exclam, XK_space, 0x00E9UL, 0x01004E2DUL, 0x01006587UL, 0x0101F600UL
    };
    const bool got_all = until([&] {
      std::lock_guard<std::mutex> guard(ev_mtx);
      return received_syms.size() >= expected.size() && key_releases.load() >= expected.size();
    });
    listen_stop.store(true, std::memory_order_release);
    listener_thread.join();
    CHECK(got_all);
    {
      std::lock_guard<std::mutex> guard(ev_mtx);
      CHECK(received_syms == expected);
    }
    CHECK(vibe::clipboard::read_text(true).value_or("") == "keep-clipboard-intact");
  }

  // 3. Held X11 keys & mouse buttons released on cancel, pause, and destructor
  {
    XSync(display, True);
    bridge.inject_keyboard_key(0x10, false, 0);  // Shift_L down
    bridge.inject_keyboard_key(0x41, false, 0);  // 'A' down
    bridge.inject_mouse_button(1, false);        // Left button down
    bridge.inject_mouse_button(3, false);        // Right button down
    bridge.inject_vertical_scroll(60);           // Partial scroll accumulator
    CHECK(until([&] { return XCheckTypedEvent(display, KeyPress, &e); }));
    CHECK(until([&] { return XCheckTypedEvent(display, KeyPress, &e); }));
    CHECK(until([&] { return XCheckTypedEvent(display, ButtonPress, &e); }));
    CHECK(until([&] { return XCheckTypedEvent(display, ButtonPress, &e); }));

    sinks.on_cancel_all_pointers();
    const KeyCode kc_shift = XKeysymToKeycode(display, XK_Shift_L);
    const KeyCode kc_a = XKeysymToKeycode(display, XK_a);
    bool rel_shift = false, rel_a = false, rel_b1 = false, rel_b3 = false;
    CHECK(until([&] {
      while (XCheckMaskEvent(display, KeyReleaseMask | ButtonReleaseMask, &e)) {
        if (e.type == KeyRelease) {
          if (e.xkey.keycode == kc_shift) rel_shift = true;
          if (e.xkey.keycode == kc_a) rel_a = true;
        } else if (e.type == ButtonRelease) {
          if (e.xbutton.button == 1) rel_b1 = true;
          if (e.xbutton.button == 3) rel_b3 = true;
        }
      }
      return rel_shift && rel_a && rel_b1 && rel_b3;
    }));
    // Wheel accumulator was reset by clear_held_inputs, so +60 must not fire a click.
    XSync(display, True);
    bridge.inject_vertical_scroll(60);
    std::this_thread::sleep_for(25ms);
    CHECK(!XCheckTypedEvent(display, ButtonPress, &e));

    // Destructor must release any remaining held keys and buttons.
    {
      HostOsBridge temp_bridge;
      temp_bridge.inject_keyboard_key(0x41, false, 0);
      temp_bridge.inject_mouse_button(3, false);
      CHECK(until([&] { return XCheckTypedEvent(display, KeyPress, &e); }));
      CHECK(until([&] { return XCheckTypedEvent(display, ButtonPress, &e); }));
    }
    bool dtor_key = false, dtor_btn = false;
    CHECK(until([&] {
      while (XCheckMaskEvent(display, KeyReleaseMask | ButtonReleaseMask, &e)) {
        if (e.type == KeyRelease && e.xkey.keycode == kc_a) dtor_key = true;
        if (e.type == ButtonRelease && e.xbutton.button == 3) dtor_btn = true;
      }
      return dtor_key && dtor_btn;
    }));
  }

  XCloseDisplay(display);
  std::puts("[PASS] Linux capture, retry, cursor, viewport, touch cancellation, keyboard, wheel, Unicode, held-input release and clipboard");
}
