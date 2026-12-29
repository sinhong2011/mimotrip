// Only the current presentation process touches AppKit. Nothing here handles
// user data, sockets, profile storage or core lifetime.
#import <AppKit/AppKit.h>
#include <stdbool.h>
#include <stdint.h>
#include "mac_scan.m"

@interface MimoMenuDelegate : NSObject <NSApplicationDelegate>
@property(nonatomic) uint64_t command;
@end
@implementation MimoMenuDelegate
- (BOOL)applicationShouldHandleReopen:(NSApplication *)sender hasVisibleWindows:(BOOL)visible {
    self.command = 50;
    return NO;
}
- (NSApplicationTerminateReply)applicationShouldTerminate:(NSApplication *)sender {
    self.command = 52;
    return NSTerminateCancel;
}
@end

static MimoMenuDelegate *menuDelegate;

static void setMenuImage(NSMenuItem *item, NSImage *image) {
    if (!image) return;
    item.image = image;
#if __MAC_OS_X_VERSION_MAX_ALLOWED >= 270000
    // AppKit 27 normally hides menu images, including the app mark.
    if (@available(macOS 27.0, *)) {
        item.preferredImageVisibility = NSMenuItemImageVisibilityVisible;
    }
#endif
}

// Decorate once at creation. The native items keep their images as Rust updates
// titles, checkmarks and availability. Leave submenu choices to AppKit.
static void decorateMenu(NSMenu *menu) {
    if (@available(macOS 11.0, *)) {
        // Root commands in tray.rs order, excluding Show, separators and Quit.
        // The menu-only process omits Hide, so Quit is always matched from the end.
        NSArray<NSString *> *symbols = @[
            @"power", @"desktopcomputer",
            @"network", @"arrow.triangle.branch", @"cpu",
            @"chart.xyaxis.line", @"waveform.path.ecg", @"doc.on.doc", @"tray.full",
            @"menubar.arrow.up.rectangle"
        ];
        NSImageSymbolConfiguration *style = [NSImageSymbolConfiguration
            configurationWithPointSize:13 weight:NSFontWeightRegular];
        NSArray<NSMenuItem *> *items = menu.itemArray;
        NSUInteger index = 0;
        for (NSMenuItem *item in items) {
            if (item == items.firstObject || item.isSeparatorItem) continue;
            NSString *name = @"xmark.circle";
            if (item != items.lastObject) {
                if (index >= symbols.count) continue;
                name = symbols[index++];
            }
            NSImage *symbol = [NSImage imageWithSystemSymbolName:name accessibilityDescription:nil];
            NSImage *image = [symbol imageWithSymbolConfiguration:style];
            image.template = YES;
            setMenuImage(item, image);
        }
    }
}

// Use the existing 2×, straight-alpha sRGB raster directly for both icons.
// The generic icon path encodes it as PNG and loads ImageIO just to decode it.
bool mimo_mac_image(const void *item, const uint8_t *rgba, size_t len, bool menu, bool template) {
    if (!item || !rgba || len != 36 * 36 * 4) return false;
    NSStatusItem *status = (__bridge NSStatusItem *)item;
    NSMenuItem *show = menu ? status.menu.itemArray.firstObject : nil;
    if (menu ? !show : !status.button) return false;
    NSData *bytes = [NSData dataWithBytes:rgba length:len];
    CGDataProviderRef provider = CGDataProviderCreateWithCFData((__bridge CFDataRef)bytes);
    if (!provider) return false;
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGImageRef raster = CGImageCreate(36, 36, 8, 32, 36 * 4, space, (CGBitmapInfo)kCGImageAlphaLast,
                                      provider, NULL, false, kCGRenderingIntentDefault);
    CGColorSpaceRelease(space);
    CGDataProviderRelease(provider);
    if (!raster) return false;
    NSImage *image = [[NSImage alloc] initWithCGImage:raster size:NSMakeSize(18, 18)];
    CGImageRelease(raster);
    if (!image) return false;
    image.template = template;
    if (menu) {
        setMenuImage(show, image);
        decorateMenu(status.menu);
    } else {
        status.button.image = image;
        status.button.imagePosition = NSImageLeft;
    }
    return true;
}

void mimo_mac_menu_open(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
        menuDelegate = [MimoMenuDelegate new];
        NSApp.delegate = menuDelegate;
        [NSApp finishLaunching];
    }
}

uint64_t mimo_mac_pump(void) {
    @autoreleasepool {
        NSDate *until = [NSDate dateWithTimeIntervalSinceNow:0.120];
        for (NSUInteger i = 0; i < 64; i++) {
            NSEvent *e = [NSApp nextEventMatchingMask:NSEventMaskAny untilDate:until
                inMode:NSDefaultRunLoopMode dequeue:YES];
            if (!e) break;
            [NSApp sendEvent:e];
            until = NSDate.distantPast;
        }
        [NSApp updateWindows];
        uint64_t command = menuDelegate.command;
        menuDelegate.command = 0;
        return command;
    }
}

void mimo_mac_copy(uint16_t port) {
    @autoreleasepool {
        NSPasteboard *pb = NSPasteboard.generalPasteboard;
        [pb clearContents];
        [pb setString:[NSString stringWithFormat:@"127.0.0.1:%u",port] forType:NSPasteboardTypeString];
    }
}

static NSWindow *mainWindow(void) {
    // AppKit thread only. Do not enumerate every status, tool and content
    // window for every hover or resize event, or retain the Blood window.
    static __weak NSWindow *cached;
    NSWindow *current = cached;
    if (current && [current.title isEqualToString:@"MimoTrip"]) return current;
    for (NSWindow *w in NSApp.windows) {
        if ([w.title isEqualToString:@"MimoTrip"]) {
            cached = w;
            return w;
        }
    }
    return nil;
}
void mimo_mac_placement(uint64_t restore) {
    @autoreleasepool {
        NSString *name = @"MimoTripMain";
        NSWindow *w = mainWindow();
        if (restore) [w setFrameUsingName:name];
        else [w saveFrameUsingName:name];
    }
}

// Window visibility and backing dimensions let the supervisor distinguish
// a usable first window from a process which has only just been spawned.
uint64_t mimo_mac_window(void) {
    @autoreleasepool {
        NSWindow *w = mainWindow();
        if (!w) return 0;
        NSSize size = [w.contentView convertRectToBacking:w.contentView.bounds].size;
        return 1u | (w.isVisible << 1) | (NSApp.active << 2) | (w.isKeyWindow << 3)
            | (NSApp.hidden << 4) | ((uint64_t)size.width << 16) | ((uint64_t)size.height << 32);
    }
}
void mimo_mac_show(void) {
    @autoreleasepool {
        [NSApp unhide:nil];
        [mainWindow() makeKeyAndOrderFront:nil];
        [NSApp activate];
    }
}
void mimo_mac_failure(const char *reason) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        NSAlert *alert = [NSAlert new];
        alert.messageText = @"MimoTrip";
        alert.informativeText = [NSString stringWithUTF8String:reason];
        [alert runModal];
    }
}
void *mimo_pool_begin(void) {
    extern void *objc_autoreleasePoolPush(void);
    return objc_autoreleasePoolPush();
}
void mimo_pool_end(void *p) {
    extern void objc_autoreleasePoolPop(void *);
    objc_autoreleasePoolPop(p);
}
