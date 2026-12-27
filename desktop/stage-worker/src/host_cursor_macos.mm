#include "host_cursor.h"
#include "host_input_macos.h"
#include "cursor_resample.h"
#include "src/vibe_quic/vibe_quic_ffi.h"
#import <AppKit/AppKit.h>

namespace vibe::host_daemon {
  namespace {
    using Meta = std::array<int32_t, 11>;
    using Clock = std::chrono::steady_clock;

    struct CursorSnapshot {
      bool ok = false;
      Meta meta {};
      std::vector<uint8_t> rgba;
    };

    // Preserve the actual image and hotspot supplied by an arbitrary app.
    // VSP clients expect straight-alpha RGBA, not premultiplied AppKit colors.
    // NSCursor / NSImage must be queried on the main thread.
    bool cursor_bitmap_on_main(double scale, Meta &meta, std::vector<uint8_t> &rgba) {
      @autoreleasepool {
        @try {
          if (!CGCursorIsVisible()) {
            meta = {};
            meta[1] = 10;
            rgba.clear();
            return true;
          }
          NSCursor *current = [NSCursor currentSystemCursor];
          NSImage *image = current.image;
          const NSSize size = image.size;
          if (!image || !(size.width > 0 && size.width <= 1024 &&
                          size.height > 0 && size.height <= 1024)) return false;
          const double raster_scale = std::clamp(std::max(scale, 2.0), 1.0, 4.0);
          const int w = std::clamp(int(std::lround(size.width * raster_scale)), 1, cursor::max_side);
          const int h = std::clamp(int(std::lround(size.height * raster_scale)), 1, cursor::max_side);
          NSRect proposal = NSMakeRect(0, 0, size.width, size.height);
          NSAffineTransform *ctm = [NSAffineTransform transform];
          [ctm scaleXBy:(double(w) / size.width) yBy:(double(h) / size.height)];
          NSDictionary<NSImageHintKey, id> *hints = @{NSImageHintCTM : ctm};
          CGImageRef bitmap = [image CGImageForProposedRect:&proposal context:nil hints:hints];
          if (!bitmap) return false;
          auto *space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
          if (!space) return false;
          rgba.assign(size_t(w * h * 4), 0);
          auto *ctx = CGBitmapContextCreate(rgba.data(), w, h, 8, w * 4, space,
            CGBitmapInfo(kCGImageAlphaPremultipliedLast) | kCGBitmapByteOrder32Big);
          CGColorSpaceRelease(space);
          if (!ctx) return false;
          CGContextSetInterpolationQuality(ctx, kCGInterpolationHigh);
          CGContextDrawImage(ctx, CGRectMake(0, 0, w, h), bitmap);
          CGContextRelease(ctx);
          bool visible = false;
          for (size_t i = 0; i < rgba.size(); i += 4) {
            const auto alpha = unsigned(rgba[i + 3]);
            if (!alpha) continue;
            visible = true;
            for (int j = 0; j < 3; ++j)
              rgba[i + j] = uint8_t(std::min(255U, (rgba[i + j] * 255U + alpha / 2) / alpha));
          }
          if (!visible) {
            meta = {};
            meta[1] = 10;
            rgba.clear();
            return true;
          }
          const NSPoint hot = current.hotSpot;
          meta[1] = 11;
          meta[2] = 1;
          meta[3] = std::clamp(int(std::lround(hot.x * w / size.width)), 0, w - 1);
          meta[4] = std::clamp(int(std::lround(hot.y * h / size.height)), 0, h - 1);
          meta[5] = w;
          meta[6] = h;
          uint64_t hash = 14695981039346656037ULL;
          for (const auto b : rgba) hash = (hash ^ b) * 1099511628211ULL;
          hash ^= uint64_t(w) << 48 | uint64_t(h) << 32 | uint64_t(meta[3]) << 16 | uint64_t(meta[4]);
          meta[7] = int32_t(hash);
          meta[8] = int32_t(hash >> 32);
          return true;
        } @catch (NSException *) { return false; }
      }
    }

    bool cursor_bitmap(double scale, Meta &meta, std::vector<uint8_t> &rgba) {
      if (NSThread.isMainThread) {
        return cursor_bitmap_on_main(scale, meta, rgba);
      }
      auto snap = std::make_shared<CursorSnapshot>();
      dispatch_semaphore_t done = dispatch_semaphore_create(0);
      dispatch_async(dispatch_get_main_queue(), ^{
        snap->ok = cursor_bitmap_on_main(scale, snap->meta, snap->rgba);
        dispatch_semaphore_signal(done);
      });
      if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 45 * NSEC_PER_MSEC)) != 0 || !snap->ok) {
        return false;
      }
      meta = snap->meta;
      rgba = std::move(snap->rgba);
      return true;
    }
  }

  struct HostCursor::Impl {
    uint64_t session = 0;
    Clock::time_point next_move {}, next_image {};
    Meta last {};
    std::vector<uint8_t> pixels;
  };

  HostCursor::HostCursor(): impl_(std::make_unique<Impl>()) {}
  HostCursor::~HostCursor() = default;

  void HostCursor::attach(uint64_t handle, uint64_t session, const StreamViewport &view, bool input_changed) {
    auto &s = *impl_;
    if (session != s.session) {
      s.session = session;
      s.next_move = s.next_image = {};
      s.last = {};
    }
    if (!session || !handle || !view.content_w || !view.content_h) return;
    const auto now = Clock::now();
    if (!input_changed && now < s.next_move) return;
    auto event = CGEventCreate(nullptr);
    if (!event) return;
    const auto location = CGEventGetLocation(event);
    CFRelease(event);
    const auto bounds = CGDisplayBounds(CGMainDisplayID());
    const int x = mac::to_pixels(location.x - bounds.origin.x, view.width, bounds.size.width);
    const int y = mac::to_pixels(location.y - bounds.origin.y, view.height, bounds.size.height);
    Meta next {};
    s.pixels.clear();
    if (project_cursor(view, view.x + x, view.y + y, next[9], next[10])) {
      if (s.last[1] && now < s.next_image) {
        std::copy_n(s.last.begin(), 9, next.begin());
      } else {
        s.next_image = now + std::chrono::milliseconds(input_changed ? 40 : 100);
        if (!cursor_bitmap(view.width / bounds.size.width, next, s.pixels)) {
          s.pixels.clear();
          if (s.last[2]) std::copy_n(s.last.begin(), 9, next.begin());
          else next[1] = next[2] = 1;
        }
        if (std::equal(next.begin(), next.begin() + 9, s.last.begin())) s.pixels.clear();
      }
    } else {
      next[1] = 10;
      s.next_image = {};
    }
    if (!next[2]) next[9] = next[10] = 0;
    const bool changed = next != s.last;
    s.next_move = now + std::chrono::milliseconds(changed || input_changed ? 8 : 24);
    if (!changed) return;
    if (vibe_server_cursor_event(handle, session, next.data(), s.pixels.data(), s.pixels.size()) == 0)
      s.last = next;
    else
      s.next_image = {};
  }
}  // namespace vibe::host_daemon
