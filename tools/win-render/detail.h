/* CPU port of Blood 0.0.30 pkg/ui/win/shaders.hlsl (glyph and stroke passes).
 *
 * MIT License
 *
 * Copyright (c) 2026 Anomaly
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in all
 * copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
 * SOFTWARE.
 */
#pragma once

static inline float mt_d_sat(float x) {
    return x > 0 ? (x < 1 ? x : 1) : 0;
}

// Top-left fill convention. Clamp in float before converting to integer.
static inline int mt_d_edge(float x, int lo, int hi) {
    x -= 0.5f;
    return x > lo ? (x < hi ? (int)ceilf(x) : hi) : lo;
}

static inline int mt_d_texel(float x) {
    return x > 0 ? (x < UI_ATLAS_DIM ? (int)x : (int)UI_ATLAS_DIM - 1) : 0;
}

static float mt_d_decode(float x) {
    return x <= 0.04045f ? x / 12.92f : powf((x + 0.055f) / 1.055f, 2.4f);
}

static float mt_d_encode(float x) {
    return x <= 0.0031308f ? x * 12.92f : 1.055f * powf(x, 1.0f / 2.4f) - 0.055f;
}

// Match Blood's DirectWrite parameters on opaque windows. Cache the coverage
// transform per worker so the inner pixel loop needs no power functions.
static const float *mt_d_curve(const float ink[4], uint32_t polarity, uint32_t params, bool ct) {
    typedef struct {
        float ink[4];
        uint32_t key;
        float lut[256];
    } Curve;
    static _Thread_local Curve saved[8];
    static _Thread_local unsigned next;
    uint32_t key = (polarity << 30) | ((uint32_t)ct << 29) | (params & 0xfffffu);
    for (unsigned i = 0; i < 8; ++i) {
        if (saved[i].key == key && !memcmp(saved[i].ink, ink, sizeof(saved[i].ink))) return saved[i].lut;
    }
    Curve *entry = &saved[next++ & 7];
    memcpy(entry->ink, ink, sizeof(entry->ink));
    entry->key = key;
    float alpha = fmaxf(ink[3], 1e-6f);
    float r = mt_d_sat(ink[0] / alpha), g = mt_d_sat(ink[1] / alpha), b = mt_d_sat(ink[2] / alpha);
    float l = mt_d_sat(0.2126f * r + 0.7152f * g + 0.0722f * b);
    float s = mt_d_encode(l);
    float gamma = (params & 0xfffu) * 0.001f;
    float contrast = ((params >> 12) & 255u) / 64.0f;
    if (ct) {
        float luma = 0.299f * mt_d_encode(r) + 0.587f * mt_d_encode(g) + 0.114f * mt_d_encode(b);
        contrast *= mt_d_sat((0.75f - luma) * 4);
    }
    float v = mt_d_sat((s - 0.35f) / 0.30f);
    float dark = polarity == 1 ? 0 : polarity == 2 ? 1 : v * v * (3 - 2 * v);
    float fg = gamma == 1 ? s : (s > 0 ? powf(fmaxf(s, 1e-6f), gamma) : 0);
    memset(entry->lut, 0, sizeof(entry->lut));
    for (int k = 0; k < 2; ++k) {
        float weight = k ? dark : 1 - dark;
        if (weight == 0) continue;
        float bg = k ? 0.06f : 0.94f, base = mt_d_decode(bg);
        float start = gamma == 1 ? bg : powf(bg, gamma);
        float boost = (ct || s < bg) ? contrast : 0;
        for (int i = 1; i < 255; ++i) {
            float a = i * (1.0f / 255);
            a = a * (boost + 1) / (a * boost + 1);
            if (fabsf(ct ? l - base : s - bg) >= 0.02f) {
                float mid = start + (fg - start) * a;
                if (gamma != 1) mid = mid > 0 ? powf(fmaxf(mid, 1e-6f), 1 / gamma) : 0;
                a = fabsf(l - base) < 0.02f ? mt_d_sat((mid - bg) / (s - bg))
                                             : mt_d_sat((mt_d_decode(mid) - base) / (l - base));
            }
            entry->lut[i] += weight * a;
        }
    }
    entry->lut[255] = 1;
    return entry->lut;
}

static inline float mt_d_subpixel(const float *lut, unsigned sample, unsigned green, unsigned level) {
    if (level == 255 || sample == green) return lut[sample];
    float index = (float)green + ((float)sample - green) * (level / 255.0f);
    unsigned i = (unsigned)index;
    return i >= 255 ? lut[255] : lut[i] + (lut[i+1] - lut[i]) * (index - i);
}

static void mt_glyph(MtRaster *r, const GlyphInst *q, bool ct) {
    // Glyph positions and sizes are already in physical DirectWrite pixels.
    // The viewport ratio can differ slightly from scale after DPI rounding.
    float size[2], uv[2], extent[2], ink[4];
    unpack_f16x2_cpu(&q->size, size);
    if (!(size[0] > 0 && size[1] > 0)) return;
    float bx = floorf(q->pos[0]), by = floorf(q->pos[1]);
    float fx = q->pos[0] - bx, fy = q->pos[1] - by;
    float w = size[0] + (fx > 0), h = size[1] + (fy > 0);
    float sx = r->sx / r->g->scale, sy = r->sy / r->g->scale;
    int y0 = mt_d_edge(by * sy, r->y0, r->y1);
    int y1 = mt_d_edge((by + h) * sy, r->y0, r->y1);
    if (y0 >= y1) return;
    int x0 = mt_d_edge(bx * sx, 0, r->width);
    int x1 = mt_d_edge((bx + w) * sx, 0, r->width);
    if (x0 >= x1) return;
    unpack_f16x4_cpu(&q->color, ink);
    if (!(ink[3] > 0)) return;
    unpack_f16x2_cpu(&q->uv_pos, uv);
    unpack_f16x2_cpu(&q->uv_size, extent);
    const bool shifted = fx > 0 || fy > 0;
    const uint8_t *rgb = ct && !shifted ? ui_text_atlas_rgba(r->g->text) : NULL;
    const uint8_t *gray = rgb ? NULL : ui_text_atlas(r->g->text);
    if (!rgb && !gray) return;
    uint32_t slot = q->clip_ix & 0xffffu;
    uint32_t feather = (q->clip_ix >> 16) & 0x3fffu;
    uint32_t params = rgb ? r->g->last_frame.ct_params : r->g->last_frame.gray_params;
    const float *lut = mt_d_curve(ink, q->clip_ix >> 30, params, rgb != NULL);
    unsigned level = (params >> 20) & 255u;
    int red = (params & (1u << 28)) ? 2 : 0;
    float u = uv[0] * UI_ATLAS_DIM, v = uv[1] * UI_ATLAS_DIM;
    float du = extent[0] * UI_ATLAS_DIM * (1 + (fx > 0) / fmaxf(size[0], 1)) / w;
    float dv = extent[1] * UI_ATLAS_DIM * (1 + (fy > 0) / fmaxf(size[1], 1)) / h;
    float ix = 1 / sx, iy = 1 / sy;
    for (int y = y0; y < y1; ++y) {
        float py = (y + 0.5f) / r->sy;
        float fade = 1;
        if (feather && slot < r->clip_n) {
            const ClipRect *c = &r->g->clips[slot];
            float edge = fminf(py - c->rect[1], c->rect[1] + c->rect[3] - py);
            fade = mt_d_sat(edge * (64.0f / feather));
            if (fade <= 0) continue;
        }
        float cy = (y + 0.5f) * iy - by;
        int row = mt_d_texel(v + cy * dv) * UI_ATLAS_DIM;
        uint32_t *dst = r->pixels + (size_t)y * r->width;
        for (int x = x0; x < x1; ++x) {
            float cx = (x + 0.5f) * ix - bx;
            int col = mt_d_texel(u + cx * du);
            int pos = row + col;
            const uint8_t *sub = rgb ? rgb + 4 * pos : NULL;
            if (sub ? !(sub[0] | sub[1] | sub[2]) : (!shifted && !gray[pos])) continue;
            float clip = fade;
            if (slot < r->clip_n) clip *= mt_clip(r, slot, (x + 0.5f) / r->sx, py);
            if (clip <= 0.0005f) continue;
            if (sub) {
                // Match D3D's ONE / INV_SRC1_COLOR blend on an opaque backing.
                float cr = clip * mt_d_subpixel(lut, sub[red], sub[1], level);
                float cg = clip * lut[sub[1]];
                float cb = clip * mt_d_subpixel(lut, sub[2-red], sub[1], level);
                if (cr <= 0.002f && cg <= 0.002f && cb <= 0.002f) continue;
                uint32_t bg = dst[x];
                dst[x] = mt_pack(ink[0] * cr + mt_linear[(bg >> 16) & 255] * (1 - ink[3] * cr),
                                 ink[1] * cg + mt_linear[(bg >> 8) & 255] * (1 - ink[3] * cg),
                                 ink[2] * cb + mt_linear[bg & 255] * (1 - ink[3] * cb));
                continue;
            }
            float cov = lut[gray[pos]];
            if (shifted) {
                // Shift coverage before applying gamma. Do not sample a neighbor
                // glyph across either edge of the allocated glyph cell.
                int left = pos - (col != 0), up = row ? (int)UI_ATLAS_DIM : 0;
                float a = cx <= size[0] ? 1 - fx : 0, b = cx >= 1 ? fx : 0;
                float top = cy <= size[1] ? (gray[pos] * a + gray[left] * b) * (1 - fy) : 0;
                float bottom = cy >= 1 ? (gray[pos-up] * a + gray[left-up] * b) * fy : 0;
                float c = top + bottom;
                if (c <= 0.51f) continue;
                int i = (int)c;
                cov = i >= 255 ? 1 : lut[i] + (lut[i+1] - lut[i]) * (c - i);
            }
            cov *= clip;
            if (cov > 0.002f)
                mt_blend(&dst[x], ink[0] * cov, ink[1] * cov, ink[2] * cov, ink[3] * cov);
        }
    }
}

static inline float mt_d_dot(blood_f32x2 a, blood_f32x2 b) {
    return a[0] * b[0] + a[1] * b[1];
}

static inline float mt_d_len2(blood_f32x2 p) {
    return mt_d_dot(p, p);
}

typedef struct {
    blood_f32x2 origin, a, b;
    float speed, u0, d2, base, total;
} MtDetailCurve;

static inline blood_f32x2 mt_d_at(const MtDetailCurve *c, float t) {
    return c->origin + t * (2.0f * c->a + t * c->b);
}

// Half-length integral of a quadratic. asinh is the signed logarithm in the
// shader. The common factor of two cancels when normalizing by total length.
static float mt_d_integral(float x, float d2) {
    float term = d2 > 0 ? d2 * asinhf(x / sqrtf(d2)) : 0;
    return 0.5f * (x * sqrtf(x * x + d2) + term);
}

static float mt_d_length(const MtDetailCurve *c, float t) {
    return fmaxf(0, (mt_d_integral(c->u0 + c->speed * t, c->d2) - c->base) / c->speed);
}

static float mt_d_parameter(const MtDetailCurve *c, float s) {
    if (s <= 0 || s >= 1 || !c->total) return s;
    float lo = 0, hi = 1, t = s;
    for (int i = 0; i < 6; ++i) {
        float err = mt_d_length(c, t) - s * c->total;
        if (fabsf(err) <= 1e-5f * c->total) break;
        if (err < 0) lo = t; else hi = t;
        float speed = sqrtf(mt_d_len2(c->a + t * c->b));
        float cand = speed > 1e-5f ? t - err / speed : lo;
        t = cand > lo && cand < hi ? cand : 0.5f * (lo + hi);
    }
    return t;
}

static inline blood_f32x2 mt_d_polar(float a) {
    return (blood_f32x2){cosf(a), sinf(a)};
}

static void mt_stroke(MtRaster *r, const StrokeInst *q) {
    const float tau = 6.2831853f;
    const bool arc = q->meta[3] == 2, line = q->meta[3] == 0;
    const bool round_caps = (q->meta[2] & 1) != 0;
    float hw = q->end_w[2], len = q->end_w[3], radius = q->end_w[0];
    float start = q->ctrl[2], sweep = q->ctrl[3] - start;
    float aa = 0.75f * fminf(r->aa, 1), pad = hw + 2;
    blood_f32x2 p0 = {q->ctrl[0], q->ctrl[1]}, p1 = {q->ctrl[2], q->ctrl[3]};
    blood_f32x2 p2 = {q->end_w[0], q->end_w[1]};
    float top = arc ? p0[1] - radius : fminf(p0[1], fminf(p1[1], p2[1]));
    float bot = arc ? p0[1] + radius : fmaxf(p0[1], fmaxf(p1[1], p2[1]));
    int y0 = mt_d_edge((top - pad) * r->sy, r->y0, r->y1);
    int y1 = mt_d_edge((bot + pad) * r->sy, r->y0, r->y1);
    if (y0 >= y1) return;
    float left = arc ? p0[0] - radius : fminf(p0[0], fminf(p1[0], p2[0]));
    float right = arc ? p0[0] + radius : fmaxf(p0[0], fmaxf(p1[0], p2[0]));
    int x0 = mt_d_edge((left - pad) * r->sx, 0, r->width);
    int x1 = mt_d_edge((right + pad) * r->sx, 0, r->width);
    if (x0 >= x1) return;

    float span[4], ink[4], slope[3] = {0};
    unpack_f16x4_cpu(&q->ink, ink);
    if (!(ink[3] > 0.0005f)) return;
    unpack_f16x4_cpu(&q->arc, span);
    float s0 = span[0], s1 = span[1];
    bool feather = span[2] > 0.01f;
    bool dashed = (q->meta[2] & 16u) && span[3] > 0.01f;
    bool windowed = s0 > 0 || s1 < 1 || feather || dashed;
    bool circle = arc && !windowed && fabsf(sweep) >= tau;
    float fade_scale = 0;
    if (feather) {
        fade_scale = fmaxf(len * r->g->scale, 0.001f) / span[2];
        for (int i = 0; i < 3; ++i) {
            float d = 2.27488f * powf(fmaxf(ink[i] / ink[3], 0.0031308f), 7.0f / 12.0f);
            slope[i] = fminf(1, fmaxf(1 / 12.92f, d));
        }
    }
    MtDetailCurve c = {.origin = p0, .a = p1 - p0, .b = p0 - 2.0f * p1 + p2};
    if (!arc && !line && windowed) {
        float a2 = mt_d_len2(c.a), b2 = mt_d_len2(c.b);
        if (b2 > 1e-4f * a2) {
            c.speed = sqrtf(b2);
            c.u0 = mt_d_dot(c.a, c.b) / c.speed;
            c.d2 = a2 - c.u0 * c.u0;
            if (c.d2 <= 1e-10f * fmaxf(a2, b2)) c.d2 = 0;
            c.base = mt_d_integral(c.u0, c.d2);
            c.total = mt_d_length(&c, 1);
            if (c.total <= 1e-6f) c.total = 0;
        }
    }
    blood_f32x2 delta = p2 - p0;
    float inv_len2 = line && mt_d_len2(delta) > 0 ? 1 / mt_d_len2(delta) : 0;
    blood_f32x2 tg0 = mt_d_len2(c.a) < 1e-8f ? delta : c.a;
    blood_f32x2 tg1 = mt_d_len2(p2 - p1) < 1e-8f ? delta : p2 - p1;
    blood_f32x2 e0 = p0, e1 = p2;
    if (round_caps && !circle) {
        if (arc) {
            e0 = p0 + radius * mt_d_polar(start + sweep * s0);
            e1 = p0 + radius * mt_d_polar(start + sweep * s1);
        } else if (windowed) {
            e0 = mt_d_at(&c, mt_d_parameter(&c, s0));
            e1 = mt_d_at(&c, mt_d_parameter(&c, s1));
        }
    }

    // Broad phase for long map routes. Each sub-curve lies in the convex
    // hull of its three controls. This culls pixels without flattening it.
    struct { float lo, hi; int x0, x1; } bounds[24];
    bool narrow = !arc && x1 - x0 > 48 && (bot - top) * r->sy > 24;
    if (narrow) {
        const float step = 1.0f / 24;
        for (int i = 0; i < 24; ++i) {
            float t = i * step;
            blood_f32x2 a = mt_d_at(&c, t), b = a + step * (c.a + t * c.b);
            blood_f32x2 d = mt_d_at(&c, (i + 1) * step);
            bounds[i].lo = fminf(a[1], fminf(b[1], d[1])) - pad;
            bounds[i].hi = fmaxf(a[1], fmaxf(b[1], d[1])) + pad;
            bounds[i].x0 = mt_d_edge((fminf(a[0], fminf(b[0], d[0])) - pad) * r->sx, x0, x1);
            bounds[i].x1 = mt_d_edge((fmaxf(a[0], fmaxf(b[0], d[0])) + pad) * r->sx, x0, x1);
        }
    }
    for (int y = y0; y < y1; ++y) {
        float py = (y + 0.5f) / r->sy;
        int first = x0, last = x1;
        if (narrow) {
            first = x1; last = x0;
            for (int i = 0; i < 24; ++i) {
                if (py < bounds[i].lo || py > bounds[i].hi) continue;
                if (first > bounds[i].x0) first = bounds[i].x0;
                if (last < bounds[i].x1) last = bounds[i].x1;
            }
        }
        uint32_t *dst = r->pixels + (size_t)y * r->width;
        for (int x = first; x < last; ++x) {
            blood_f32x2 p = {(x + 0.5f) / r->sx, py}, v = p - p0;
            float d, t = 0;
            if (arc) {
                float n = mt_d_len2(v);
                d = fabsf(sqrtf(n) - radius);
                if (d > hw + aa) continue;
                if (!circle && sweep != 0 && n >= 1e-12f) {
                    float rel = fmodf(atan2f(v[1], v[0]) - start, tau);
                    if (sweep > 0 && rel < 0) rel += tau;
                    if (sweep < 0 && rel > 0) rel -= tau;
                    t = rel / sweep;
                }
            } else if (line) {
                t = mt_d_sat(mt_d_dot(v, delta) * inv_len2);
                d = sqrtf(mt_d_len2(v - t * delta));
            } else {
                t = 0.5f;
                for (int i = 0; i < 5; ++i) {
                    blood_f32x2 db = 2.0f * (c.a + t * c.b);
                    t = mt_d_sat(t - mt_d_dot(mt_d_at(&c, t) - p, db) / (mt_d_len2(db) + 1e-5f));
                }
                d = sqrtf(mt_d_len2(p - mt_d_at(&c, t)));
                if (c.total && t > 0 && t < 1) t = mt_d_sat(mt_d_length(&c, t) / c.total);
            }
            if (round_caps && !circle && (!line || windowed)) {
                float d0 = mt_d_len2(p - e0), d1 = mt_d_len2(p - e1);
                float end = sqrtf(fminf(d0, d1));
                if (t < s0 || t > s1) {
                    d = end;
                    t = d0 <= d1 ? s0 : s1;
                } else d = fminf(d, end);
            } else if (!round_caps) {
                if (t < s0 || t > s1) continue;
                if (!arc && ((t <= 0 && mt_d_dot(v, tg0) < 0) ||
                             (t >= 1 && mt_d_dot(p - p2, tg1) > 0))) continue;
            }
            float cov = mt_d_sat((hw + 0.5f * aa - d) / fmaxf(aa, 1e-4f));
            if (cov <= 0.002f) continue;
            if (q->meta[0] < r->clip_n) cov *= mt_clip(r, q->meta[0], p[0], py);
            if (cov <= 0.002f) continue;
            if (dashed) {
                float phase = t * len / span[3];
                if (phase - floorf(phase) > q->meta[1] / 255.0f) continue;
            }
            float noise = 0;
            if (feather) {
                float fade = mt_d_sat((t - s0) * fade_scale);
                cov *= fade * fade;
                float seed = (x + 0.5f) * 0.06711056f + (y + 0.5f) * 0.00583715f;
                float z = 52.9829189f * (seed - floorf(seed));
                noise = (z - floorf(z) - 0.5f) * (ink[3] / 255);
            }
            float alpha = ink[3] * cov;
            if (alpha <= 0.0005f) continue;
            mt_blend(&dst[x], cov * fmaxf(0, ink[0] + noise * slope[0]),
                     cov * fmaxf(0, ink[1] + noise * slope[1]),
                     cov * fmaxf(0, ink[2] + noise * slope[2]), alpha);
        }
    }
}
