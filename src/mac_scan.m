// Included by mac_app.m. Load the capture framework only for a user-requested
// scan. QR metadata is sufficient; no video or microphone data is retained.
#import <AVFoundation/AVFoundation.h>
@interface MimoScanner : NSObject <AVCaptureMetadataOutputObjectsDelegate>
@property (atomic, copy) NSString *result;
@end
@implementation MimoScanner
- (void)captureOutput:(AVCaptureOutput *)out didOutputMetadataObjects:(NSArray<__kindof AVMetadataObject *> *)items fromConnection:(AVCaptureConnection *)connection {
    for (AVMetadataMachineReadableCodeObject *item in items) {
        NSString *s = item.stringValue;
        if ([s hasPrefix:@"mimotrip://config/v1/"] && s.length <= 1024) {
            self.result = s;
            return;
        }
    }
}
@end

int mimo_scan_camera(uint8_t *dest, size_t cap, const void *ctx, bool (*cancelled)(const void *)) {
    @autoreleasepool {
        if (![[NSBundle mainBundle] objectForInfoDictionaryKey:@"NSCameraUsageDescription"]) return -1;
        NSBundle *framework = [NSBundle bundleWithPath:@"/System/Library/Frameworks/AVFoundation.framework"];
        if (![framework load]) return -1;
        Class deviceClass = NSClassFromString(@"AVCaptureDevice");
        AVMediaType video = @"vide";
        if ([deviceClass authorizationStatusForMediaType:video] == AVAuthorizationStatusNotDetermined) {
            dispatch_semaphore_t prompt = dispatch_semaphore_create(0);
            [deviceClass requestAccessForMediaType:video completionHandler:^(BOOL granted){
                dispatch_semaphore_signal(prompt);
            }];
            if (dispatch_semaphore_wait(prompt, dispatch_time(DISPATCH_TIME_NOW, 45*NSEC_PER_SEC))) return -1;
        }
        if ([deviceClass authorizationStatusForMediaType:video] != AVAuthorizationStatusAuthorized || cancelled(ctx)) return -1;
        AVCaptureDevice *camera = [deviceClass defaultDeviceWithMediaType:video];
        if (!camera) return -1;
        AVCaptureDeviceInput *in = [NSClassFromString(@"AVCaptureDeviceInput") deviceInputWithDevice:camera error:nil];
        AVCaptureSession *session = [NSClassFromString(@"AVCaptureSession") new];
        AVCaptureMetadataOutput *output = [NSClassFromString(@"AVCaptureMetadataOutput") new];
        MimoScanner *scanner = [MimoScanner new];
        if (!in || ![session canAddInput:in]) return -1;
        [session addInput:in];
        if (!output || ![session canAddOutput:output]) return -1;
        [session addOutput:output];
        [output setMetadataObjectsDelegate:scanner queue:dispatch_queue_create("mimo.qr", DISPATCH_QUEUE_SERIAL)];
        NSString *qr = @"org.iso.QRCode";
        if (![output.availableMetadataObjectTypes containsObject:qr]) return -1;
        output.metadataObjectTypes = @[qr];
        [session startRunning];
        if (!session.isRunning) return -1;
        for (int i=0; i<200 && !cancelled(ctx) && !scanner.result; ++i)
            [NSThread sleepForTimeInterval:0.1];
        [session stopRunning];
        NSData *bytes = [scanner.result dataUsingEncoding:NSUTF8StringEncoding];
        if (!bytes.length || bytes.length>cap) return 0;
        memcpy(dest,bytes.bytes,bytes.length);
        return (int)bytes.length;
    }
}
