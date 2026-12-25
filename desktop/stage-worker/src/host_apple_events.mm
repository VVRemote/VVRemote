#import <AppKit/AppKit.h>
#include <atomic>

// The daemon is a background helper. ScreenCaptureKit and system consent
// callbacks still require the application's main dispatch queue to be serviced.
void run_mac_host_events(const std::atomic<bool> &stop) {
  @autoreleasepool {
    [NSApplication sharedApplication];
    [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
    while (!stop.load(std::memory_order_acquire)) {
      @autoreleasepool {
        NSEvent *event = [NSApp nextEventMatchingMask:NSEventMaskAny
            untilDate:[NSDate dateWithTimeIntervalSinceNow:0.10]
            inMode:NSDefaultRunLoopMode dequeue:YES];
        if (event) [NSApp sendEvent:event];
      }
    }
  }
}
