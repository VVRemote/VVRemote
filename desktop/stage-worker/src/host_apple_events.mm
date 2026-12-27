#import <AppKit/AppKit.h>
#include <atomic>
#include <functional>
#include <vector>

// The daemon is a background helper. ScreenCaptureKit and system consent
// callbacks still require the application's main dispatch queue to be serviced.
void run_mac_host_events(const std::atomic<bool> &stop, const std::function<void()> &on_session_deactivate) {
  @autoreleasepool {
    [NSApplication sharedApplication];
    [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
    auto release_block = ^(NSNotification *) {
      if (on_session_deactivate) on_session_deactivate();
    };
    NSNotificationCenter *ws_nc = NSWorkspace.sharedWorkspace.notificationCenter;
    NSDistributedNotificationCenter *dist_nc = [NSDistributedNotificationCenter defaultCenter];
    std::vector<id<NSObject>> ws_tokens;
    for (NSNotificationName name : {
           NSWorkspaceSessionDidResignActiveNotification,
           NSWorkspaceWillSleepNotification,
           NSWorkspaceScreensDidSleepNotification,
         }) {
      ws_tokens.push_back([ws_nc addObserverForName:name object:nil queue:nil usingBlock:release_block]);
    }
    id<NSObject> lock_token = [dist_nc addObserverForName:@"com.apple.screenIsLocked"
                                                   object:nil
                                                    queue:nil
                                               usingBlock:release_block];
    while (!stop.load(std::memory_order_acquire)) {
      @autoreleasepool {
        NSEvent *event = [NSApp nextEventMatchingMask:NSEventMaskAny
            untilDate:[NSDate dateWithTimeIntervalSinceNow:0.10]
            inMode:NSDefaultRunLoopMode dequeue:YES];
        if (event) [NSApp sendEvent:event];
      }
    }
    for (id<NSObject> tok : ws_tokens) [ws_nc removeObserver:tok];
    if (lock_token) [dist_nc removeObserver:lock_token];
  }
}
