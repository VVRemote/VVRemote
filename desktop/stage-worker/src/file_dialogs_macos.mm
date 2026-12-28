#import <AppKit/AppKit.h>
#include "file_dialogs.h"
#include "ui_messages.h"

namespace vibe::file_ui {
  namespace {
    // Only touched on the AppKit main queue. A closed sheet can call its
    // completion handler after the next session has already opened one.
    NSOpenPanel *active_panel;
    Selection active_selection;
    NSPanel *notice;
  }

  bool choose_paths(const Selection &selection, bool folder) {
    auto request = selection;
    dispatch_async(dispatch_get_main_queue(), ^{
      if (active_panel) {
        request->set_value({});
        return;
      }
      NSOpenPanel *panel = NSOpenPanel.openPanel;
      active_panel = panel;
      active_selection = request;
      panel.title = [NSString stringWithUTF8String:(folder ? vv::ui::choose_folder() : vv::ui::choose_files())];
      panel.canChooseFiles = !folder;
      panel.canChooseDirectories = folder;
      panel.allowsMultipleSelection = !folder;
      panel.canCreateDirectories = NO;
      panel.resolvesAliases = NO;
      auto finished = ^(NSModalResponse response) {
        if (active_selection != request) return;
        Paths paths;
        if (response == NSModalResponseOK) {
          for (NSURL *url in active_panel.URLs) {
            if (!url.isFileURL || !url.path.isAbsolutePath) continue;
            if (const char *path = url.fileSystemRepresentation) paths.emplace_back(path);
          }
        }
        active_panel = nil;
        active_selection.reset();
        request->set_value(std::move(paths));
      };
      NSWindow *owner = NSApp.keyWindow ?: NSApp.mainWindow;
      if (owner && !owner.attachedSheet) [panel beginSheetModalForWindow:owner completionHandler:finished];
      else [panel beginWithCompletionHandler:finished];
    });
    return true;
  }

  void cancel_selection(const Selection &selection) {
    auto request = selection;
    dispatch_async(dispatch_get_main_queue(), ^{
      if (active_selection != request) return;
      NSOpenPanel *panel = active_panel;
      active_panel = nil;
      active_selection.reset();
      [panel cancel:nil];
    });
  }

  // The helper runs as an accessory app. A short, non-activating panel works
  // without requesting notification permissions or launching another app.
  void show_completion(std::string heading, std::string filename) {
    dispatch_async(dispatch_get_main_queue(), ^{
      NSScreen *screen = NSApp.keyWindow.screen ?: NSScreen.mainScreen;
      if (!screen) return;
      [notice orderOut:nil];
      NSRect area = screen.visibleFrame;
      CGFloat width = MIN(380.0, NSWidth(area) - 32.0);
      if (width < 120) return;
      NSRect frame = NSMakeRect(NSMinX(area) + 16, NSMinY(area) + 16, width, 76);
      NSPanel *panel = [[NSPanel alloc] initWithContentRect:frame
          styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
          backing:NSBackingStoreBuffered defer:NO];
      panel.level = NSFloatingWindowLevel;
      panel.collectionBehavior = NSWindowCollectionBehaviorTransient | NSWindowCollectionBehaviorFullScreenAuxiliary;
      panel.hidesOnDeactivate = NO;
      panel.hasShadow = YES;
      panel.ignoresMouseEvents = YES;
      panel.releasedWhenClosed = NO;
      auto label = ^(NSString *text, CGFloat y, BOOL title) {
        NSTextField *field = [NSTextField labelWithString:text ?: @""];
        field.font = title ? [NSFont boldSystemFontOfSize:14] : [NSFont systemFontOfSize:13];
        field.textColor = title ? NSColor.labelColor : NSColor.secondaryLabelColor;
        field.lineBreakMode = NSLineBreakByTruncatingMiddle;
        field.frame = NSMakeRect(16, y, width - 32, 21);
        [panel.contentView addSubview:field];
      };
      label([NSString stringWithUTF8String:heading.c_str()], 41, YES);
      label([NSString stringWithUTF8String:filename.c_str()], 14, NO);
      notice = panel;
      [panel orderFrontRegardless];
      dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
        if (notice != panel) return;
        [panel orderOut:nil];
        notice = nil;
      });
    });
  }
}
