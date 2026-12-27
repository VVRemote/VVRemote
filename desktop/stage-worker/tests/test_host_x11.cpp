// Only run under the isolated Xvfb display set up by CTest.
#include "clipboard_platform.h"
#include "host_os_bridge.h"
#include "host_screen_capture.h"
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

int main() {
  const auto *allow = std::getenv("VIBE_TEST_X11");
  CHECK(allow && std::string_view(allow) == "1");
  CHECK(XInitThreads());
  auto *display = XOpenDisplay(nullptr);
  CHECK(display);
  const auto root = DefaultRootWindow(display);
  auto mode = HostSessionDisplay::physical_mode();
  CHECK(mode[0] == 640 && mode[1] == 480);
  {
    HostSessionDisplay session_display;
    CHECK(session_display.configure(DisplayMode::ResizePhysical, 640, 480, 60));
    CHECK(session_display.viewport().width == 640 && session_display.viewport().height == 480);
    DisplayScaleSnapshot scale {};
    CHECK(session_display.display_scale(0, 0, scale));
    CHECK(scale.output != 0 && scale.current >= 100 && scale.current <= scale.maximum && scale.maximum <= 500);
    // Requesting an unsupported exact mode must keep the current 640x480 physical mode.
    CHECK(session_display.configure(DisplayMode::ResizePhysical, 1234, 777, 60));
    auto after = HostSessionDisplay::physical_mode();
    CHECK(after[0] == 640 && after[1] == 480);
    session_display.release();
  }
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
  XCloseDisplay(display);
  std::puts("[PASS] Linux capture, retry, cursor, viewport, touch cancellation, keyboard, wheel and clipboard");
}
