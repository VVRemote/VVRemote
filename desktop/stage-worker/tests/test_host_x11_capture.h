#pragma once

#include "host_x11_wake.h"

// Included by the isolated Xvfb test after CHECK and until().
static int test_capture(Display *display, Window root, bool fallback) {
  CHECK(X11Capture::supports_damage() == !fallback);
  const auto names = HostSessionDisplay::output_names();
  CHECK(!names.empty());
  HostSessionDisplay session;
  session.set_output_name(names.front());
  CHECK(session.configure(DisplayMode::Mirror, 1280, 720, 60));
  CHECK(session.capture_ready() && session.output_name() == names.front());
  HostScreenCapturer capture;
  capture.set_stream_output(session);
  CapturedDesktopFrame frame;
  auto paint = [&](unsigned long color) {
    XSetWindowBackground(display, root, color);
    XClearWindow(display, root);
    XSync(display, False);
  };
  paint(0x00b597);
  CHECK(capture.capture_stream_frame(0, frame, {}));
  CHECK(frame.source_changed && frame.width == 640 && frame.height == 480 && !frame.is_duplicate_idle);
  CHECK(frame.bgra_pixels[0] == 0x97 && frame.bgra_pixels[1] == 0xb5 && frame.bgra_pixels[2] == 0);
  CHECK(capture.owns_input(frame) && capture.can_publish(frame, false));
  CHECK(capture.active_capture_viewport() == session.viewport());
  CHECK(capture.active_backend_name() == frame.backend_name);
  if (fallback) {
    CHECK(frame.backend_name == "x11-poll" && !capture.frame_ready_event());
  } else {
    CHECK(frame.backend_name.starts_with("x11-damage") && capture.frame_ready_event());
  }
  std::printf("[X11] %s\n", frame.backend_name.c_str());
  capture.committed();
  CHECK(capture.capture_stream_frame(0, frame, {}) && frame.is_duplicate_idle);
  CHECK(until([&]{ return capture.capture_stream_frame(0, frame, {}) && frame.is_duplicate_idle &&
      frame.avoided_copy_bytes == frame.bgra_pixels.size(); }));
  auto *wake = static_cast<vibe::video::X11FrameWake *>(capture.frame_ready_event());
  if (wake) CHECK(!wake->wait_until(std::chrono::steady_clock::now() + 5ms));

  paint(0xca7031);
  if (wake) CHECK(wake->wait_until(std::chrono::steady_clock::now() + 500ms));
  CHECK(until([&]{ return capture.capture_stream_frame(0, frame, {}) && !frame.is_duplicate_idle; }));
  CHECK(frame.bgra_pixels[0] == 0x31 && frame.bgra_pixels[1] == 0x70 && frame.bgra_pixels[2] == 0xca);
  // A missed budget did not commit the copy. Reuse, but keep it dirty.
  CHECK(capture.capture_stream_frame(0, frame, {}) && !frame.is_duplicate_idle && !frame.source_changed);
  CHECK(frame.changed_permille == 1000);
  if (!fallback) CHECK(frame.avoided_copy_bytes == frame.bgra_pixels.size());
  capture.committed();
  CHECK(capture.capture_stream_frame(0, frame, {}) && frame.is_duplicate_idle);

  auto point = [&](int x, int y) {
    auto gc = XCreateGC(display, root, 0, nullptr);
    XSetForeground(display, gc, 0x00b597);
    XFillRectangle(display, root, gc, x, y, 1, 1);
    XFreeGC(display, gc);
    XSync(display, False);
  };
  point(300, 90);
  CHECK(until([&]{ return capture.capture_stream_frame(0, frame, {}) && !frame.is_duplicate_idle; }));
  CHECK(frame.bgra_pixels[90 * frame.stride_bytes + 300 * 4] == 0x97 && frame.bgra_pixels[0] == 0x31);
  const DesktopRect first {300, 90, 301, 91};
  CHECK(frame.changed_bounds == first && frame.changed_permille == 1);
  if (!fallback) CHECK(frame.avoided_copy_bytes > 0);
  point(639, 479);
  CHECK(until([&]{ return capture.capture_stream_frame(0, frame, {}) &&
      frame.bgra_pixels[frame.bgra_pixels.size() - 4] == 0x97; }));
  CHECK(frame.changed_bounds.contains(first) && frame.changed_bounds.right == 640);
  DesktopPatch patch;
  constexpr auto features = vibe::video::experiment::multi_rect | vibe::video::experiment::detail_refine;
  if (!fallback) {
    CHECK(frame.regions.count == 2);
    patch.commit_base(11);
    patch.observe(frame);
    CHECK(patch.prepare(frame, session.viewport(), features) && patch.multiple());
    CHECK(patch.geometry()[1] == 2 && !patch.moved());
    const auto &bgra = patch.bgra();
    CHECK(bgra.size() == 2 * (vibe::video::patch_header_bytes + 4) && bgra.back() == 255);
    CHECK(bgra[bgra.size() - 4] == 0x97 && bgra[bgra.size() - 3] == 0xb5);
    patch.commit_base(12);
  }
  capture.committed();
  CHECK(capture.capture_stream_frame(0, frame, {}) && frame.is_duplicate_idle);
  if (!fallback) CHECK(patch.prepare_detail(frame, session.viewport(), features) && patch.multiple());

  const auto clean = frame.bgra_pixels;
  StreamCaptureOptions with_cursor {};
  with_cursor.composite_cursor = true;
  CHECK(capture.capture_stream_frame(0, frame, with_cursor) && !frame.is_duplicate_idle);
  capture.committed();
  CHECK(capture.capture_stream_frame(0, frame, with_cursor) && frame.is_duplicate_idle);
  XWarpPointer(display, None, root, 0, 0, 0, 0, 1, 1);
  XSync(display, False);
  CHECK(capture.capture_stream_frame(0, frame, with_cursor) && !frame.is_duplicate_idle);
  capture.committed();
  CHECK(capture.capture_stream_frame(0, frame, {}) && !frame.is_duplicate_idle);
  CHECK(frame.bgra_pixels == clean);
  capture.committed();

  CapturedDesktopFrame replacement;
  CHECK(capture.capture_stream_frame(0, replacement, {}) && replacement.source_changed);
  CHECK(!capture.owns_input(frame) && capture.owns_input(replacement));
  capture.set_output_name("VV-no-such-output");
  CHECK(!capture.owns_input(replacement) && !capture.can_publish(replacement, false));
  CHECK(!capture.capture_stream_frame(0, replacement, {}));
  CHECK(!capture.capture_next_frame(0, replacement));
  capture.set_output_name(names.front());
  CHECK(capture.capture_next_frame(0, replacement) && replacement.bgra_pixels == clean);
  CHECK(!capture.capture_stream_frame(1, replacement, {}));
  session.release();
  return 0;
}
