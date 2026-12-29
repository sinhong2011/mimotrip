// On a cold Retina launch, rasterise a fixed set of public labels while the
// window starts. Only the validated per-glyph cache crosses the process boundary.
// No GUI state, session IPC handles or text runs are passed to the worker.
#include <crt_externs.h>
#include <errno.h>
#include <libproc.h>
#include <spawn.h>
#include <sys/wait.h>

static char mt_command[] = "--mimo-prepare-labels";

typedef struct {
    double size;
    bool bold;
    NSString *__unsafe_unretained text;
    const char *bins;
} MtPreset;

// One hex digit per glyph selects the useful quarter-pixel phases (bit 0
// denotes 0 px, bit 1 denotes 0.25 px, etc.). NULL prepares all four phases.
// These are hints from the default 1160-point overview, never layout data.
// New labels, sizes, fonts, scripts, positions or scales miss normally.
static const MtPreset mt_presets[] = {
    {12, false, @"加入訂閱或分享連結流量統計未開啟", "1884221885aa5aa5"},
    {12.5, false, @"核心僅監聽本機，系統代理由你手動開啟。", "4218442221844218444"},
    {12.5, true, @"未連線連線診斷全部節點", "19c9c421884"},
    {13, false, @"已啟動加入第一個節點後，就可以啟動本機代理。還沒有可用的節點",
        "219184429c4142219421121842119c"},
    {13, true, @"收至系統匣自動選擇匯入訂閱上傳下載分流模式規則全域直連本機代理訂閱管理"
        @"加入訂閱節點延遲先選擇節點記憶體介面近期活動快速選擇從剪貼簿匯入",
        "184425ce79753184218442184421845531547535a441e75a42142184c18e7184297"},
    {14, false, @"代理節點訂閱管理規則分流流量趨勢路線地圖目的地主機請求檢視連線診斷本機保險庫偏好設定",
        "1a42184a1843384218421842a184218421a4221842"},
    {14, true, @"連線總覽匯入節點系統代理流量統計", "1842184219424298"},
    {17, true, @"尚未加入", "4214"},
    {23, true, @"連線總覽", "1844"},
    {26, true, @"準備出發", "1414"},
    {13, false, @"已切換分流模式正在啟動核心偏好本機代理已啟動", NULL},
    {13, true, @"運作中找不到核心", NULL},
    {12.5, true, @"代理運作中", NULL},
    {12.5, false, @"請在需要代理的應用程式填入本機代理位址。", NULL},
    {14, true, @"啟動代理停止處理中", NULL},
    {12, false, @"此模式不經遠端節點", NULL},
    {20, true, @"直連模式", NULL},
};

static CTFontRef mt_preset_font(double pt, bool bold) {
    CTFontRef base = CTFontCreateUIFontForLanguage(kCTFontUIFontSystem, pt, CFSTR("zh-Hant"));
    if (!base) return NULL;
    if (bold) {
        NSDictionary *attrs = @{(__bridge NSString *)kCTFontTraitsAttribute:
            @{(__bridge NSString *)kCTFontWeightTrait: @0.3}};
        CTFontDescriptorRef desc = CTFontDescriptorCreateWithAttributes((__bridge CFDictionaryRef)attrs);
        if (!desc) { CFRelease(base); return NULL; }
        CTFontRef weighted = CTFontCreateCopyWithAttributes(base, pt, NULL, desc);
        CFRelease(desc);
        CFRelease(base);
        if (!weighted) return NULL;
        base = weighted;
    }
    CTFontRef font = CTFontCreateForString(base, CFSTR("連"), CFRangeMake(0, 1));
    CFRelease(base);
    return font;
}

static void mt_prepare_mask(MtLabels *c, CGContextRef ctx, CTFontRef font,
                            uint32_t fid, CGGlyph glyph, uint8_t phase) {
    uint8_t key[32];
    const float scale = 2.0f, offset = phase * 0.25f;
    if (!mt_key(c, font, fid, scale, glyph, phase, key) || *mt_bucket(c, key)) return;
    CGRect bb = CTFontGetBoundingRectsForGlyphs(font, kCTFontOrientationHorizontal,
                                                &glyph, NULL, 1);
    if (!(fabs(bb.origin.x) <= MT_MAX_DIM && fabs(bb.origin.y) <= MT_MAX_DIM &&
          bb.size.width > 0 && bb.size.width <= MT_MAX_DIM &&
          bb.size.height > 0 && bb.size.height <= MT_MAX_DIM)) return;
    int x = (int)floorf((float)bb.origin.x * scale + offset) - 1;
    int y = (int)floorf((float)bb.origin.y * scale) - 1;
    int w = (int)ceilf((float)(bb.origin.x + bb.size.width) * scale + offset) + 1 - x;
    int h = (int)ceilf((float)(bb.origin.y + bb.size.height) * scale) + 1 - y;
    if (w < 1 || h < 1 || w > MT_MAX_DIM || h > MT_MAX_DIM) return;
    size_t stride = CGBitmapContextGetBytesPerRow(ctx);
    uint8_t *scratch = CGBitmapContextGetData(ctx);
    if (!scratch || stride < (size_t)w) return;
    for (int i = 0; i < h; ++i) memset(scratch + i * stride, 0, w);
    CGContextSaveGState(ctx);
    CGContextTranslateCTM(ctx, 0, MT_MAX_DIM - h);
    CGContextScaleCTM(ctx, scale, scale);
    CGPoint pos = CGPointMake((-(double)x + offset) / scale, -(double)y / scale);
    CTFontDrawGlyphs(font, &glyph, &pos, 1, ctx);
    CGContextRestoreGState(ctx);
    mt_save(c, key, bb, w, h, scratch, stride);
}

static void mt_prepare_text(MtLabels *c, CGContextRef ctx, MtPreset preset, uint32_t fid) {
    CTFontRef font = mt_preset_font(preset.size, preset.bold);
    if (!font) return;
    NSDictionary *attrs = @{(__bridge NSString *)kCTFontAttributeName: (__bridge id)font};
    NSAttributedString *text = [[NSAttributedString alloc] initWithString:preset.text attributes:attrs];
    CTLineRef line = text ? CTLineCreateWithAttributedString((__bridge CFAttributedStringRef)text) : NULL;
    if (line) {
        CFArrayRef runs = CTLineGetGlyphRuns(line);
        if (runs && CFArrayGetCount(runs) == 1) {
            CTRunRef run = CFArrayGetValueAtIndex(runs, 0);
            CFIndex n = CTRunGetGlyphCount(run);
            CGGlyph glyphs[96];
            if (n > 0 && n <= 96 && (!preset.bins || (size_t)n == strlen(preset.bins))) {
                CTRunGetGlyphs(run, CFRangeMake(0, n), glyphs);
                for (int j = 0; j < n; ++j) {
                    char hex = preset.bins ? preset.bins[j] : 'f';
                    unsigned mask = hex >= 'a' ? hex - 'a' + 10 : hex - '0';
                    for (unsigned phase = 0; phase < 4; ++phase)
                        if (mask & (1u << phase)) mt_prepare_mask(c, ctx, font, fid, glyphs[j], phase);
                }
            }
        }
        CFRelease(line);
    }
    CFRelease(font);
}

static void mt_prepare_static(MtLabels *c) {
    CGColorSpaceRef gray = CGColorSpaceCreateDeviceGray();
    if (!gray) return;
    CGContextRef ctx = CGBitmapContextCreate(NULL, MT_MAX_DIM, MT_MAX_DIM, 8, 0,
                                            gray, (CGBitmapInfo)kCGImageAlphaNone);
    CGColorSpaceRelease(gray);
    if (!ctx) return;
    CGContextSetAllowsAntialiasing(ctx, true);
    CGContextSetShouldAntialias(ctx, true);
    CGContextSetAllowsFontSubpixelPositioning(ctx, true);
    CGContextSetShouldSubpixelPositionFonts(ctx, true);
    CGContextSetAllowsFontSubpixelQuantization(ctx, false);
    CGContextSetShouldSubpixelQuantizeFonts(ctx, false);
    CGContextSetAllowsFontSmoothing(ctx, false);
    CGContextSetGrayFillColor(ctx, 1.0, 1.0);
    for (unsigned i = 0; i < sizeof(mt_presets) / sizeof(mt_presets[0]); ++i)
        mt_prepare_text(c, ctx, mt_presets[i], i + 1);
    mt_publish(c, true);
    CGContextRelease(ctx);
}

// The same signed executable runs in both roles. An argument alone cannot
// trigger the operation. Require the running UI parent and its private cache
// directory descriptor, and exit before Blood, the GUI or session IPC starts.
__attribute__((constructor)) static void mt_worker_main(void) {
    char **args = *_NSGetArgv();
    if (*_NSGetArgc() != 2 || strcmp(args[1], mt_command)) return;
    char own[PROC_PIDPATHINFO_MAXSIZE], parent[PROC_PIDPATHINFO_MAXSIZE];
    struct stat passed, local;
    if (getppid() <= 1 || !proc_pidpath(getpid(), own, sizeof(own)) ||
        !proc_pidpath(getppid(), parent, sizeof(parent)) || strcmp(own, parent) ||
        fstat(3, &passed) || !S_ISDIR(passed.st_mode) || passed.st_uid != geteuid() ||
        (passed.st_mode & 0077)) _exit(64);
    @autoreleasepool {
        MtLabels *c = mt_open();
        if (c) {
            if (!c->size && !fstat(c->directory, &local) && passed.st_dev == local.st_dev &&
                passed.st_ino == local.st_ino) mt_prepare_static(c);
            close(c->directory);
            free(c);
        }
    }
    _exit(0);
}

void mt_start_prefetch(void) {
    const char *setting = getenv("MIMOTRIP_LABEL_CACHE");
    if (setting && !strcmp(setting, "0")) return;
    setting = getenv("MIMOTRIP_LABEL_PREFETCH");
    if (setting && !strcmp(setting, "0")) return;
    char exe[PROC_PIDPATHINFO_MAXSIZE];
    struct stat st;
    if (!proc_pidpath(getpid(), exe, sizeof(exe)) || stat(exe, &st) ||
        !S_ISREG(st.st_mode) || (st.st_mode & 0022)) return;
    int dir = mt_cache_directory();
    if (dir < 0) return;
    bool needed = fstatat(dir, mt_file, &st, AT_SYMLINK_NOFOLLOW) < 0 && errno == ENOENT;
    if (!needed) { close(dir); return; }
    // No inherited UI pipes or unrelated environment values, including proxy
    // configuration. Only pass through the home and temporary directories.
    char *env[5] = { "PATH=/usr/bin:/bin" };
    unsigned count = 1;
    for (char **p = *_NSGetEnviron(); *p && count < 4; ++p)
        if (!strncmp(*p, "HOME=", 5) || !strncmp(*p, "CFFIXED_USER_HOME=", 18) ||
            !strncmp(*p, "TMPDIR=", 7)) env[count++] = *p;
    posix_spawnattr_t attr;
    posix_spawn_file_actions_t actions;
    if (posix_spawnattr_init(&attr)) { close(dir); return; }
    if (!posix_spawn_file_actions_init(&actions)) {
        pid_t pid;
        char *args[] = {exe, mt_command, NULL};
        if (!posix_spawnattr_setflags(&attr, POSIX_SPAWN_CLOEXEC_DEFAULT) &&
            !posix_spawn_file_actions_adddup2(&actions, dir, 3) &&
            !posix_spawn(&pid, exe, &actions, &attr, args, env)) {
            dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
                while (waitpid(pid, NULL, 0) < 0 && errno == EINTR) {}
            });
        }
        posix_spawn_file_actions_destroy(&actions);
    }
    posix_spawnattr_destroy(&attr);
    close(dir);
}
