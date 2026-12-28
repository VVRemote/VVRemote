#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#import <ServiceManagement/ServiceManagement.h>
#include <stdbool.h>
#include <string.h>

// Tauri invokes some commands on a Tokio thread. Only present system UI on the
// main queue. The calling Rust task owns arguments until this call returns.
static void runOnMain(dispatch_block_t work) {
    if (NSThread.isMainThread) {
        work();
    } else {
        dispatch_sync(dispatch_get_main_queue(), work);
    }
}

bool vv_mac_prefers_chinese(void) {
    @autoreleasepool {
        NSString *tag = NSBundle.mainBundle.preferredLocalizations.firstObject;
        if (!tag || [tag isEqual:@"Base"]) tag = NSLocale.preferredLanguages.firstObject;
        NSCharacterSet *seps = [NSCharacterSet characterSetWithCharactersInString:@"-_"];
        return [[tag componentsSeparatedByCharactersInSet:seps].firstObject.lowercaseString isEqual:@"zh"];
    }
}

bool vv_mac_login_enabled(void) {
    @autoreleasepool {
        return SMAppService.mainAppService.status == SMAppServiceStatusEnabled;
    }
}

void vv_mac_set_login(bool enable) {
    @autoreleasepool {
        SMAppService *service = SMAppService.mainAppService;
        if (enable) {
            if (service.status == SMAppServiceStatusNotRegistered) {
                [service registerAndReturnError:nil];
            }
            if (service.status == SMAppServiceStatusRequiresApproval) {
                runOnMain(^{ [SMAppService openSystemSettingsLoginItems]; });
            }
        } else if (service.status != SMAppServiceStatusNotRegistered) {
            [service unregisterAndReturnError:nil];
        }
    }
}

// The caller only sends a non-zero request in response to a button click.
// Status refreshes must never display a prompt or open System Settings.
uint32_t vv_mac_permissions(uint32_t request) {
    @autoreleasepool {
        __block uint32_t result = 0;
        runOnMain(^{
            NSString *pane = nil;
            if (request == 1 && !CGPreflightScreenCaptureAccess() && !CGRequestScreenCaptureAccess()) {
                pane = @"Privacy_ScreenCapture";
            } else if (request == 2 && !CGPreflightPostEventAccess() && !CGRequestPostEventAccess()) {
                pane = @"Privacy_Accessibility";
            }
            if (pane) {
                NSString *path = [@"x-apple.systempreferences:com.apple.preference.security?" stringByAppendingString:pane];
                [NSWorkspace.sharedWorkspace openURL:[NSURL URLWithString:path]];
            }
            if (CGPreflightScreenCaptureAccess()) result |= 1;
            if (CGPreflightPostEventAccess()) result |= 2;
        });
        return result;
    }
}

// JSON preserves spaces, quotes and embedded line breaks in file names.
// The returned buffer is detached from the autorelease pool and freed in Rust.
char *vv_mac_pick_paths(bool folder, const char *title, const char *initial) {
    @autoreleasepool {
        __block char *result = NULL;
        runOnMain(^{
            NSOpenPanel *panel = NSOpenPanel.openPanel;
            panel.title = [NSString stringWithUTF8String:title];
            panel.canChooseFiles = !folder;
            panel.canChooseDirectories = folder;
            panel.allowsMultipleSelection = !folder;
            panel.canCreateDirectories = folder;
            if (initial[0]) {
                NSString *directory = [NSString stringWithUTF8String:initial];
                if (directory.isAbsolutePath) {
                    panel.directoryURL = [NSURL fileURLWithPath:directory isDirectory:YES];
                }
            }
            NSModalResponse response = panel.runModal;
            if (response == NSModalResponseCancel) {
                result = strdup("[]");
                return;
            }
            if (response != NSModalResponseOK) return;
            NSMutableArray<NSString *> *paths = [NSMutableArray array];
            for (NSURL *url in panel.URLs) {
                if (url.isFileURL && url.path.length) [paths addObject:url.path];
            }
            if (!paths.count) return;
            NSData *data = [NSJSONSerialization dataWithJSONObject:paths options:0 error:nil];
            if (data) result = strndup(data.bytes, data.length);
        });
        return result;
    }
}
