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

  // Binary image/png read & write, including ICCCM INCR transfer (> 512 KiB).
  auto make_png = [](std::size_t size) {
    static constexpr uint8_t kMagic[8] {0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A};
    std::vector<uint8_t> bytes(size);
    std::memcpy(bytes.data(), kMagic, sizeof(kMagic));
    for (std::size_t i = sizeof(kMagic); i < size; ++i) {
      bytes[i] = static_cast<uint8_t>((i * 73u + 19u) & 0xffu);
    }
    return bytes;
  };
  auto write_file = [](const char *path, const std::vector<uint8_t> &bytes) {
    FILE *f = std::fopen(path, "wb");
    if (!f) return false;
    const bool ok = std::fwrite(bytes.data(), 1, bytes.size(), f) == bytes.size();
    std::fclose(f);
    return ok;
  };
  auto read_file = [](const char *path) {
    std::vector<uint8_t> out;
    FILE *f = std::fopen(path, "rb");
    if (!f) return out;
    std::fseek(f, 0, SEEK_END);
    const long sz = std::ftell(f);
    std::fseek(f, 0, SEEK_SET);
    if (sz > 0) {
      out.resize(static_cast<std::size_t>(sz));
      if (std::fread(out.data(), 1, out.size(), f) != out.size()) out.clear();
    }
    std::fclose(f);
    return out;
  };

  // 1. Small PNG read (xclip -> read_payload) and write (write_payload -> xclip).
  const auto small_png = make_png(4096);
  CHECK(write_file("/tmp/vv_test_small_in.png", small_png));
  const auto before_small = changes.load();
  CHECK(std::system("xclip -selection clipboard -t image/png -in /tmp/vv_test_small_in.png") == 0);
  CHECK(until([&]{return changes.load() > before_small;}));
  auto got_small = vibe::clipboard::read_payload(true);
  CHECK(got_small && got_small->is_png() && got_small->data == small_png);

  // 2. Large PNG (> 512 KiB) ICCCM INCR transfer: xclip -> read_payload, and write_payload -> xclip.
  const auto big_png = make_png(600u * 1024u + 137u);
  CHECK(write_file("/tmp/vv_test_big_in.png", big_png));
  const auto before_big = changes.load();
  CHECK(std::system("xclip -selection clipboard -t image/png -in /tmp/vv_test_big_in.png") == 0);
  CHECK(until([&]{return changes.load() > before_big;}));
  auto got_big = vibe::clipboard::read_payload(true);
  CHECK(got_big && got_big->is_png() && got_big->data == big_png);

  const auto count_before_write = changes.load();
  CHECK(vibe::clipboard::write_payload(
    vibe::clipboard::ClipboardPayload {std::string(vibe::clipboard::mime_image_png), big_png}, true));
  CHECK(!vibe::clipboard::read_payload(true).has_value() && changes.load() == count_before_write);
  auto manual_big = vibe::clipboard::read_payload(false);
  CHECK(manual_big && manual_big->is_png() && manual_big->data == big_png);
  CHECK(std::system("xclip -selection clipboard -t image/png -out > /tmp/vv_test_big_out.png") == 0);
  CHECK(read_file("/tmp/vv_test_big_out.png") == big_png);

  // 3. File-list clipboard (text/uri-list) must be rejected.
  const auto before_uri = changes.load();
  CHECK(std::system("printf 'file:///tmp/vv_test_big_in.png\\r\\n' | xclip -selection clipboard -t text/uri-list -in") == 0);
  CHECK(until([&]{return changes.load() > before_uri;}));
  CHECK(!vibe::clipboard::read_payload(true).has_value());

  std::remove("/tmp/vv_test_small_in.png");
  std::remove("/tmp/vv_test_big_in.png");
  std::remove("/tmp/vv_test_big_out.png");
  XCloseDisplay(display);
  std::puts("[PASS] Linux capture, retry, cursor, viewport, touch cancellation, keyboard, wheel and clipboard (UTF-8 + PNG INCR)");
}
