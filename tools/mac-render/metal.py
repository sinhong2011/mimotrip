"""Densely back Blood's caches and reuse masks of static system UI glyphs."""
import json
from pathlib import Path
import re


def public_labels():
    # Allow complete UI literals only. No runtime text, user profiles or node
    # names are read at build time, nor serialized by the renderer.
    view = (Path(__file__).resolve().parents[2] / "desktop/view.blood").read_text("utf8")
    literals = {s for s in re.findall(r'"([^"\\\r\n]{0,96})"', view)
                if "$" not in s and re.search("[\u3400-\u9fff]", s)}
    literals.update({"MimoTrip 已啟動", "自動選擇", "核心   —", "介面   —", "已停止本機代理",
                     "已解鎖本機節點", "已選取節點", "已套用本機連接埠", "正在切換核心，現有連線會中斷…",
                     "已切換分流模式", "已啟用系統代理", "已還原系統代理", "已選擇本機代理",
                     "已套用規則分流", "已切換訂閱來源", "已選擇 TUN，啟動代理時生效",
                     "正在讀取訂閱…", "正在測試 TCP 延遲…", "正在測試 HTTPS 連線…",
                     "已加密儲存到這台裝置", "正在加密…", "正在解鎖…", "已清除本次使用的節點"})
    for name in ("自動選擇", "Xray", "Xray-core", "Rust Lite", "mihomo", "sing-box"):
        literals.update({f"核心偏好 · {name}", f"本機代理已啟動 · {name}",
                         f"正在啟動 {name}…", f"{name} 運作中"})
    cases = {}
    for literal in sorted(literals):
        n = len(literal.encode())
        cases.setdefault(n, []).append(f'!memcmp(s, {json.dumps(literal, ensure_ascii=False)}, {n})')
    lines = [f"case {n}: return " + " ||\n        ".join(cases[n]) + ";" for n in sorted(cases)]
    return """
static bool mt_public_label(const void *text, size_t n) {
    const uint8_t *s = text;
    // Only the fixed Chinese labels in these counters use PingFang.
    if (n > 9 && n <= 40) {
        size_t start = 0, end = n;
        if (!memcmp(s, "介面   ", 9) || !memcmp(s, "核心   ", 9) ||
            !memcmp(s, "本次共", 9)) start = 9;
        else if (!memcmp(s, "峰值 ", 7)) start = 7;
        else if (n > 10 && !memcmp(s + n - 10, " 個節點", 10)) {
            end = n - 10;
            if (end > 10 && !memcmp(s, "已匯入 ", 10)) start = 10;
        }
        if (start || end < n) {
            bool valid = true;
            for (size_t i = start; i < end; ++i)
                if (!s[i] || !strchr(end == n ? "0123456789. KMGTiB" : "0123456789", s[i]))
                    valid = false;
            if (valid) return true;
        }
    }
    switch (n) {
    """ + "\n    ".join(lines) + """
    default: return false;
    }
}
"""


def patch(mac):
    path = mac / "metal_mac.m"
    src = path.read_text("utf8")

    def edit(before, after):
        nonlocal src
        if src.count(before) != 1:
            raise ValueError("Review Blood Metal cache layout at " + before[:48])
        src = src.replace(before, after)

    # The stock renderer scatters the first few hundred entries over many
    # pages of four calloc'd arrays. Use dense physical indices for the same
    # logical slots. The backing arrays never move, even when a lookup misses
    # or an atlas upload is deferred. All mutations stay on the render thread
    # except width lookups, which remain protected by the caller's width_mu.
    edit("struct UiMetal {", """
_Static_assert(GLYPH_HASH_SIZE <= UINT16_MAX && CP_GLYPH_SETS <= UINT16_MAX &&
               LABEL_SETS <= UINT16_MAX && WIDTH_CACHE_SIZE <= UINT16_MAX, "slot index");
static inline uint32_t mimo_row(uint16_t *slots, uint16_t *used, uint32_t hash_slot) {
    uint16_t row = slots[hash_slot];
    if (!row) slots[hash_slot] = row = ++*used;
    return row - 1u;
}
struct UiMetal {
    uint16_t glyph_rows[GLYPH_HASH_SIZE], glyph_used;
    uint16_t cp_rows[CP_GLYPH_SETS], cp_used;
    uint16_t label_rows[LABEL_SETS], label_used;
    uint16_t width_rows[WIDTH_CACHE_SIZE], width_used;""")
    edit("uint32_t slot = (idx + probe) & mask;\n        if (!m->glyph_map[slot].used)",
         "uint32_t slot = mimo_row(m->glyph_rows, &m->glyph_used, (idx + probe) & mask);\n"
         "        if (!m->glyph_map[slot].used)")
    edit("m->labels[(h ^ (h >> 32)) & (LABEL_SETS - 1)]",
         "m->labels[mimo_row(m->label_rows, &m->label_used, (h ^ (h >> 32)) & (LABEL_SETS - 1))]")
    edit("s < LABEL_SETS; s++", "s < m->label_used; s++")
    edit("(size_t)(h & (CP_GLYPH_SETS - 1u)) * CP_GLYPH_WAYS",
         "(size_t)mimo_row(m->cp_rows, &m->cp_used, h & (CP_GLYPH_SETS - 1u)) * CP_GLYPH_WAYS")
    for key in ["(start + i)", "start"]:
        k = key + " & (WIDTH_CACHE_SIZE - 1u)"
        edit(f"m->width_cache[{k}]", f"m->width_cache[mimo_row(m->width_rows, &m->width_used, {k})]")
    for name, array in [("glyph", "glyph_map"), ("label", "labels"), ("cp", "cp_glyphs"),
                        ("width", "width_cache")]:
        length = (f"sizeof(m->{array})" if name != "cp" else
                  "(size_t)CP_GLYPH_SETS * CP_GLYPH_WAYS * sizeof(CpGlyphEntry)")
        row = f"sizeof(m->{array}[0])" if name != "cp" else "CP_GLYPH_WAYS * sizeof(CpGlyphEntry)"
        edit(f"memset(m->{array}, 0, {length});",
             f"memset(m->{array}, 0, (size_t)m->{name}_used * {row});\n"
             f"    memset(m->{name}_rows, 0, sizeof(m->{name}_rows));\n"
             f"    m->{name}_used = 0;")
    header = Path(__file__).with_name("glyphs.h").read_text("utf8")
    header += "\n" + Path(__file__).with_name("prefetch.h").read_text("utf8")
    edit("struct UiMetal {", header + public_labels() + """
struct UiMetal {
    MtLabels *mt_labels;
    bool mt_public, mt_checked;""")
    anchor = "static void clear_font_ids(UiMetal *m) {"
    edit(anchor, anchor + """
    if (m->mt_labels) memset(m->mt_labels->fonts, 0, sizeof(m->mt_labels->fonts));""")
    anchor = "(uint64_t)tr->byte_off + (uint64_t)tr->byte_len > text_len) continue;"
    edit(anchor, anchor + """
        m->mt_public = mt_public_label(text_bytes + tr->byte_off, tr->byte_len);""")
    bounds = "CTFontGetBoundingRectsForGlyphs(font, kCTFontOrientationHorizontal, &glyph, NULL, 1)"
    edit(f"    CGRect bb = {bounds};", """
    uint8_t mt_k[32];
    bool mt_store = false;
    const MtMask *mt_hit = NULL;
    if (!is_color && (m->mt_public || m->mt_labels)) {
        if (!m->mt_checked) {
            m->mt_checked = true;
            m->mt_labels = mt_open();
        }
        MtLabels *c = m->mt_labels;
        if (c && mt_key(c, font, font_id, m->scale, glyph, subbin, mt_k)) {
            uint32_t offset = *mt_bucket(c, mt_k);
            if (offset) mt_hit = (const MtMask *)(c->data + offset - 1);
            else mt_store = m->mt_public;
        }
    }
    CGRect bb = mt_hit ? mt_hit->box : """ + bounds + ";")
    edit("    uint64_t raster_dt = 0uLL;", "")
    anchor = "    for (int y = 0; y < gh; y++) memset(scratch + (size_t)y * scratch_stride, 0, clear_row_bytes);"
    edit(anchor, """
    uint64_t raster_dt = 0uLL;
    if (mt_hit && (int)mt_hit->width == gw && (int)mt_hit->height == gh) {
        const uint8_t *pixels = (const uint8_t *)(mt_hit + 1);
        for (int y = 0; y < gh; ++y)
            memcpy(scratch + (size_t)y * scratch_stride, pixels + (size_t)y * gw, gw);
    } else {
    """ + anchor.strip())
    anchor = "    // Trim exact-zero outer rasterization padding"
    edit(anchor, """    if (mt_store) mt_save(m->mt_labels, mt_k, bb, gw, gh, scratch, scratch_stride);
    }
""" + anchor)
    edit("if (m->glyph_budget_active) {\n                m->glyph_raster_ns -= raster_dt;",
         "if (raster_dt) {\n                m->glyph_raster_ns -= raster_dt;")
    anchor = "        if (ov_drawable) m->overlay_dirty = has_overlay;"
    edit(anchor, """        if (m->mt_labels && !m->mt_labels->flushed && !m->glyph_budget_short &&
            m->mt_labels->dirty) {
            mt_flush(m->mt_labels);
            m->mt_labels->flushed = true;
        }
""" + anchor)
    anchor = "    m->layer = nil;"
    edit(anchor, """    if (m->mt_labels) {
        mt_flush(m->mt_labels);
        close(m->mt_labels->directory);
        free(m->mt_labels);
        m->mt_labels = NULL;
    }
""" + anchor)
    path.write_text(src, "utf8")

    # Start once before AppKit initialization, never on an in-frame miss.
    path = mac / "shell_mac.m"
    src = path.read_text("utf8")
    anchor = "    if (g_app_inited) return;"
    edit(anchor, anchor + """
    extern void mt_start_prefetch(void);
    mt_start_prefetch();""")
    path.write_text(src, "utf8")
