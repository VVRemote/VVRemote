#import <CoreGraphics/CoreGraphics.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <dispatch/dispatch.h>

#include "host_apple_capture.h"
#include "host_apple_wake.h"
#include "host_audio_macos.h"

#include <atomic>
#include <cstring>
#include <mutex>

namespace {
  using Pixel = std::shared_ptr<void>;
  using Clock = std::chrono::steady_clock;

  Pixel retain_pixel(CVPixelBufferRef buffer) {
    return {CVPixelBufferRetain(buffer), [](void *p) { CVPixelBufferRelease(static_cast<CVPixelBufferRef>(p)); }};
  }

  // Only the latest complete surface is retained. The polling thread holds
  // its own reference while encoding. A blank or suspended stream revokes
  // both the queued surface and permission to publish an in-flight frame.
  struct ScreenMailbox : vibe::video::AppleFrameWake {
    Pixel latest;
    uint64_t serial = 0, epoch = 1;
    bool failed = false, stopped = false;

    void invalidate() {
      drain_locked();
      latest.reset();
      ++epoch;
    }
  };

  bool copy_bgra(CVPixelBufferRef pixel, vibe::host_daemon::CapturedDesktopFrame &out) {
    if (!pixel || CVPixelBufferGetPixelFormatType(pixel) != kCVPixelFormatType_32BGRA) return false;
    const auto w = CVPixelBufferGetWidth(pixel), h = CVPixelBufferGetHeight(pixel);
    const size_t pitch = CVPixelBufferGetBytesPerRow(pixel);
    if (!w || !h || w > 16384 || h > 16384 || pitch < w * 4) return false;
    out.bgra_pixels.resize(w * h * 4);
    if (CVPixelBufferLockBaseAddress(pixel, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess) return false;
    auto *base = static_cast<const uint8_t *>(CVPixelBufferGetBaseAddress(pixel));
    if (base) {
      for (size_t y = 0; y < h; ++y)
        std::memcpy(out.bgra_pixels.data() + y * w * 4, base + y * pitch, w * 4);
    }
    CVPixelBufferUnlockBaseAddress(pixel, kCVPixelBufferLock_ReadOnly);
    if (!base) return false;
    out.apple_pixel.reset();
    out.width = uint32_t(w);
    out.height = uint32_t(h);
    out.stride_bytes = uint32_t(w * 4);
    out.backend_name = "screencapturekit-bgra";
    return true;
  }

  SCDisplay *find_display(SCShareableContent *content, CGDirectDisplayID selected) {
    for (SCDisplay *display in content.displays)
      if (display.displayID == selected) return display;
    return nil;
  }

  bool is_display_actively_capturable(CGDirectDisplayID display) noexcept {
    if (CGDisplayIsAsleep(display)) return false;
    CFDictionaryRef dict = CGSessionCopyCurrentDictionary();
    if (!dict) return true;
    bool active = true;
    if (const void *on_console = CFDictionaryGetValue(dict, kCGSessionOnConsoleKey);
        on_console && CFGetTypeID(on_console) == CFBooleanGetTypeID()) {
      active = CFBooleanGetValue(static_cast<CFBooleanRef>(on_console));
    }
    if (active) {
      if (const void *locked = CFDictionaryGetValue(dict, CFSTR("CGSSessionScreenIsLocked"));
          locked && CFGetTypeID(locked) == CFBooleanGetTypeID() &&
          CFBooleanGetValue(static_cast<CFBooleanRef>(locked))) {
        active = false;
      }
    }
    CFRelease(dict);
    return active;
  }

  SCStreamConfiguration *configuration(const vibe::host_daemon::StreamViewport &v,
                                       vibe::host_daemon::StreamCaptureOptions options) {
    SCStreamConfiguration *config = [SCStreamConfiguration new];
    config.width = v.out_w;
    config.height = v.out_h;
    config.destinationRect = CGRectMake(v.left, v.top, v.content_w, v.content_h);
    config.preservesAspectRatio = NO; // StreamViewport already fitted the source, including stretch.
    config.scalesToFit = YES;
    config.backgroundColor = CGColorGetConstantColor(kCGColorBlack);
    config.queueDepth = 4;
    config.minimumFrameInterval = CMTimeMake(1, std::clamp(options.fps, 15u, 240u));
    config.showsCursor = options.composite_cursor;
    config.pixelFormat = options.allow_gpu ? kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
                                           : kCVPixelFormatType_32BGRA;
    config.colorSpaceName = kCGColorSpaceSRGB;
    if (options.allow_gpu) config.colorMatrix = kCGDisplayStreamYCbCrMatrix_ITU_R_709_2;
    vibe::host_daemon::mac_audio::configure(config);
    return config;
  }
}

@interface VVHostScreenOutput : NSObject <SCStreamOutput, SCStreamDelegate> {
@public
  ScreenMailbox mailbox;
}
@property(atomic, strong) SCDisplay *display;
- (void)fail:(NSError *)error;
@end

@implementation VVHostScreenOutput
- (void)fail:(NSError *)error {
  std::lock_guard guard(mailbox.lock);
  mailbox.invalidate();
  mailbox.failed = true;
  if (error && (error.code == SCStreamErrorUserStopped || error.code == SCStreamErrorUserDeclined))
    mailbox.stopped = true;
  mailbox.publish_locked();
}

- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
  (void)stream;
  [self fail:error];
}

- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)sample ofType:(SCStreamOutputType)type {
  (void)stream;
  if (type != SCStreamOutputTypeScreen || !CMSampleBufferIsValid(sample)) return;
  const auto attachments = CMSampleBufferGetSampleAttachmentsArray(sample, false);
  if (!attachments || !CFArrayGetCount(attachments)) return;
  NSDictionary *info = (__bridge NSDictionary *)CFArrayGetValueAtIndex(attachments, 0);
  NSNumber *status = info[SCStreamFrameInfoStatus];
  if (!status || status.integerValue == SCFrameStatusIdle) return;
  std::lock_guard guard(mailbox.lock);
  if (mailbox.failed) return;
  // The initial image can be tagged Started. On a static desktop it may
  // be the only usable surface until the next display update.
  if (status.integerValue != SCFrameStatusComplete && status.integerValue != SCFrameStatusStarted) {
    mailbox.invalidate();
    return;
  }
  if (auto pixel = CMSampleBufferGetImageBuffer(sample); pixel && CMSampleBufferDataIsReady(sample)) {
    mailbox.latest = retain_pixel(pixel);
    ++mailbox.serial;
    mailbox.publish_locked();
  }
}
@end

namespace vibe::host_daemon {
  struct AppleScreenCapture::Impl {
    __strong VVHostScreenOutput *sink = nil;
    __strong SCStream *stream = nil;
    StreamViewport active_viewport {};
    StreamCaptureOptions options {};
    bool audio = false, permission_denied = false, use_bgra = false;
    uint64_t acquired = 0, accepted = 0, acquired_epoch = 0;
    Clock::time_point retry_after {}, started {};

    void close() {
      if (stream) {
        mac_audio::detach(stream);
        [stream stopCaptureWithCompletionHandler:nil];
      }
      stream = nil;
      sink = nil;
      active_viewport = {};
      acquired = accepted = acquired_epoch = 0;
    }

    void lookup(CGDirectDisplayID selected) {
      started = Clock::now();
      sink = [VVHostScreenOutput new];
      VVHostScreenOutput *receiver = sink;
      [SCShareableContent getShareableContentExcludingDesktopWindows:NO onScreenWindowsOnly:YES
          completionHandler:^(SCShareableContent *content, NSError *error) {
        SCDisplay *display = find_display(content, selected);
        if (!display) [receiver fail:error];
        else receiver.display = display;
      }];
    }

    bool start_or_update(const StreamViewport &viewport, StreamCaptureOptions requested) {
      VVHostScreenOutput *receiver = sink;
      if (stream && active_viewport == viewport &&
          options.composite_cursor == requested.composite_cursor && options.fps == requested.fps &&
          audio == mac_audio::enabled()) return true;
      SCDisplay *display = receiver.display;
      if (!display) return false;
      auto *config = configuration(viewport, requested);
      active_viewport = viewport;
      options = requested;
      audio = config.capturesAudio;
      auto completion = ^(NSError *error) { if (error) [receiver fail:error]; };
      if (stream) {
        [stream updateConfiguration:config completionHandler:completion];
        return true;
      }
      auto *filter = [[SCContentFilter alloc] initWithDisplay:display excludingWindows:@[]];
      stream = [[SCStream alloc] initWithFilter:filter configuration:config delegate:receiver];
      auto queue = dispatch_queue_create("com.github.vvremote.capture", DISPATCH_QUEUE_SERIAL);
      NSError *error = nil;
      if (![stream addStreamOutput:receiver type:SCStreamOutputTypeScreen sampleHandlerQueue:queue error:&error]) {
        [receiver fail:error];
        return false;
      }
      mac_audio::attach(stream);
      [stream startCaptureWithCompletionHandler:completion];
      return true;
    }
  };

  AppleScreenCapture::AppleScreenCapture() : impl_(std::make_unique<Impl>()) {}
  AppleScreenCapture::~AppleScreenCapture() {
    @autoreleasepool { impl_->close(); }
  }

  bool AppleScreenCapture::has_recording_permission() noexcept {
    return CGPreflightScreenCaptureAccess();
  }

  std::pair<uint32_t, uint32_t> AppleScreenCapture::extent() {
    if (auto mode = CGDisplayCopyDisplayMode(CGMainDisplayID())) {
      const auto w = CGDisplayModeGetPixelWidth(mode), h = CGDisplayModeGetPixelHeight(mode);
      CGDisplayModeRelease(mode);
      if (w && h) return {uint32_t(w), uint32_t(h)};
    }
    return {1920, 1080};
  }

  bool AppleScreenCapture::capture(uint32_t display, const StreamViewport &viewport,
                                   StreamCaptureOptions requested, CapturedDesktopFrame &out) {
    @autoreleasepool {
      auto &c = *impl_;
      if (!display || viewport.out_w <= 0 || viewport.out_h <= 0 ||
          c.permission_denied || Clock::now() < c.retry_after) return false;
      if (c.use_bgra) requested.allow_gpu = false;
      const bool display_active = is_display_actively_capturable(display);
      if (!display_active) c.started = Clock::now();
      if (c.sink) {
        auto &box = c.sink->mailbox;
        bool failed;
        {
          std::lock_guard guard(box.lock);
          if (box.stopped) return false;
          failed = box.failed || (display_active && !box.serial && Clock::now() - c.started > std::chrono::seconds(3));
          if (failed && display_active && !box.serial && c.stream && c.options.allow_gpu) c.use_bgra = true;
        }
        if (failed || (c.stream && requested.allow_gpu != c.options.allow_gpu)) {
          c.close();
          out = {};
          if (failed) {
            c.retry_after = Clock::now() + std::chrono::seconds(1);
            return false;
          }
        }
      }
      if (!c.sink) {
        if (!has_recording_permission()) {
          static dispatch_once_t prompt;
          dispatch_once(&prompt, ^{
            dispatch_async(dispatch_get_main_queue(), ^{
              (void)CGRequestScreenCaptureAccess();
            });
          });
          c.retry_after = Clock::now() + std::chrono::seconds(1);
          return false;
        }
        c.permission_denied = false;
        c.lookup(display);
        return false;
      }
      if (!c.start_or_update(viewport, requested)) return false;
      auto &box = c.sink->mailbox;
      Pixel snapshot;
      uint64_t epoch, serial;
      {
        std::lock_guard guard(box.lock);
        if (!box.latest || box.failed) return false;
        snapshot = box.latest;
        epoch = box.epoch;
        serial = box.serial;
        box.drain_locked();
      }
      auto pixel = static_cast<CVPixelBufferRef>(snapshot.get());
      if (CVPixelBufferGetWidth(pixel) != size_t(viewport.out_w) ||
          CVPixelBufferGetHeight(pixel) != size_t(viewport.out_h)) return false;
      if (requested.allow_gpu) {
        if (CVPixelBufferGetPixelFormatType(pixel) != kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange) return false;
        out.apple_pixel = std::move(snapshot);
        out.width = uint32_t(viewport.out_w);
        out.height = uint32_t(viewport.out_h);
        out.stride_bytes = 0;
        out.backend_name = "screencapturekit-420v";
      } else if (serial != c.acquired && !copy_bgra(pixel, out)) {
        return false;
      }
      out.source_changed = c.acquired_epoch != epoch;
      c.acquired_epoch = epoch;
      c.acquired = serial;
      out.experiments = requested.experiments;
      out.is_duplicate_idle = serial == c.accepted;
      out.changed_permille = out.is_duplicate_idle ? 0 : 1000;
      out.changed_bounds = out.is_duplicate_idle ? DesktopRect{} : DesktopRect{0, 0, out.width, out.height};
      return true;
    }
  }

  void AppleScreenCapture::committed() noexcept {
    // A callback arriving during compression must remain pending.
    impl_->accepted = impl_->acquired;
  }

  bool AppleScreenCapture::can_publish() const noexcept {
    if (!impl_->sink || !impl_->acquired_epoch) return false;
    auto &box = impl_->sink->mailbox;
    std::lock_guard guard(box.lock);
    return !box.failed && box.epoch == impl_->acquired_epoch;
  }

  bool AppleScreenCapture::user_stopped() const noexcept {
    if (!impl_->sink) return false;
    auto &box = impl_->sink->mailbox;
    std::lock_guard guard(box.lock);
    return box.stopped;
  }

  void *AppleScreenCapture::frame_ready_event() const noexcept {
    // Only the media thread can release the strong sink reference.
    return impl_->sink ? static_cast<video::AppleFrameWake *>(&impl_->sink->mailbox) : nullptr;
  }

  bool AppleScreenCapture::preview(CapturedDesktopFrame &out) {
    @autoreleasepool {
      if (!has_recording_permission()) return false;
      const auto selected = CGMainDisplayID();
      const auto size = extent();
      auto done = dispatch_semaphore_create(0);
      __block Pixel snapshot;
      [SCShareableContent getShareableContentExcludingDesktopWindows:NO onScreenWindowsOnly:YES
                          completionHandler:^(SCShareableContent *content, NSError *) {
        SCDisplay *display = find_display(content, selected);
        if (!display) { dispatch_semaphore_signal(done); return; }
        auto *filter = [[SCContentFilter alloc] initWithDisplay:display excludingWindows:@[]];
        auto *config = [SCStreamConfiguration new];
        const double scale = std::min({1., 960. / size.first, 540. / size.second});
        config.width = std::max(1, int(size.first * scale));
        config.height = std::max(1, int(size.second * scale));
        config.pixelFormat = kCVPixelFormatType_32BGRA;
        [SCScreenshotManager captureSampleBufferWithFilter:filter configuration:config
                                         completionHandler:^(CMSampleBufferRef sample, NSError *) {
          if (sample && CMSampleBufferGetImageBuffer(sample)) snapshot = retain_pixel(CMSampleBufferGetImageBuffer(sample));
          dispatch_semaphore_signal(done);
        }];
      }];
      return dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 1500 * NSEC_PER_MSEC)) == 0 &&
             snapshot && copy_bgra(static_cast<CVPixelBufferRef>(snapshot.get()), out);
    }
  }
}
