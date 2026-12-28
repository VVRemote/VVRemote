#pragma once

#include <X11/Xatom.h>
#include <X11/extensions/XTest.h>
#include <future>
#include <vector>

// Only included by the Xvfb harness. Act as a synthetic selection owner and
// count text requests independently of whether the reader returns any data.
static int test_x11_selection(Display *display, Window root) {
  const Atom clipboard = XInternAtom(display, "CLIPBOARD", False);
  const Atom utf8 = XInternAtom(display, "UTF8_STRING", False);
  const Atom targets = XInternAtom(display, "TARGETS", False);
  const Window owner = XCreateSimpleWindow(display, root, 0, 0, 1, 1, 0, 0, 0);
  XSetSelectionOwner(display, clipboard, owner, CurrentTime);
  CHECK(XGetSelectionOwner(display, clipboard) == owner);
  auto check = [&](const char *extra, bool automatic, bool change, bool malformed,
                   std::string_view payload, int expected_reads, bool expect_text) {
    unsigned requests = 0;
    int reads = 0;
    auto read = std::async(std::launch::async, [automatic] { return vibe::clipboard::read_text(automatic); });
    while (read.wait_for(1ms) != std::future_status::ready) {
      XEvent event {};
      if (!XCheckTypedEvent(display, SelectionRequest, &event)) continue;
      const auto &req = event.xselectionrequest;
      if (req.owner != owner || req.selection != clipboard) return false;
      XEvent reply {};
      auto &note = reply.xselection;
      note.type = SelectionNotify;
      note.display = display;
      note.requestor = req.requestor;
      note.selection = req.selection;
      note.target = req.target;
      note.time = req.time;
      note.property = req.property;
      if (req.target == targets) {
        ++requests;
        Atom types[] {targets, utf8, extra ? XInternAtom(display, extra, False) : None};
        XChangeProperty(display, req.requestor, req.property, malformed ? utf8 : XA_ATOM,
                        32, PropModeReplace, reinterpret_cast<unsigned char *>(types), extra ? 3 : 2);
      } else if (req.target == utf8) {
        ++reads;
        XChangeProperty(display, req.requestor, req.property, utf8, 8, PropModeReplace,
                        reinterpret_cast<const unsigned char *>(payload.data()), int(payload.size()));
      } else return false;
      if (change) XGrabServer(display);
      XSendEvent(display, req.requestor, False, 0, &reply);
      if (change) {
        XSetSelectionOwner(display, clipboard, owner, CurrentTime);
        XUngrabServer(display);
      }
      XFlush(display);
    }
    const auto result = read.get();
    return requests == 1 && reads == expected_reads &&
           (expect_text ? result && *result == payload : !result);
  };
  for (bool automatic : {false, true}) {
    for (const char *hint : {"x-kde-passwordManagerHint", "application/x-keepassxc",
                             "application/x-sensitive", "org.nspasteboard.ConcealedType",
                             "text/uri-list", "x-special/gnome-copied-files"})
      CHECK(check(hint, automatic, false, false, "synthetic", 0, false));
    CHECK(check(nullptr, automatic, false, true, "synthetic", 0, false));
    CHECK(check(nullptr, automatic, true, false, "synthetic", 0, false));
    CHECK(check("text/plain", automatic, false, false, "ordinary", 1, true));
    CHECK(check(nullptr, automatic, false, false, std::string_view("a\0b", 3), 1, false));
    CHECK(check(nullptr, automatic, false, false, "\xf0\x80\x80\x80", 1, false));
    CHECK(check("application/x-vvremote-received-text", automatic, false, false,
                "received", automatic ? 0 : 1, !automatic));
  }
  XDestroyWindow(display, owner);
  return 0;
}

static int test_x11_input(Display *display, Window root, HostOsBridge &bridge, const StreamViewport &view) {
  auto held = [&](KeySym symbol) {
    char state[32] {};
    const auto code = XKeysymToKeycode(display, symbol);
    return XQueryKeymap(display, state) && (state[code / 8] & (1 << (code % 8)));
  };
  auto buttons = [&]() {
    Window r, child;
    int x, y, wx, wy;
    unsigned state = 0;
    return XQueryPointer(display, root, &r, &child, &x, &y, &wx, &wy, &state)
        ? int(state & (Button1Mask | Button2Mask | Button3Mask)) : -1;
  };
  auto released = [&] { return !held(XK_Control_L) && !held(XK_a) && buttons() == 0; };
  XSync(display, True);
  for (int action = 0; action < 4; ++action) {
    bridge.inject_keyboard_key(0xa2, false, 0);
    bridge.inject_keyboard_key(0x41, false, 0);
    bridge.inject_mouse_button(1, false);
    bridge.inject_mouse_button(3, false);
    CHECK(until([&] { return held(XK_Control_L) && held(XK_a) && buttons() == (Button1Mask | Button3Mask); }));
    if (action == 0) bridge.clear_held_inputs();
    if (action == 1) bridge.set_input_paused(true);
    if (action == 2) bridge.make_live_input_sinks({}).on_cancel_all_pointers();
    if (action == 3) bridge.set_stream_viewport({});
    CHECK(until(released));
    bridge.clear_held_inputs();
    if (action == 1 || action == 3) {
      bridge.inject_mouse_button(1, false);
      bridge.inject_keyboard_key(0x41, false, 0);
      bridge.tick_held_inputs();
      CHECK(released());
      bridge.set_input_paused(false);
      bridge.set_stream_viewport(view);
    }
  }
  // Destruction must release injected keys and buttons without requiring
  // an explicit disconnect from the transport.
  {
    HostOsBridge temporary;
    temporary.set_stream_viewport(view);
    temporary.inject_keyboard_key(0x41, false, 0);
    temporary.inject_mouse_button(1, false);
    CHECK(until([&]{ return held(XK_a) && buttons() == Button1Mask; }));
  }
  CHECK(until(released));
  // A press from a second synthetic X client must survive our cleanup.
  const auto key = XKeysymToKeycode(display, XK_b);
  CHECK(XTestFakeKeyEvent(display, key, True, CurrentTime));
  CHECK(XTestFakeButtonEvent(display, 2, True, CurrentTime));
  XSync(display, False);
  bridge.inject_keyboard_key(0x42, false, 0);
  bridge.inject_mouse_button(2, false);
  bridge.clear_held_inputs();
  CHECK(held(XK_b) && buttons() == Button2Mask);
  CHECK(XTestFakeKeyEvent(display, key, False, CurrentTime));
  CHECK(XTestFakeButtonEvent(display, 2, False, CurrentTime));
  XSync(display, True);

  int first = 0, last = 0;
  XDisplayKeycodes(display, &first, &last);
  auto keymap = [&] {
    int width = 0;
    auto *map = XGetKeyboardMapping(display, KeyCode(first), last - first + 1, &width);
    std::vector<KeySym> copy;
    if (map) {
      copy.assign(map, map + (last - first + 1) * width);
      XFree(map);
    }
    return copy;
  };
  const auto before = keymap();
  CHECK(!before.empty());
  const Atom clipboard = XInternAtom(display, "CLIPBOARD", False);
  const auto source = XGetSelectionOwner(display, clipboard);
  CHECK(source != None);
  bridge.inject_unicode_utf8("a\xe4\xb8\xad\xf0\x9f\x9a\x80\xe4\xb8\xad\r\n");
  XEvent event {};
  const KeySym expected[] {XK_a, 0x01004e2d, 0x0101f680, 0x01004e2d, XK_Return};
  for (auto sym : expected) {
    CHECK(until([&] { return XCheckTypedEvent(display, KeyPress, &event); }));
    const auto code = event.xkey.keycode;
    int width = 0;
    auto *row = XGetKeyboardMapping(display, KeyCode(code), 1, &width);
    CHECK(row && width > 0 && row[0] == sym);
    XFree(row);
    CHECK(until([&] { return XCheckTypedEvent(display, KeyRelease, &event); }));
    CHECK(event.xkey.keycode == code);
  }
  CHECK(until([&] { bridge.tick_held_inputs(); return keymap() == before; }));
  CHECK(XGetSelectionOwner(display, clipboard) == source);
  CHECK(vibe::clipboard::read_text(false).value_or("") == "remote");
  for (auto invalid : {"a\xc0\x80", "b\xed\xa0\x80", "c\xf4\x90\x80\x80", "d\xe4\xb8", "e\x1b"})
    bridge.inject_unicode_utf8(invalid);
  CHECK(!XCheckTypedEvent(display, KeyPress, &event));
  CHECK(keymap() == before && XGetSelectionOwner(display, clipboard) == source);
  for (bool cancel : {true, false}) {
    bridge.inject_unicode_utf8(std::string(129, 'a'));
    for (int i = 0; i < 128; ++i) {
      CHECK(until([&]{ return XCheckTypedEvent(display, KeyPress, &event); }));
      CHECK(until([&]{ return XCheckTypedEvent(display, KeyRelease, &event); }));
    }
    if (cancel) bridge.clear_held_inputs();
    bridge.tick_held_inputs();
    if (cancel) {
      CHECK(!XCheckTypedEvent(display, KeyPress, &event));
    } else {
      CHECK(until([&]{ return XCheckTypedEvent(display, KeyPress, &event); }));
      CHECK(until([&]{ return XCheckTypedEvent(display, KeyRelease, &event); }));
    }
  }
  return 0;
}
