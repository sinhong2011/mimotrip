"""Prepare a local, pinned Blood workspace for the Windows MimoTrip shell.

Only the isolated working copy is patched. Never write to Blood's package
cache. Every edit must match the documented host version exactly.
"""
from pathlib import Path
import argparse
import os
import re
import shutil
import subprocess
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[2]
TOOLS = Path(__file__).resolve().parent
REV = "c28f09053cb2fdabfd3bd6ee6aa8222ad3614309"


def replace(source, before, after):
    if source.count(before) != 1:
        raise ValueError("Unexpected Blood renderer revision at " + before[:48])
    return source.replace(before, after)


def patch(win):
    for header in ("shapes.h", "detail.h", "raster.h"):
        shutil.copyfile(TOOLS / header, win / header)
    path = win / "d3d12_win.c"
    src = path.read_text("utf8")
    src = replace(src, "struct UiGpu {", """
// Compact rendering targets opaque MimoTrip windows. The standard GPU path
// remains available for comparison, overlays and future image-based content.
bool mt_compact(void) {
    wchar_t value[16];
    DWORD n=GetEnvironmentVariableW(L"MIMOTRIP_RENDERER",value,16);
    return !(n==3 && !_wcsicmp(value,L"gpu"));
}
struct UiGpu {
    uint32_t *mt_pixels;
    bool mt_cpu;
""")
    src = replace(src, "    bool is_dcomp = (g->surf.kind == UI_WIN_SURFACE_DCOMP);\n    bool have_target", """
    if (g->mt_cpu) {
        if (pw == g->px_w && ph == g->px_h && g->mt_pixels) return true;
        if ((uint64_t)pw*ph > 64uLL*1024*1024) return false;
        uint32_t *pixels=malloc((size_t)pw*ph*sizeof(uint32_t));
        if (!pixels) return false;
        free(g->mt_pixels);
        g->mt_pixels=pixels;
        g->px_w=pw; g->px_h=ph;
        g->last_frame.valid=false;
        return true;
    }
    bool is_dcomp = (g->surf.kind == UI_WIN_SURFACE_DCOMP);
    bool have_target""")
    src = replace(src, "    g->text     = ui_text_create(g->scale);", """
    g->text=ui_text_create(g->scale);
    if(mt_compact() && !g->surf.is_overlay && g->surf.kind!=UI_WIN_SURFACE_DCOMP &&
       g->fence_ev && g->quads && g->tris && g->glyphs && g->clips && g->imgs && g->text) {
        g->mt_cpu=true;
        if(configure_targets(g)) return g;
        g->mt_cpu=false;
    }""")
    src = replace(src, "    free(g->ct_quads);\n    free(g->strokes);",
                  "    free(g->mt_pixels);\n    free(g->ct_quads);\n    free(g->strokes);")
    src = replace(src, "uint64_t ui_gpu_render(\n", '#include "raster.h"\nuint64_t ui_gpu_render(\n')
    src = replace(src, "    if (!check_device_ok(g) || !configure_targets(g)) return 0uLL;", """
    uint64_t mt_start=now_us();
    if (g->mt_cpu && images && image_count) return 0uLL;
    if ((!g->mt_cpu && !check_device_ok(g)) || !configure_targets(g)) return 0uLL;""")
    # Preserve upstream stroke sorting, pixel snapping and CT mask generation.
    pre = src.index("    // 7. Acquire ring slot")
    post = src.index("    float kx = ",pre)
    ring = src[pre:post]
    src = src[:pre] + """
    uint64_t t0=now_us();
    uint32_t ri=g->ring_ix;
    uint8_t *slot_cpu=NULL;
    if(!g->mt_cpu) {
""" + ring.replace("    uint64_t t0 = now_us();","").replace("    uint32_t ri = g->ring_ix;", "").replace("uint8_t *slot_cpu =", "slot_cpu =") + """
    memcpy(slot_cpu + g->off_uni, &u, sizeof(u));
    }
""" + src[post:]
    src = replace(src, "    memcpy(slot_cpu + g->off_uni, &u, sizeof(u));\n    if (qn", "    if (qn")
    src = replace(src, "        memcpy(slot_cpu + g->off_quads,", "        if(!g->mt_cpu) memcpy(slot_cpu + g->off_quads,")
    src = replace(src, "    if (tn > 0u) {\n        if (tn > g->tri_cap[ri]", """
    const StrokeInst *s_src = strokes_sorted ? strokes : g->strokes;
    if(!g->mt_cpu) {
    if (tn > 0u) {
        if (tn > g->tri_cap[ri]""")
    src = replace(src, "    const StrokeInst *s_src = strokes_sorted ? strokes : g->strokes;\n    if (sn > 0u) memcpy", "    if (sn > 0u) memcpy")
    src = replace(src, "    lf->base_s_band_n = collect_stroke_bands(", "    }\n    lf->base_s_band_n = collect_stroke_bands(")
    src = replace(src, "    // 8. Record D3D12 command list.", """
    if(g->mt_cpu) {
        lf->ct_ready=any_ct_glyph && ui_text_atlas_rgba(g->text)!=NULL;
        lf->ct_params=pack_ct_params(&ct_p);
        lf->gray_params=pack_gray_params(&ct_p);
        return mt_present(g,s_src,use_offscreen,mt_start);
    }
    // 8. Record D3D12 command list.""")
    src = replace(src, "    if (dst_cap < tight_total || tight_total > (uint64_t)SIZE_MAX) return 0uLL;", """
    if (dst_cap < tight_total || tight_total > (uint64_t)SIZE_MAX) return 0uLL;
    if (g->mt_cpu) {
        if(!g->last_frame.valid || !g->mt_pixels) return 0uLL;
        memcpy(dst,g->mt_pixels,(size_t)tight_total);
        return tight_total;
    }""")
    path.write_text(src,encoding="utf8",newline="\n")
    # The shelf allocator never writes beyond its last populated row.
    # Clearing only used rows keeps zero-initialized pages untouched.
    path = win / "text_win.c"
    src = path.read_text("utf8")
    src = replace(src, "    memset(t->atlas, 0, (size_t)UI_ATLAS_DIM * UI_ATLAS_DIM);", """
    size_t used_rows = (size_t)t->shelf_y + t->shelf_h;
    if (used_rows > UI_ATLAS_DIM) used_rows = UI_ATLAS_DIM;
    memset(t->atlas, 0, used_rows * UI_ATLAS_DIM);""")
    src = replace(src, "memset(t->atlas_rgba, 0, (size_t)UI_ATLAS_DIM * UI_ATLAS_DIM * 4u);",
                  "memset(t->atlas_rgba, 0, used_rows * UI_ATLAS_DIM * 4u);")
    path.write_text(src,encoding="utf8",newline="\n")
    path = win / "shell_win.c"
    src = path.read_text("utf8")
    # Align Blood's Fluent window controls with the one-row application header.
    # The same constant determines the native non-client hit-test band.
    src = replace(src, "#define WIN_CAPTION_BTN_H               32.0f",
                  "#define WIN_CAPTION_BTN_H               60.0f")
    src = replace(src, "lx < WIN_SYSMENU_SIZE_PT && ly < WIN_SYSMENU_SIZE_PT",
                  "lx >= 24.0f && lx < 58.0f && ly >= 14.0f && ly < 46.0f")
    # The unified host has already changed its active state and repainted.
    # DefWindowProc still draws a classic second caption on some Win32
    # desktops even with lParam=-1. Acknowledge the activation change here.
    src = replace(src, """                // Passing (LPARAM)-1 prevents DefWindowProcW from repainting the non-client frame.
                return def_window_proc_unborrowed(&wb, hwnd, msg, wp, (LPARAM)-1);""",
                  "                return TRUE;")
    src = replace(src, '#include "ui_win.h"', '''#include "ui_win.h"
extern bool mt_compact(void);
extern bool mt_repaint(UiGpu *gpu, HDC dc);''')
    src = replace(src, "        try_dcomp = SUCCEEDED(DCompositionCreateDevice(",
                  "        try_dcomp = (!mt_compact() || s->is_overlay) && SUCCEEDED(DCompositionCreateDevice(")
    src = replace(src, "        case WM_ERASEBKGND:", """
        case WM_PAINT:
            if (s->gpu && !s->uses_dcomp && mt_compact()) {
                PAINTSTRUCT ps;
                HDC dc=BeginPaint(hwnd,&ps);
                (void)mt_repaint(s->gpu,dc);
                EndPaint(hwnd,&ps);
                return 0;
            }
            return def_window_proc_unborrowed(&wb,hwnd,msg,wp,lp);
        case WM_ERASEBKGND:""")
    # Offscreen opt-in replay. Repeat the same prepared commands, including
    # text shaping, with no synthetic sleeps or display present in the timer.
    start = src.index("    uint64_t us = ui_gpu_render(")
    end = src.index("    s->in_present = false;",start)
    render = src[start:end].replace("uint64_t us =", "us =")
    src = src[:start] + """
    uint64_t us = 0;
    wchar_t bench[4];
    bool replay = s->headless && s->png_path &&
        GetEnvironmentVariableW(L"MIMOTRIP_REPLAY",bench,4)==1 && bench[0]==L'1';
    uint64_t costs[120];
    for (unsigned k=0; k<(replay?125u:1u); ++k) {
        if(k) ui_gpu_set_icon_run_prefix(s->gpu, ic_prefix);
        uint64_t begin = replay ? blood_ui_now_ns() : 0;
""" + render + """
        if(!us) break;
        if(k>=5) costs[k-5]=(blood_ui_now_ns()-begin)/1000;
    }
    if(replay && us) {
        qsort(costs,120,sizeof(uint64_t),cmp_u64);
        printf("MIMO_REPLAY_US %llu %llu %llu %llu\\n",
            (unsigned long long)costs[59],(unsigned long long)costs[113],
            (unsigned long long)costs[118],(unsigned long long)costs[119]);
    }
""" + src[end:]
    src=replace(src,"  GPU submit: n=","  Render: n=")
    path.write_text(src,encoding="utf8",newline="\n")


def stage_package(source, dest):
    # Both the app and Dracula must use the same patched local ui. Keep each
    # package's FFI grants but remove external-package source and callback pins.
    dest.mkdir(parents=True, exist_ok=True)
    for path in source.glob("*.blood"):
        if path.name not in {"package.blood", "workspace.blood"}:
            shutil.copyfile(path, dest / path.name)
    manifest = (source / "package.blood").read_text("utf8")
    manifest = replace(manifest, 'source: .Blood, allow_ffi: true, allow_callbacks: ["blood_ui_live_relayout_cb"]',
                       'allow_ffi: true')
    manifest = replace(manifest, 'name: "ui.app", source: .Blood,', 'name: "ui.app",')
    if 'name: "motion", source: .Blood' in manifest:
        manifest = replace(manifest, 'name: "motion", source: .Blood', 'name: "motion"')
    if 'name: "ui.tokens"' in manifest:
        manifest = replace(manifest, 'name: "ui.tokens", source: .Blood', 'name: "ui.tokens"')
    (dest / "package.blood").write_text(manifest, encoding="utf8", newline="\n")


def sources(work, explicit):
    if explicit:
        return explicit.resolve(strict=True)
    cache = Path(os.getenv("LOCALAPPDATA", Path.home() / ".cache")) / "blood/pkgs/git"
    for candidate in [ROOT / ".tools/official.git", *cache.glob("*.git")]:
        if candidate.is_dir() and not subprocess.run(
            ["git", "--git-dir", candidate, "cat-file", "-e", REV + "^{commit}"],
            stderr=subprocess.DEVNULL,
        ).returncode:
            return candidate
    repo = work / "upstream.git"
    subprocess.run(["git", "init", "--bare", repo], check=True)
    subprocess.run(["git", "--git-dir", repo, "fetch", "--depth=1",
                    "https://github.com/anomalyco/blood.git", "refs/tags/v0.0.30"], check=True)
    return repo


def stage(out, repo):
    desktop = ROOT / "desktop"
    lock = (desktop / "package.lock").read_text("utf8")
    workspace = (desktop / "workspace.blood").read_text("utf8")
    if 'toolchain: "0.0.30"' not in workspace or set(re.findall(r'commit: "([a-f0-9]+)"',lock)) != {REV}:
        raise ValueError("Review Windows renderer changes for the new Blood release")
    out.mkdir(parents=True, exist_ok=True)
    archive = out / "blood-host.zip"
    repo = sources(out, repo)
    subprocess.run(["git","--git-dir",str(repo),"archive","--format=zip","-o",str(archive),
                    REV,"pkg/abi","pkg/color","pkg/gpu","pkg/motion","pkg/ui","pkg/verify"],check=True)
    with zipfile.ZipFile(archive) as z:
        z.extractall(out)
    dest = out / "desktop"
    stage_package(desktop, dest)
    stage_package(desktop / "pkg/dracula", out / "pkg/dracula")
    (dest / "lib").mkdir(parents=True,exist_ok=True)
    for lib in ("mimo.lib","app.res"):
        shutil.copyfile(desktop / "lib" / lib, dest / "lib" / lib)
    members = ["desktop","pkg/dracula",*re.findall(r'path: "(pkg/[a-z_/]+)"',lock),"pkg/verify"]
    (out/"workspace.blood").write_text('Workspace { toolchain: "0.0.30", members: ['+
        ','.join(f'"{m}"' for m in members)+'] }\n',encoding="utf8",newline="\n")
    patch(out/"pkg/ui/win")


if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--repo",type=Path)
    cli.add_argument("--out",type=Path,default=ROOT/"target/fg-stage")
    cli.add_argument("--compiler",type=Path,help="build in a fresh temporary workspace")
    cli.add_argument("--exe",type=Path,help="output UI executable for --compiler")
    args=cli.parse_args()
    if args.compiler:
        if not args.exe:
            cli.error("--compiler requires --exe")
        parent=args.out.resolve()
        parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=parent, prefix="ws-") as work:
            dst=Path(work)
            stage(dst,args.repo)
            subprocess.run([str(args.compiler.resolve(strict=True)), "build", "--offline",
                            "--release", "-o", str(args.exe.resolve())], cwd=dst/"desktop", check=True)
    else:
        stage(args.out.resolve(),args.repo)
