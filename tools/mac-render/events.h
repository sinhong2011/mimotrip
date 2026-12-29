// Test build only. Send input to the probe's own AppKit queue. No global
// event posting, accessibility permission or screen capture.
#include "stages.h"
static int mimoTrial = 0;
static const int mimoRows[] = {141, 183, 274, 316, 98};
static __weak NSView *mimoView;
static CFTimeInterval mimoReleased;

static void mimoEvent(NSEventType type) {
    NSView *v = mimoView;
    NSPoint p = [v convertPoint:NSMakePoint(78, mimoRows[mimoTrial % 5]) toView:nil];
    NSEvent *event = [NSEvent mouseEventWithType:type location:p modifierFlags:0
        timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:v.window.windowNumber
        context:nil eventNumber:mimoTrial+1 clickCount:1 pressure:1];
    [NSApp postEvent:event atStart:NO];
}

static void mimoNext(void) {
    if (mimoTrial == 5) mimoStage("warm");
    if (mimoTrial == 55) mimoStage("click50");
    if (mimoTrial == 105) {
        mimoStage("click100");
        [NSApp sendAction:@selector(cmdQuit:) to:NSApp.delegate from:nil];
        return;
    }
    // First click of every fifth sequence follows a >320 ms idle period.
    int delay = mimoTrial % 25 == 0 ? 640 : 80;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, delay * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
        mimoEvent(NSEventTypeMouseMoved);
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 35 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
            mimoEvent(NSEventTypeLeftMouseDown);
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 35 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
                int trial = mimoTrial;
                mimoReleased = CACurrentMediaTime();
                mimoEvent(NSEventTypeLeftMouseUp);
                dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
                    if (mimoTrial == trial) {
                        fprintf(stderr, "Unpainted click %d\n", trial);
                        exit(12);
                    }
                });
            });
        });
    });
}

static void mimoReadback(id<CAMetalDrawable> draw, id<MTLCommandBuffer> cb) {
    if (![NSThread isMainThread] || !draw) return;
    if (draw.texture.width != 2320 || draw.texture.height != 1496) {
        fprintf(stderr, "Unexpected drawable size %lux%lu\n",
                (unsigned long)draw.texture.width, (unsigned long)draw.texture.height);
        exit(14);
    }
    int trial = mimoTrial;
    if (!mimoReleased) {
        if (!mimoView) {
            for (NSWindow *w in NSApp.windows) {
                for (NSView *v in w.contentView.subviews) {
                    if (v.layer == draw.layer) {
                        mimoView = v;
                        mimoNext();
                        return;
                    }
                }
            }
        }
        return;
    }
    CFTimeInterval start = mimoReleased;
    id<MTLBuffer> pixel = [cb.device newBufferWithLength:256 options:MTLResourceStorageModeShared];
    id<MTLBlitCommandEncoder> blit = [cb blitCommandEncoder];
    [blit copyFromTexture:draw.texture sourceSlice:0 sourceLevel:0
             sourceOrigin:MTLOriginMake(19 * 2, mimoRows[trial % 5] * 2, 0)
               sourceSize:MTLSizeMake(1, 1, 1) toBuffer:pixel destinationOffset:0
    destinationBytesPerRow:256 destinationBytesPerImage:256];
    [blit endEncoding];
    [cb addCompletedHandler:^(id<MTLCommandBuffer> b) {
        CFTimeInterval cost = CACurrentMediaTime() - start;
        const unsigned char *p = pixel.contents;
        if (b.status != MTLCommandBufferStatusCompleted) exit(15);
        // Sidebar fill is lilac #2e2a49, or #353057 in its hover state.
        // Reject idle #171820 and pressed #312e4a.
        if (!(abs(p[0]-73) <= 1 && abs(p[1]-42) <= 1 && abs(p[2]-46) <= 1)
            && !(abs(p[0]-87) <= 1 && abs(p[1]-48) <= 1 && abs(p[2]-53) <= 1)) {
            fprintf(stderr, "Pending %d rgb=%d,%d,%d\n", trial, p[2], p[1], p[0]);
            return;
        }
        dispatch_async(dispatch_get_main_queue(), ^{
            if (mimoTrial != trial) return;
            fprintf(stderr, "MIMO_PIXEL %d %.3f\n", trial, cost * 1000);
            ++mimoTrial;
            mimoReleased = 0;
            mimoNext();
        });
    }];
}
