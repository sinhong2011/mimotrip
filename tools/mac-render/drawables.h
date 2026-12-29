// Compiled inside the pinned Blood Metal host. Accessed on the main queue.
// The timer never holds a shell, a UiMetal pointer, or a presented drawable.
@interface MimoDrawablePool : NSObject {
@public
    __weak CAMetalLayer *layer;
    dispatch_group_t done[RING_COUNT];
@private
    BOOL scheduled;
    BOOL canTrim;
    CFTimeInterval deadline;
}
- (void)submitted:(BOOL)eligible;
@end

@implementation MimoDrawablePool
- (void)schedule:(CFTimeInterval)delay {
    scheduled = YES;
    __weak MimoDrawablePool *weakSelf = self;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(delay * NSEC_PER_SEC)),
                   dispatch_get_main_queue(), ^{
        [weakSelf trimIfIdle];
    });
}

- (void)submitted:(BOOL)eligible {
    canTrim = eligible;
    if (!eligible) return;
    // One pending callback for the whole burst, including ProMotion, live
    // resize and hover. The regular three-deep queue stays intact throughout.
    deadline = CACurrentMediaTime() + 0.32;
    if (!scheduled) [self schedule:0.32];
}

- (void)trimIfIdle {
    scheduled = NO;
    CAMetalLayer *metal = layer;
    if (!canTrim || !metal || !metal.device) return;
    CFTimeInterval delay = deadline - CACurrentMediaTime();
    if (delay > 0) {
        [self schedule:delay];
        return;
    }
    for (unsigned i = 0; i < RING_COUNT; ++i)
        if (dispatch_group_wait(done[i], DISPATCH_TIME_NOW)) return;

    // CAMetalLayer lazily switches allocation pools on nextDrawable. Request
    // an unpresented spare to retire stale full-size back buffers. No command
    // buffer ever uses it. The displayed surface belongs to the compositor,
    // and every real draw still requests the exact original backing size.
    CGSize size = metal.drawableSize;
    if (size.width * size.height < 1000000) return;
    @autoreleasepool {
        [CATransaction begin];
        [CATransaction setDisableActions:YES];
        metal.drawableSize = CGSizeMake(1, 1);
        (void)[metal nextDrawable];
        metal.drawableSize = size;
        [CATransaction commit];
    }
}
@end
