// Private, discardable cache of monochrome system glyph masks. The caller
// permits writes only for public UI labels, never for arbitrary run contents.
#include <fcntl.h>
#include <sys/stat.h>
#include <sys/sysctl.h>
#include <unistd.h>

enum { MT_MASK_LIMIT = 512 * 1024, MT_BUCKETS = 2048, MT_MAX_DIM = 96 };
static const char mt_file[] = "Labels-v1.bin";

// No font names, strings, timestamps or positions in this format. Each record
// stores an anonymous raster key, an original bounding rectangle and its
// pre-trim R8 mask. Retaining the padding preserves Blood's shelf decisions.
typedef struct {
    uint8_t key[32];
    CGRect box;
    uint32_t width, height;
} MtMask;
typedef struct {
    uint32_t id;
    bool usable;
    uint8_t identity[32];
} MtFont;
typedef struct {
    MtFont fonts[32];
    uint32_t index[MT_BUCKETS], size, count;
    bool dirty, flushed;
    int directory;
    uint8_t system[32], checksum[32];
    _Alignas(8) uint8_t data[MT_MASK_LIMIT];
} MtLabels;

static int mt_cache_directory(void) {
    const char *home = getenv("HOME");
    if (!home || home[0] != '/') return -1;
    const int flags = O_RDONLY | O_DIRECTORY | O_CLOEXEC | O_NOFOLLOW;
    int dir = open(home, flags);
    struct stat statbuf;
    const char *folders[] = {"Library", "Caches", "MimoTrip"};
    for (unsigned i = 0; dir >= 0; i++) {
        if (fstat(dir, &statbuf) || statbuf.st_uid != geteuid() ||
            (statbuf.st_mode & (i == 3 ? 0077 : 0022))) {
            close(dir);
            return -1;
        }
        if (i == 3) return dir;
        (void)mkdirat(dir, folders[i], 0700);
        int next = openat(dir, folders[i], flags);
        close(dir);
        dir = next;
    }
    return -1;
}

static uint32_t mt_length(uint32_t w, uint32_t h) {
    return ((uint32_t)sizeof(MtMask) + w * h + 7u) & ~7u;
}

// Index entries are byte offsets plus one. Build it only from checked records.
static uint32_t *mt_bucket(MtLabels *c, const uint8_t key[32]) {
    unsigned at = (key[0] | (key[1] << 8)) % MT_BUCKETS;
    while (c->index[at] && memcmp(c->data + c->index[at] - 1, key, 32))
        at = (at + 1) % MT_BUCKETS;
    return &c->index[at];
}

static bool mt_load(MtLabels *c, int fd) {
    struct stat st;
    if (fstat(fd, &st) || !S_ISREG(st.st_mode) || st.st_nlink != 1 ||
        st.st_uid != geteuid() || (st.st_mode & 0077) || st.st_size <= 64 ||
        st.st_size > MT_MASK_LIMIT + 64) return false;
    uint8_t os[32], digest[32], expected[32];
    uint32_t size = (uint32_t)st.st_size - 64;
    if (read(fd, os, 32) != 32 || memcmp(os, c->system, 32) ||
        read(fd, expected, 32) != 32 || read(fd, c->data, size) != size) return false;
    CC_SHA256(c->data, size, digest);
    if (memcmp(expected, digest, 32)) return false;
    while (c->size < size) {
        uint32_t left = size - c->size;
        if (left < sizeof(MtMask) || c->count >= MT_BUCKETS / 2) return false;
        const MtMask *r = (const MtMask *)(c->data + c->size);
        if (!r->width || !r->height || r->width > MT_MAX_DIM || r->height > MT_MAX_DIM ||
            !isfinite(r->box.origin.x) || !isfinite(r->box.origin.y) ||
            fabs(r->box.origin.x) > MT_MAX_DIM || fabs(r->box.origin.y) > MT_MAX_DIM ||
            !(r->box.size.width > 0 && r->box.size.width <= MT_MAX_DIM) ||
            !(r->box.size.height > 0 && r->box.size.height <= MT_MAX_DIM)) return false;
        uint32_t len = mt_length(r->width, r->height);
        if (len > left) return false;
        *mt_bucket(c, r->key) = c->size + 1;
        c->count++;
        c->size += len;
    }
    return true;
}

static MtLabels *mt_open(void) {
    const char *setting = getenv("MIMOTRIP_LABEL_CACHE");
    if (setting && !strcmp(setting, "0")) return NULL;
    char build[128] = {0};
    size_t len = sizeof(build);
    if (sysctlbyname("kern.osversion", build, &len, NULL, 0)) return NULL;
    int dir = mt_cache_directory();
    if (dir < 0) return NULL;
    MtLabels *c = calloc(1, sizeof(*c));
    if (!c) { close(dir); return NULL; }
    c->directory = dir;
    CC_SHA256(build, (CC_LONG)len, c->system);
    int fd = openat(dir, mt_file, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK);
    if (fd >= 0) {
        if (!mt_load(c, fd)) {
            c->size = c->count = 0;
            memset(c->index, 0, sizeof(c->index));
        }
        close(fd);
    }
    return c;
}

static void mt_publish(MtLabels *c, bool create_only) {
    if (!c || !c->dirty) return;
    char tmp[64];
    snprintf(tmp, sizeof(tmp), ".labels-%08x%08x", arc4random(), arc4random());
    int dir = c->directory;
    int fd = openat(dir, tmp, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (fd < 0) return;
    CC_SHA256(c->data, c->size, c->checksum);
    bool ok = write(fd, c->system, 32) == 32 && write(fd, c->checksum, 32) == 32 &&
              write(fd, c->data, c->size) == c->size;
    if (close(fd) != 0) ok = false;
    // A late prefetch must never replace masks from an actual rendered frame.
    if (ok && !renameatx_np(dir, tmp, dir, mt_file, create_only ? RENAME_EXCL : 0))
        c->dirty = false;
    else unlinkat(dir, tmp, 0);
}

static void mt_flush(MtLabels *c) { mt_publish(c, false); }

// Only the immutable system PingFang UI collection and its weight
// variation are eligible. Keep the actual point size and backing scale exact.
static bool mt_font(CTFontRef font, uint8_t out[32]) {
    struct {
        char name[96];
        double pt, weight;
        uint64_t file_size, inode, modified, nanos, traits;
    } k = {0};
    if (!CGAffineTransformIsIdentity(CTFontGetMatrix(font))) return false;
    CFStringRef name = CTFontCopyPostScriptName(font);
    if (!name) return false;
    bool ok = CFStringGetCString(name, k.name, sizeof(k.name), kCFStringEncodingUTF8);
    CFRelease(name);
    if (!ok || strncmp(k.name, ".PingFangUI", 11)) return false;
    CFURLRef url = CTFontCopyAttribute(font, kCTFontURLAttribute);
    if (!url) return false;
    char path[PATH_MAX];
    ok = CFGetTypeID(url) == CFURLGetTypeID() &&
         CFURLGetFileSystemRepresentation(url, true, (UInt8 *)path, sizeof(path));
    CFRelease(url);
    struct stat st;
    if (!ok || strncmp(path, "/System/Library/", 16) || !strstr(path, "/PingFangUI.ttc") ||
        stat(path, &st) || st.st_uid != 0 || !S_ISREG(st.st_mode)) return false;
    k.inode = st.st_ino;
    k.file_size = st.st_size;
    k.modified = st.st_mtimespec.tv_sec;
    k.nanos = st.st_mtimespec.tv_nsec;
    k.pt = CTFontGetSize(font);
    k.traits = CTFontGetSymbolicTraits(font);
    CFDictionaryRef variation = CTFontCopyVariation(font);
    if (variation) {
        if (CFDictionaryGetCount(variation)) {
            CFNumberRef weight = CFDictionaryGetValue(variation, (__bridge CFNumberRef)@(0x77676874));
            ok = CFDictionaryGetCount(variation) == 1 && weight &&
                CFGetTypeID(weight) == CFNumberGetTypeID() &&
                CFNumberGetValue(weight, kCFNumberDoubleType, &k.weight);
        }
        CFRelease(variation);
    }
    if (!ok || !(k.pt > 0 && k.pt <= 40)) return false;
    CC_SHA256(&k, sizeof(k), out);
    return true;
}

static bool mt_key(MtLabels *c, CTFontRef font, uint32_t id, float scale,
                   CGGlyph glyph, uint8_t bin, uint8_t key[32]) {
    MtFont *f = &c->fonts[id % 32];
    if (f->id != id) {
        f->id = id;
        f->usable = mt_font(font, f->identity);
    }
    if (!f->usable) return false;
    uint8_t input[39];
    memcpy(input, f->identity, 32);
    memcpy(input + 32, &scale, 4);
    memcpy(input + 36, &glyph, 2);
    input[38] = bin;
    CC_SHA256(input, sizeof(input), key);
    return true;
}

static void mt_save(MtLabels *c, const uint8_t key[32], CGRect bb,
                    int w, int h, const uint8_t *scratch, size_t stride) {
    if (w < 1 || h < 1 || w > MT_MAX_DIM || h > MT_MAX_DIM ||
        c->count >= MT_BUCKETS / 2) return;
    uint32_t len = mt_length(w, h);
    if (len > MT_MASK_LIMIT - c->size) return;
    uint32_t *slot = mt_bucket(c, key);
    if (*slot) return;
    MtMask *r = (MtMask *)(c->data + c->size);
    memset(r, 0, len);
    memcpy(r->key, key, 32);
    r->box = bb;
    r->width = w;
    r->height = h;
    uint8_t *pixels = (uint8_t *)(r + 1);
    for (int y = 0; y < h; ++y)
        memcpy(pixels + (size_t)y * w, scratch + (size_t)y * stride, w);
    *slot = c->size + 1;
    c->count++;
    c->size += len;
    c->dirty = true;
}
