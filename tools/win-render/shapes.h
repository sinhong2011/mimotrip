// CPU implementation of the quad and triangle passes in Blood 0.0.26
// pkg/ui/win/shaders.hlsl. Coordinates are points until the pixel bounds.
//
// MIT License
//
// Copyright (c) 2026 Anomaly
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.
#pragma once

static inline float mt_sh_sat(float x) {
    return x < 0.f ? 0.f : x > 1.f ? 1.f : x;
}

static inline float mt_sh_smooth(float t) {
    t = mt_sh_sat(t);
    return t * t * (3.f - 2.f * t);
}

static inline blood_f32x4 mt_sh_read(const blood_f16x4 *v) {
    float rgba[4];
    unpack_f16x4_cpu(v, rgba);
    return (blood_f32x4){rgba[0], rgba[1], rgba[2], rgba[3]};
}

// Inclusive point bounds, converted to a half-open range of pixel centres.
// Clamp before casting even when an offscreen bound overflows a float.
static inline int mt_sh_lo(float x, float scale, int limit) {
    float n = x * scale - .5f;
    if (!(n > 0.f)) return 0;
    if (n >= (float)limit) return limit;
    int whole = (int)n;
    return whole + ((float)whole < n);
}

static inline int mt_sh_hi(float x, float scale, int limit) {
    float n = x * scale - .5f;
    return !(n >= 0.f) ? 0 : n >= (float)(limit - 1) ? limit : (int)n + 1;
}

static inline float mt_sh_slope(float l) {
    if (!(l > 0.f)) return mt_slope[0];
    if (l >= .25f) return 1.f;
    return mt_slope[(uint32_t)(l*65536.f+.5f)];
}

static inline void mt_sh_write(uint32_t *dst, int x, int y, blood_f32x4 c, bool dither) {
    if (!(c[3] > .0005f)) return;
    if (dither) {
        float n = ((float)x + .5f) * .06711056f + ((float)y + .5f) * .00583715f;
        n = 52.9829189f * (n - (float)(int)n);
        float d = (n - (float)(int)n - .5f) * (c[3] / 255.f);
        float inv = 1.f / c[3];
        for (int i = 0; i < 3; ++i) {
            float v = c[i] + d * mt_sh_slope(c[i] * inv);
            c[i] = v > 0.f ? v : 0.f;
        }
    }
    if (c[3] >= 1.f) *dst = mt_pack(c[0], c[1], c[2]);
    else mt_blend(dst, c[0], c[1], c[2], c[3]);
}

static inline float mt_sh_distance(float dx, float dy, float rad, bool continuous, float half_min) {
    // dx,dy are the signed distances to the unrounded rectangle's two sides.
    if (dx <= -rad || dy <= -rad) return dx > dy ? dx : dy;
    float x = dx + rad, y = dy + rad;
    if (continuous && rad > 1.5f && rad < .95f * half_min) {
        float p = 2.7f - .7f * mt_sh_smooth((rad / half_min - .55f) * 2.5f);
        return (powf(powf(x / rad, p) + powf(y / rad, p), 1.f / p) - 1.f) * rad;
    }
    return sqrtf(x * x + y * y) - rad;
}

static inline float mt_sh_erf(float x) {
    if (x >= 4.f) return 1.f;
    if (x <= -4.f) return -1.f;
    float t = 1.f / (1.f + .3275911f * fabsf(x));
    float v = ((((1.061405429f * t - 1.453152027f) * t + 1.421413741f)
                 * t - .284496736f) * t + .254829592f) * t;
    return copysignf(1.f - v * expf(-x * x), x);
}

static float mt_sh_shadow(float x, float y, float hw, float hh,
                          blood_f32x4 radii, float sigma, bool sharp) {
    float s = fmaxf(.5f * sigma, .5f), inv = .70710678f / s;
    float ax = fabsf(x), ay = fabsf(y);
    if (sharp) {
        float gx = mt_sh_erf((hw - ax) * inv) + mt_sh_erf((hw + ax) * inv);
        float gy = mt_sh_erf((hh - ay) * inv) + mt_sh_erf((hh + ay) * inv);
        return mt_sh_sat(.25f * gx * gy);
    }
    float tx = mt_sh_smooth(.5f + x * (.5f / s));
    float ty = mt_sh_smooth(.5f + y * (.5f / s));
    float top = radii[0] + tx * (radii[1] - radii[0]);
    float bot = radii[3] + tx * (radii[2] - radii[3]);
    float rad = fminf(top + ty * (bot - top), fminf(hw, hh));
    float dist = mt_sh_distance(ax - hw, ay - hh, rad, false, 0.f);
    float base = .5f * (1.f - mt_sh_erf(dist * inv));
    float qx = ax - hw + rad, qy = ay - hh + rad;
    if (qx <= 0.f && qy <= 0.f) return base;
    float k = (qx > 0.f && qy > 0.f) ? 1.f : mt_sh_sat(.5f + fminf(qx, qy) * (.5f / s));
    if (k == 0.f) return base;
    float delta = 1.5f * s * s / fmaxf(rad, .001f);
    float arc = .5f * (1.f - mt_sh_erf((dist + delta) * inv));
    return mt_sh_sat(base + (arc - base) * (k / 3.f));
}

static blood_f32x4 mt_sh_glass(const QuadInst *q, float x, float y, float hw, float hh,
                              float radius, float d, float cov, float scale,
                              blood_f32x4 fill, blood_f32x4 rim, blood_f32x4 ink, blood_f32x4 lit) {
    const bool pill = q->kind == 3u;
    float k = fmaxf(radius * 1.25f, 12.f);
    float kx = fminf(k, fmaxf(hw * .85f, 2.f)), ky = fminf(k, fmaxf(hh * .85f, 2.f));
    float nx = expf(-fmaxf(hw - x, 0.f) / kx) - expf(-fmaxf(hw + x, 0.f) / kx);
    float ny = expf(-fmaxf(hh - y, 0.f) / ky) - expf(-fmaxf(hh + y, 0.f) / ky);
    float len = sqrtf(nx * nx + ny * ny + .015f);
    nx /= len;
    ny /= len;
    float top = mt_sh_sat(-ny), bot = mt_sh_sat(ny);
    float diag = (.65f * nx + .76f * ny) / sqrtf(1.0001f);
    float tl = powf(mt_sh_sat(-diag), 2.1f), br = powf(mt_sh_sat(diag), 2.4f);
    blood_f32x4 hi = {1.f, 1.f, 1.f, 0.f};
    if (ink[3] > .0005f) {
        for (int i = 0; i < 3; ++i) hi[i] = mt_sh_sat(ink[i] / ink[3]);
        hi /= fmaxf(fmaxf(hi[0], hi[1]), fmaxf(hi[2], .001f));
    }
    blood_f32x4 c = fill * cov;
    if (lit[2] > .0005f) {
        float wash = fminf(fmaxf(hh * 2.f, 1.f) / 5.2f, 6.f);
        float sheen = expf(-fmaxf(y + hh, 0.f) / wash) * lit[2] * cov;
        c += hi * sheen;
        c[3] = mt_sh_sat(c[3] + .4f * sheen);
    }
    if (rim[2] > .0005f) {
        float f = expf(fminf(d, 0.f) / (fmaxf(rim[1], 1.f) * .36f)) * cov;
        float g = f * rim[2] * (pill ? .45f + .65f * top :
            .72f + .28f * top + .14f * bot + lit[1] * (.25f * tl + .18f * br));
        blood_f32x4 gc = hi * g;
        gc[3] = fminf(mt_sh_sat(g * .82f), .88f);
        c = gc + c * (1.f - gc[3]);
    }
    float ring = mt_sh_sat(cov - mt_sh_sat(.5f - (d + fmaxf(rim[0], .5f)) * scale));
    if (ring > .0005f && ink[3] > .0005f) {
        float w = pill ? .30f + .85f * top :
            .45f + .55f * top + .25f * bot + lit[0] * (.35f * tl + .22f * br);
        blood_f32x4 bc = ink * (ring * w);
        if (!(q->flags & 16u) && rim[3] > .0005f) {
            float prism = rim[3] * ring * (.35f + .65f * (tl + br)) * .35f;
            bc += (blood_f32x4){mt_sh_sat(-nx), mt_sh_sat(fabsf(ny)) * .5f, mt_sh_sat(nx), 0.f} * prism;
        }
        c = bc + c * (1.f - mt_sh_sat(bc[3]));
    }
    return c;
}

static void mt_quad(MtRaster *r, const QuadInst *q) {
    float left = q->rect[0], top = q->rect[1], w = q->rect[2], h = q->rect[3];
    if (q->kind > 5u || !(w > 0.f && h > 0.f) || !isfinite(left + w) || !isfinite(top + h)) return;
    bool indexed = (q->flags & 32u) != 0;
    uint32_t slot = q->flags >> 16;
    if (indexed && slot >= r->clip_n) return;
    blood_f32x4 sh = mt_sh_read(&q->shadow);
    bool casts = q->kind == 0 && sh[0] > .01f && sh[3] > .001f;
    float pad = casts ? 2.4f * sh[0] + fabsf(sh[1]) + 2.f : 1.5f;
    float l = left - pad, t = top - pad, b = top + h + pad, right = left + w + pad;
    if (!indexed && (q->clip[0] || q->clip[1] || q->clip[2] || q->clip[3])) {
        if (!(q->clip[2] > 0.f && q->clip[3] > 0.f)) return;
        l = fmaxf(l, q->clip[0]);
        t = fmaxf(t, q->clip[1]);
        right = fminf(right, q->clip[0] + q->clip[2]);
        b = fminf(b, q->clip[1] + q->clip[3]);
    }
    int y0 = mt_sh_lo(t, r->sy, r->height), y1 = mt_sh_hi(b, r->sy, r->height);
    if (y0 < r->y0) y0 = r->y0;
    if (y1 > r->y1) y1 = r->y1;
    if (y1 <= y0) return;
    int x0 = mt_sh_lo(l, r->sx, r->width), x1 = mt_sh_hi(right, r->sx, r->width);
    if (x1 <= x0) return;

    blood_f32x4 fill = mt_sh_read(&q->fill), ink = mt_sh_read(&q->second_ink);
    blood_f32x4 border = mt_sh_read(&q->border), rad = mt_sh_read(&q->radii);
    float max_r = 0.f;
    for (int i = 0; i < 4; ++i) {
        rad[i] = fmaxf(rad[i], 0.f);
        max_r = fmaxf(max_r, rad[i]);
    }
    bool sharp = max_r <= .01f, continuous = (q->flags & 1u) != 0;
    float hw = .5f * w, hh = .5f * h, cx = left + hw, cy = top + hh;
    float half_min = fminf(hw, hh), inv_x = 1.f / r->sx, inv_y = 1.f / r->sy;
    float scale = 1.f / fminf(r->aa, 1.f);
    float bw = border[0] > .01f && ink[3] > .001f ? border[0] : 0.f;
    float inset = bw + .5f / scale;
    uint32_t packed = q->kind <= 1u && fill[3] >= 1.f ? mt_pack(fill[0], fill[1], fill[2]) : 0;
    float sigma = sh[0] > .01f ? sh[0] : .45f;
    float glow_k = .5f / (sigma * sigma), glow_edge = q->kind == 4u ? expf(-glow_k) : 0.f;
    for (int y = y0; y < y1; ++y) {
        uint32_t *row = r->pixels + (size_t)y * r->width;
        float py = ((float)y + .5f) * inv_y, sy = py - cy, dy = fabsf(sy) - hh;
        // Cover the interior with one packed colour. Rounded-box clips are
        // convex, so two fully covered endpoints guarantee the span is safe.
        int a = x1, end = x1;
        if (q->kind <= 1u && dy < -inset) {
            float side = dy <= -max_r ? inset : max_r + inset;
            a = mt_sh_lo(left + side, r->sx, r->width);
            end = mt_sh_hi(left + w - side, r->sx, r->width);
            if (a < x0) a = x0;
            if (end > x1) end = x1;
            if (a >= end || (indexed &&
                (mt_clip(r, slot, (a + .5f) * inv_x, py) < 1.f ||
                 mt_clip(r, slot, (end - .5f) * inv_x, py) < 1.f))) a = end = x1;
        }
        for (int x = x0; x < x1;) {
            if (x == a) {
                if (fill[3] >= 1.f) {
                    for (; x < end; ++x) row[x] = packed;
                } else if (fill[3] > .0005f) {
                    for (; x < end; ++x) mt_blend(row + x, fill[0], fill[1], fill[2], fill[3]);
                } else x = end;
                continue;
            }
            int ix = x++;
            float px = ((float)ix + .5f) * inv_x, sx = px - cx;
            float clip = indexed ? mt_clip(r, slot, px, py) : 1.f;
            if (!(clip > .0005f)) continue;
            if (q->kind == 4u) {
                float ux = sx / fmaxf(hw, .0001f), uy = sy / fmaxf(hh, .0001f);
                float d2 = ux * ux + uy * uy;
                if (d2 >= 1.f) continue;
                float fall = mt_sh_sat((expf(-glow_k * d2) - glow_edge) / fmaxf(1.f - glow_edge, .00001f));
                mt_sh_write(row + ix, ix, y, fill * (fall * (1.f - d2) * clip), true);
                continue;
            }
            float dx = fabsf(sx) - hw;
            int corner = sy > 0.f ? (sx > 0.f ? 2 : 3) : (sx > 0.f ? 1 : 0);
            float d = mt_sh_distance(dx, dy, fminf(rad[corner], half_min), continuous, half_min);
            float cov = sharp ? (dx <= 0.f && dy <= 0.f ? 1.f : 0.f) : mt_sh_sat(.5f - d * scale);
            if (!casts && cov <= .0005f) continue;
            blood_f32x4 c;
            bool noise = false;
            if (q->kind == 0u) {
                float ring = bw > 0.f ? mt_sh_sat(cov - mt_sh_sat(.5f - (d + bw) * scale)) : 0.f;
                c = ink * ring + fill * fmaxf(cov - ink[3] * ring, 0.f);
                if (casts && cov < 1.f) {
                    c[3] += mt_sh_shadow(sx, sy - sh[1], hw, hh, rad, sh[0], sharp) * sh[3] * (1.f - cov);
                    noise = true;
                }
            } else if (q->kind == 1u) {
                // No transparent DComp surface on this path. Use quad_fs's fallback.
                c = fill * cov;
            } else if (q->kind == 5u) {
                float u = mt_sh_sat(sh[0] > .5f ? (py - top) / fmaxf(h, 1.f) : (px - left) / fmaxf(w, 1.f));
                float ring = border[0] > .01f && sh[1] > .001f ?
                    mt_sh_sat(sh[1] * mt_sh_sat(cov - mt_sh_sat(.5f - (d + border[0]) * scale))) : 0.f;
                c = (fill + (ink - fill) * u) * fmaxf(cov - ring, 0.f) + ring;
                noise = true;
            } else {
                c = mt_sh_glass(q, sx, sy, hw, hh, max_r, d, cov, scale, fill, border, ink, sh);
                noise = true;
            }
            mt_sh_write(row + ix, ix, y, c * clip, noise);
        }
    }
}

typedef struct {
    float x, y, dx, dy, half_aa, inv_aa;
    bool sharp, top_left;
} MtShapeEdge;

static inline MtShapeEdge mt_sh_edge(blood_f32x2 a, blood_f32x2 b, float sign, float aa, bool sharp) {
    float dx = (b[0] - a[0]) * sign, dy = (b[1] - a[1]) * sign;
    float band = aa * fmaxf(sqrtf(dx * dx + dy * dy), .00001f);
    // Choose a canonical origin for exact opposite signs at shared hard edges.
    if (sharp && (a[1] > b[1] || (a[1] == b[1] && a[0] > b[0]))) a = b;
    return (MtShapeEdge){a[0], a[1], dx, dy, sharp ? 0.f : .5f * band, 1.f / band,
                         sharp, dy < 0.f || (dy == 0.f && dx > 0.f)};
}

static inline float mt_sh_edge_cov(MtShapeEdge e, float d) {
    if (!e.sharp) return mt_sh_sat(.5f + d * e.inv_aa);
    return d > 0.f || (d == 0.f && e.top_left) ? 1.f : 0.f;
}

static void mt_triangle(MtRaster *r, const TriInst *q) {
    blood_f32x2 ab = q->b - q->a, ac = q->c - q->a;
    float area = ab[0] * ac[1] - ab[1] * ac[0];
    if (!isfinite(area) || fabsf(area) < .00001f) return;
    float lo_y = fminf(q->a[1], fminf(q->b[1], q->c[1])) - 1.5f;
    float hi_y = fmaxf(q->a[1], fmaxf(q->b[1], q->c[1])) + 1.5f;
    int y0 = mt_sh_lo(lo_y, r->sy, r->height), y1 = mt_sh_hi(hi_y, r->sy, r->height);
    if (y0 < r->y0) y0 = r->y0;
    if (y1 > r->y1) y1 = r->y1;
    if (y0 >= y1) return;
    float lo_x = fminf(q->a[0], fminf(q->b[0], q->c[0])) - 1.5f;
    float hi_x = fmaxf(q->a[0], fmaxf(q->b[0], q->c[0])) + 1.5f;
    int bound_l = mt_sh_lo(lo_x, r->sx, r->width), bound_r = mt_sh_hi(hi_x, r->sx, r->width);
    if (bound_l >= bound_r) return;
    float sign = area >= 0.f ? 1.f : -1.f, inv_area = 1.f / fabsf(area);
    float aa = fminf(r->aa, 1.f), inv_x = 1.f / r->sx, inv_y = 1.f / r->sy;
    uint32_t fl = q->meta[1], clip_ix = q->meta[0];
    MtShapeEdge e[3] = {
        mt_sh_edge(q->a, q->b, sign, aa, fl & 8u),
        mt_sh_edge(q->b, q->c, sign, aa, fl & 16u),
        mt_sh_edge(q->c, q->a, sign, aa, fl & 32u)
    };
    blood_f32x4 a = mt_sh_read(&q->ink_a), b = mt_sh_read(&q->ink_b), c = mt_sh_read(&q->ink_c);
    bool flat = !memcmp(&q->ink_a, &q->ink_b, sizeof(q->ink_a)) &&
                !memcmp(&q->ink_a, &q->ink_c, sizeof(q->ink_a));
    uint32_t packed = flat && a[3] >= 1.f ? mt_pack(a[0], a[1], a[2]) : 0u;
    for (int y = y0; y < y1; ++y) {
        float py = (y + .5f) * inv_y, left = lo_x, right = hi_x, base[3];
        // Intersect the three AA-expanded half planes before shading a row.
        for (int i = 0; i < 3; ++i) {
            base[i] = e[i].dx * (py - e[i].y);
            float z = base[i] + e[i].half_aa;
            if (e[i].dy > 0.f) right = fminf(right, e[i].x + z / e[i].dy);
            else if (e[i].dy < 0.f) left = fmaxf(left, e[i].x + z / e[i].dy);
            else if (z < 0.f) right = -1.f;
        }
        if (left > right) continue;
        int x0 = mt_sh_lo(left, r->sx, r->width), x1 = mt_sh_hi(right, r->sx, r->width);
        // Let the edge functions, rather than rounded scanline intersections,
        // assign ownership of a pixel exactly on a shared edge.
        if (x0 > bound_l) --x0;
        if (x1 < bound_r) ++x1;
        if (x0 >= x1) continue;
        bool clipped = clip_ix < r->clip_n &&
            (mt_clip(r, clip_ix, (x0 + .5f) * inv_x, py) < 1.f ||
             mt_clip(r, clip_ix, (x1 - .5f) * inv_x, py) < 1.f);
        uint32_t *row = r->pixels + (size_t)y * r->width;
        for (int x = x0; x < x1; ++x) {
            float px = (x + .5f) * inv_x;
            float d0 = base[0] - e[0].dy * (px - e[0].x);
            float d1 = base[1] - e[1].dy * (px - e[1].x);
            float d2 = base[2] - e[2].dy * (px - e[2].x);
            float cov = fminf(mt_sh_edge_cov(e[0], d0),
                              fminf(mt_sh_edge_cov(e[1], d1), mt_sh_edge_cov(e[2], d2)));
            if (clipped) cov *= mt_clip(r, clip_ix, px, py);
            if (!(cov > .0005f)) continue;
            if (flat) {
                if (cov == 1.f && a[3] >= 1.f) row[x] = packed;
                else mt_sh_write(row + x, x, y, a * cov, false);
                continue;
            }
            float wa = d1 * inv_area, wc = d0 * inv_area, wb = 1.f - wa - wc;
            if (wa < 0.f || wb < 0.f || wc < 0.f) {
                wa = fmaxf(wa, 0.f);
                wb = fmaxf(wb, 0.f);
                wc = fmaxf(wc, 0.f);
                cov /= wa + wb + wc;
            }
            mt_sh_write(row + x, x, y, (a * wa + b * wb + c * wc) * cov, true);
        }
    }
}
