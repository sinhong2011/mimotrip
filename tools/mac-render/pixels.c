// Decode full 2x PNGs through the same colour space. No third-party packages.
#include <CoreGraphics/CoreGraphics.h>
#include <ImageIO/ImageIO.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

enum { W = 2320, H = 1496 };

static uint8_t *decode(const char *name) {
    CFURLRef url = CFURLCreateFromFileSystemRepresentation(NULL,
        (const uint8_t *)name, strlen(name), false);
    CGImageSourceRef source = CGImageSourceCreateWithURL(url, NULL);
    if (!source) exit(2);
    CGImageRef image = CGImageSourceCreateImageAtIndex(source, 0, NULL);
    if (!image || CGImageGetWidth(image) != W || CGImageGetHeight(image) != H) exit(3);
    CGColorSpaceRef srgb = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    uint8_t *pixels = calloc(W * H, 4);
    if (!pixels) exit(4);
    CGContextRef context = CGBitmapContextCreate(pixels, W, H, 8, W * 4, srgb,
        kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big);
    if (!context) exit(5);
    CGContextDrawImage(context, CGRectMake(0, 0, W, H), image);
    CGContextRelease(context);
    CGColorSpaceRelease(srgb);
    CGImageRelease(image);
    CFRelease(source);
    CFRelease(url);
    return pixels;
}

int main(int argc, char **argv) {
    if (argc != 4) return 1;
    uint8_t *a = decode(argv[1]), *b = decode(argv[2]);
    int diff = 0, maximum = 0, n = 0;
    long long total = 0;
    const int page = atoi(argv[3]);
    for (int y = 0; y < H; ++y) {
        for (int x = 0; x < W; ++x) {
            // Memory usage and the startup timestamp vary between processes.
            if (page == 0 && x >= 1960 && x < 2090 && y >= 835 && y < 864) continue;
            if (page == 11 && x >= 525 && x < 666 && y >= 565 && y < 593) continue;
            int changed = 0;
            for (int i = (y * W + x) * 4; i < (y * W + x) * 4 + 4; ++i) {
                int d = abs((int)a[i] - b[i]);
                if (d > maximum) maximum = d;
                if (d) changed = 1;
                total += d;
                ++n;
            }
            diff += changed;
        }
    }
    printf("%d %d %.9f\n", diff, maximum, (double)total / n);
    free(a);
    free(b);
    return 0;
}
