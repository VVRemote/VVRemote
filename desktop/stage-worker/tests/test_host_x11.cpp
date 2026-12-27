// Only run under the isolated Xvfb display set up by CTest.
#include "clipboard_platform.h"
#include "desktop_patch.h"
#include "frame_pacer.h"
#include "host_os_bridge.h"
#include "host_screen_capture.h"
#include "host_x11_display.h"
#include <atomic>
#include <chrono>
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

  // Verify XRandR monitor enumeration and HostSessionDisplay::configure resolution.
  const auto monitors = enumerate_x11_monitors(display);
  CHECK(!monitors.empty());
  CHECK(monitors[0].width == 640 && monitors[0].height == 480);
  HostSessionDisplay session_display;
  CHECK(session_display.configure(DisplayMode::Mirror, 640, 480, 60, false, {}, false, nullptr, 0));
  CHECK(session_display.viewport().x == monitors[0].x && session_display.viewport().y == monitors[0].y);
  CHECK(session_display.viewport().width == 640 && session_display.viewport().height == 480);

  HostScreenCapturer capture;
  CapturedDesktopFrame frame;
  auto paint = [&](unsigned long color) {
    XSetWindowBackground(display,root,color);
    XClearWindow(display,root);
    XSync(display,False);
  };
  auto paint_rect = [&](int x, int y, unsigned int w, unsigned int h, unsigned long color) {
    GC gc = XCreateGC(display, root, 0, nullptr);
    XSetForeground(display, gc, color);
    XFillRectangle(display, root, gc, x, y, w, h);
    XFreeGC(display, gc);
    XSync(display, False);
  };

  paint(0x00b597);
  CHECK(capture.capture_stream_frame(0,frame,{}));
  CHECK(frame.source_changed && frame.width == 640 && frame.height == 480 && !frame.is_duplicate_idle);
  CHECK(frame.backend_name == "x11-shm");
  CHECK(capture.active_capture_viewport().x == monitors[0].x &&
        capture.active_capture_viewport().y == monitors[0].y &&
        capture.active_capture_viewport().width == 640 &&
        capture.active_capture_viewport().height == 480);
  CHECK(capture.frame_ready_event() != nullptr);
  CHECK(frame.bgra_pixels[0] == 0x97 && frame.bgra_pixels[1] == 0xb5 && frame.bgra_pixels[2] == 0);
  capture.committed();
  CHECK(capture.capture_stream_frame(0,frame,{}) && frame.is_duplicate_idle && frame.changed_permille == 0);

  // Verify XDamage reports a small dirty rectangle and VDP1 DesktopPatch extracts it.
  DesktopPatch patch;
  patch.commit_base(1);
  paint_rect(32, 48, 40, 24, 0x3366cc);
  CHECK(capture.capture_stream_frame(0, frame, {}) && !frame.is_duplicate_idle);
  CHECK(frame.regions.complete && frame.regions.count >= 1);
  CHECK(frame.changed_bounds.left <= 32 && frame.changed_bounds.top <= 48 &&
        frame.changed_bounds.right >= 72 && frame.changed_bounds.bottom >= 72);
  CHECK(frame.changed_permille > 0 && frame.changed_permille < 100);
  const std::size_t patch_px = (48U * 640U + 32U) * 4U;
  CHECK(frame.bgra_pixels[patch_px + 0] == 0xcc && frame.bgra_pixels[patch_px + 1] == 0x66 &&
        frame.bgra_pixels[patch_px + 2] == 0x33);
  patch.observe(frame);
  StreamViewport patch_vp = capture.active_capture_viewport();
  patch_vp.fit(640, 480);
  CHECK(patch.eligible(vibe::video::experiment::multi_rect | vibe::video::experiment::detail_refine));
  CHECK(patch.prepare(frame, patch_vp,
                      vibe::video::experiment::multi_rect | vibe::video::experiment::detail_refine));
  CHECK(!patch.bgra().empty());
  capture.committed();
  CHECK(capture.capture_stream_frame(0, frame, {}) && frame.is_duplicate_idle);

  // Verify non-null frame_ready_event() wakes promptly when XDamage arrives.
  auto *wake = static_cast<vibe::video::LinuxFrameWake *>(capture.frame_ready_event());
  CHECK(wake != nullptr && wake->fd() >= 0);
  const auto wake_start = std::chrono::steady_clock::now();
  std::thread painter([&] {
    std::this_thread::sleep_for(25ms);
    paint_rect(100, 100, 16, 16, 0x11aa22);
  });
  const bool woke = wake->wait_until(wake_start + 500ms);
  const auto wake_elapsed = std::chrono::steady_clock::now() - wake_start;
  painter.join();
  CHECK(woke && wake_elapsed < 300ms);
  CHECK(capture.capture_stream_frame(0, frame, {}) && !frame.is_duplicate_idle);
  capture.committed();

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

  // Verify XGetImage fallback when MIT-SHM is disabled or unavailable.
  CHECK(setenv("VIBE_X11_DISABLE_SHM", "1", 1) == 0);
  HostScreenCapturer fallback_capture;
  CapturedDesktopFrame fallback_frame;
  paint(0x445566);
  CHECK(fallback_capture.capture_stream_frame(0, fallback_frame, {}));
  CHECK(fallback_frame.backend_name == "x11-root");
  CHECK(fallback_frame.width == 640 && fallback_frame.height == 480);
  CHECK(fallback_frame.bgra_pixels[0] == 0x66 && fallback_frame.bgra_pixels[1] == 0x55 &&
        fallback_frame.bgra_pixels[2] == 0x44);
  CHECK(unsetenv("VIBE_X11_DISABLE_SHM") == 0);

  // Verify XRandR 1.5 multi-monitor selection, damage clipping, and viewport origin alignment.
  {
    int rr_major = 0, rr_minor = 0;
    if (XRRQueryVersion(display, &rr_major, &rr_minor) && (rr_major > 1 || (rr_major == 1 && rr_minor >= 5))) {
      const Atom mon_left = XInternAtom(display, "VV_TEST_LEFT", False);
      const Atom mon_right = XInternAtom(display, "VV_TEST_RIGHT", False);
      XRRMonitorInfo *m0 = XRRAllocateMonitor(display, 0);
      m0->name = mon_left; m0->primary = True; m0->x = 0; m0->y = 0; m0->width = 320; m0->height = 480;
      XRRSetMonitor(display, root, m0);
      XRRFreeMonitors(m0);
      XRRMonitorInfo *m1 = XRRAllocateMonitor(display, 0);
      m1->name = mon_right; m1->primary = False; m1->x = 320; m1->y = 0; m1->width = 320; m1->height = 480;
      XRRSetMonitor(display, root, m1);
      XRRFreeMonitors(m1);
      XSync(display, False);

      HostSessionDisplay mon1_disp;
      CHECK(mon1_disp.configure(DisplayMode::Mirror, 320, 480, 60, false, {}, false, nullptr, 1));
      CHECK(mon1_disp.viewport().x == 320 && mon1_disp.viewport().y == 0 &&
            mon1_disp.viewport().width == 320 && mon1_disp.viewport().height == 480);

      HostScreenCapturer mon1_cap;
      CapturedDesktopFrame mon1_frame;
      paint(0x203040);
      CHECK(mon1_cap.capture_stream_frame(1, mon1_frame, {}));
      CHECK(mon1_frame.width == 320 && mon1_frame.height == 480 && mon1_frame.backend_name == "x11-shm");
      CHECK(mon1_cap.active_capture_viewport().x == 320 && mon1_cap.active_capture_viewport().y == 0);
      mon1_cap.committed();
      // Painting on monitor 0 (x < 320) must not dirty monitor 1.
      paint_rect(10, 10, 40, 40, 0xabcdef);
      CHECK(mon1_cap.capture_stream_frame(1, mon1_frame, {}) && mon1_frame.is_duplicate_idle);
      // Painting on monitor 1 (x = 360) must report monitor-local x = 40.
      paint_rect(360, 60, 24, 20, 0x123456);
      CHECK(mon1_cap.capture_stream_frame(1, mon1_frame, {}) && !mon1_frame.is_duplicate_idle);
      CHECK(mon1_frame.changed_bounds.left <= 40 && mon1_frame.changed_bounds.top <= 60 &&
            mon1_frame.changed_bounds.right >= 64 && mon1_frame.changed_bounds.bottom >= 80);
      const std::size_t off = (60U * 320U + 40U) * 4U;
      CHECK(mon1_frame.bgra_pixels[off + 0] == 0x56 && mon1_frame.bgra_pixels[off + 1] == 0x34 &&
            mon1_frame.bgra_pixels[off + 2] == 0x12);
      // Verify StreamViewport pixel mapping preserves monitor 1 origin (x = 320).
      auto mon1_vp = mon1_cap.active_capture_viewport();
      mon1_vp.fit(320, 480);
      CHECK(mon1_vp.pixel_x(0.0f) == 320 && mon1_vp.pixel_x(1.0f) == 639);

      XRRDeleteMonitor(display, root, mon_left);
      XRRDeleteMonitor(display, root, mon_right);
      XSync(display, False);
    }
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
