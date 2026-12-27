// Only run under the isolated Xvfb display set up by CTest.
#include "clipboard_platform.h"
#include "host_os_bridge.h"
#include "host_screen_capture.h"
#include "host_x11_capture.h"
#include "desktop_patch.h"
#include "performance_features.h"
#include <atomic>
#include <cstdio>
#include <cstdlib>
#include <thread>
#include <X11/Xlib.h>
#include <X11/keysym.h>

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

#include "test_host_x11_capture.h"

#include "test_host_x11_safety.h"

int main() {
  const auto *allow = std::getenv("VIBE_TEST_X11");
  CHECK(allow && std::string_view(allow) == "1");
  CHECK(setenv("XDG_SESSION_TYPE", "x11", 1) == 0 && unsetenv("WAYLAND_DISPLAY") == 0);
  CHECK(XInitThreads());
  auto *display = XOpenDisplay(nullptr);
  CHECK(display);
  const auto root = DefaultRootWindow(display);
  auto mode = HostSessionDisplay::physical_mode();
  CHECK(mode[0] == 640 && mode[1] == 480);
  const bool fallback = std::getenv("VIBE_TEST_X11_FALLBACK") != nullptr;
  CHECK(test_capture(display, root, fallback) == 0);
  if (fallback) {
    XCloseDisplay(display);
    std::puts("[PASS] Linux capture without XDamage and MIT-SHM");
    return 0;
  }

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
  StreamViewport offset {230, 105, 400, 300};
  offset.fit(1280, 720);
  bridge.set_stream_viewport(offset);
  bridge.inject_absolute_mouse(0, 0);
  CHECK(until([&]{ return pointer(230, 105, false); }));
  bridge.inject_absolute_mouse(65535, 65535);
  CHECK(until([&]{ return pointer(629, 404, false); }));
  bridge.set_stream_viewport(view);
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
  CHECK(test_x11_input(display, root, bridge, view) == 0);
  CHECK(test_x11_selection(display, root) == 0);
  XCloseDisplay(display);
  std::puts("[PASS] Linux capture, retry, cursor, viewport, touch cancellation, keyboard, wheel and clipboard");
}
