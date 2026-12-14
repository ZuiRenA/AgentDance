#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#import <Foundation/Foundation.h>
#import <objc/runtime.h>
#import <math.h>
#import <stdbool.h>

static char kAgentDanceSavedFrameKey;

static BOOL agentdance_rects_nearly_equal(NSRect a, NSRect b, CGFloat tolerance) {
    return fabs(a.origin.x - b.origin.x) <= tolerance &&
           fabs(a.origin.y - b.origin.y) <= tolerance &&
           fabs(a.size.width - b.size.width) <= tolerance &&
           fabs(a.size.height - b.size.height) <= tolerance;
}

static CGFloat agentdance_primary_screen_height(void) {
    NSArray<NSScreen *> *screens = [NSScreen screens];
    if (screens.count == 0) {
        return 0.0;
    }
    return screens[0].frame.size.height;
}

/// Measures the currently visible macOS Stage Manager ("台前调度") strip width
/// on `screen` using on-screen WindowManager thumbnail bounds.
/// Returns 0 if no Stage Manager strip thumbnails are currently on this screen.
static CGFloat agentdance_measure_stage_manager_strip(NSScreen *screen, BOOL onRight) {
    CGFloat primaryHeight = agentdance_primary_screen_height();
    if (primaryHeight <= 0.0) {
        return 0.0;
    }

    NSRect sf = [screen frame];
    CGFloat cgScreenLeft = sf.origin.x;
    CGFloat cgScreenRight = sf.origin.x + sf.size.width;
    CGFloat cgScreenTop = primaryHeight - (sf.origin.y + sf.size.height);
    CGFloat cgScreenBottom = primaryHeight - sf.origin.y;

    CFArrayRef windowList = CGWindowListCopyWindowInfo(
        kCGWindowListOptionOnScreenOnly,
        kCGNullWindowID
    );
    if (!windowList) {
        return 0.0;
    }

    CGFloat maxExtent = 0.0;
    NSArray *windows = (__bridge_transfer NSArray *)windowList;
    for (NSDictionary *info in windows) {
        NSString *owner = info[(id)kCGWindowOwnerName];
        if (![owner isEqualToString:@"WindowManager"]) {
            continue;
        }
        NSNumber *layerNum = info[(id)kCGWindowLayer];
        if (!layerNum || [layerNum integerValue] != 0) {
            continue;
        }
        NSDictionary *boundsDict = info[(id)kCGWindowBounds];
        if (![boundsDict isKindOfClass:[NSDictionary class]]) {
            continue;
        }
        CGRect bounds = CGRectZero;
        if (!CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)boundsDict, &bounds)) {
            continue;
        }
        // Ignore full-screen backdrops or tiny 1px helper windows; Stage Manager
        // strip thumbnails sit roughly in the 36..380pt size range.
        if (bounds.size.width < 36.0 || bounds.size.width > 380.0 ||
            bounds.size.height < 36.0 || bounds.size.height > 380.0) {
            continue;
        }
        CGFloat centerY = bounds.origin.y + bounds.size.height * 0.5;
        if (centerY < cgScreenTop || centerY > cgScreenBottom) {
            continue;
        }

        if (!onRight) {
            // Left-side strip: thumbnails sit near cgScreenLeft (app badges may overhang slightly left).
            if (bounds.origin.x >= cgScreenLeft - 24.0 &&
                bounds.origin.x < cgScreenLeft + 360.0) {
                CGFloat rightEdge = (bounds.origin.x + bounds.size.width) - cgScreenLeft;
                if (rightEdge > maxExtent && rightEdge < 360.0) {
                    maxExtent = rightEdge;
                }
            }
        } else {
            // Right-side strip (when Dock is on the left): thumbnails sit near cgScreenRight.
            CGFloat winRight = bounds.origin.x + bounds.size.width;
            if (winRight <= cgScreenRight + 24.0 &&
                winRight > cgScreenRight - 360.0) {
                CGFloat leftExtent = cgScreenRight - bounds.origin.x;
                if (leftExtent > maxExtent && leftExtent < 360.0) {
                    maxExtent = leftExtent;
                }
            }
        }
    }

    return maxExtent;
}

static NSRect agentdance_compute_smart_maximize_frame(NSWindow *window) {
    NSScreen *screen = [window screen] ?: [NSScreen mainScreen];
    if (!screen) {
        return [window frame];
    }

    NSRect screenFrame = [screen frame];
    // `visibleFrame` automatically accounts for the top Menu Bar and the Dock
    // (bottom, left, or right) whenever visible on this display.
    NSRect target = [screen visibleFrame];

    NSUserDefaults *wmDefaults = [[NSUserDefaults alloc] initWithSuiteName:@"com.apple.WindowManager"];
    BOOL stageManagerEnabled = [wmDefaults boolForKey:@"GloballyEnabled"];
    BOOL stageManagerAutoHide = [wmDefaults boolForKey:@"AutoHide"];

    if (stageManagerEnabled && !stageManagerAutoHide) {
        NSUserDefaults *dockDefaults = [[NSUserDefaults alloc] initWithSuiteName:@"com.apple.dock"];
        NSString *dockOrientation = [dockDefaults stringForKey:@"orientation"];
        BOOL stageOnRight = [dockOrientation isEqualToString:@"left"];

        CGFloat measured = agentdance_measure_stage_manager_strip(screen, stageOnRight);
        CGFloat stageInset = 0.0;
        if (measured > 0.0) {
            // Leave a clean 16pt breathing gap next to the measured strip thumbnails.
            stageInset = round(fmin(fmax(measured + 16.0, 176.0), 260.0));
        } else {
            // Stage Manager is enabled and visible, but no background apps are currently
            // shown on this display; reserve the standard lane width so recent apps
            // won't be covered or push the strip away when switching apps.
            stageInset = round(fmin(fmax(screenFrame.size.width * 0.115, 184.0), 220.0));
        }

        NSSize minSize = [window minSize];
        CGFloat minWidth = minSize.width > 0.0 ? minSize.width : 640.0;

        if (!stageOnRight) {
            CGFloat desiredMinX = fmax(NSMinX(target), NSMinX(screenFrame) + stageInset);
            CGFloat maxAllowedMinX = NSMaxX(target) - minWidth;
            if (desiredMinX > maxAllowedMinX) {
                desiredMinX = fmax(NSMinX(target), maxAllowedMinX);
            }
            CGFloat delta = desiredMinX - NSMinX(target);
            if (delta > 0.0) {
                target.origin.x += delta;
                target.size.width -= delta;
            }
        } else {
            CGFloat desiredMaxX = fmin(NSMaxX(target), NSMaxX(screenFrame) - stageInset);
            CGFloat minAllowedMaxX = NSMinX(target) + minWidth;
            if (desiredMaxX < minAllowedMaxX) {
                desiredMaxX = fmin(NSMaxX(target), minAllowedMaxX);
            }
            CGFloat newWidth = desiredMaxX - NSMinX(target);
            if (newWidth > 0.0 && newWidth < target.size.width) {
                target.size.width = newWidth;
            }
        }
    }

    NSSize minSize = [window minSize];
    if (minSize.width > 0.0 && target.size.width < minSize.width) {
        target.size.width = minSize.width;
    }
    if (minSize.height > 0.0 && target.size.height < minSize.height) {
        target.size.height = minSize.height;
    }

    return target;
}

/// Toggles smart maximize for `ns_window_ptr` on the macOS main thread.
/// Automatically adapts to Stage Manager ("台前调度"), Menu Bar, and Dock.
/// Returns `true` if the window is now maximized, `false` if restored or minimized.
bool agentdance_macos_toggle_smart_maximize(void *ns_window_ptr) {
    if (!ns_window_ptr) {
        return false;
    }
    @autoreleasepool {
        NSWindow *window = (__bridge NSWindow *)ns_window_ptr;
        if (!window) {
            return false;
        }

        // Exit native macOS fullscreen space if currently fullscreen.
        if (([window styleMask] & NSWindowStyleMaskFullScreen) != 0) {
            [window toggleFullScreen:nil];
            return false;
        }

        // Respect macOS System Settings -> Desktop & Dock -> Double-click titlebar = Minimize.
        NSString *doubleClickAction = [[NSUserDefaults standardUserDefaults] stringForKey:@"AppleActionOnDoubleClick"];
        if ([doubleClickAction isEqualToString:@"Minimize"]) {
            [window miniaturize:nil];
            return false;
        }

        NSRect target = agentdance_compute_smart_maximize_frame(window);
        NSRect current = [window frame];

        if (agentdance_rects_nearly_equal(current, target, 6.0)) {
            NSValue *savedVal = objc_getAssociatedObject(window, &kAgentDanceSavedFrameKey);
            NSRect restore = NSZeroRect;
            if (savedVal) {
                restore = [savedVal rectValue];
                objc_setAssociatedObject(window, &kAgentDanceSavedFrameKey, nil, OBJC_ASSOCIATION_ASSIGN);
            }
            NSSize minSize = [window minSize];
            BOOL validRestore =
                restore.size.width >= fmax(minSize.width, 400.0) &&
                restore.size.height >= fmax(minSize.height, 300.0) &&
                !agentdance_rects_nearly_equal(restore, target, 6.0) &&
                NSIntersectsRect(restore, target);

            if (!validRestore) {
                CGFloat w = fmin(1320.0, target.size.width);
                CGFloat h = fmin(840.0, target.size.height);
                restore = NSMakeRect(
                    round(target.origin.x + (target.size.width - w) * 0.5),
                    round(target.origin.y + (target.size.height - h) * 0.5),
                    w,
                    h
                );
            }

            [window setFrame:restore display:YES animate:YES];
            return false;
        }

        objc_setAssociatedObject(
            window,
            &kAgentDanceSavedFrameKey,
            [NSValue valueWithRect:current],
            OBJC_ASSOCIATION_RETAIN_NONATOMIC
        );
        [window setFrame:target display:YES animate:YES];
        return true;
    }
}
