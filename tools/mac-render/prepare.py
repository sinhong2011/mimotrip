"""Build MimoTrip using a disposable copy of the pinned Blood macOS host.

Never edit installed packages. Prefer a local pinned repository, then the
Blood git cache, then a fresh checkout verified against desktop/package.lock.
"""
import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import zipfile

from metal import patch as pack_cache_rows
from shell import launch

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
REV = "c28f09053cb2fdabfd3bd6ee6aa8222ad3614309"


def replace(src, before, after):
    if src.count(before) != 1:
        raise ValueError("Review macOS renderer integration at " + before[:50])
    return src.replace(before, after)


def sources(work, explicit):
    if explicit:
        return explicit.resolve(strict=True)
    cached = Path(os.getenv("XDG_CACHE_HOME", Path.home() / ".cache")) / "blood/pkgs/git"
    for candidate in [ROOT / ".tools/official.git", *cached.glob("*.git")]:
        if candidate.is_dir() and not subprocess.run(
            ["git", "--git-dir", candidate, "cat-file", "-e", REV + "^{commit}"],
            stderr=subprocess.DEVNULL,
        ).returncode:
            return candidate
    repo = work / "blood.git"
    subprocess.run(["git", "init", "--bare", repo], check=True)
    subprocess.run(["git", "--git-dir", repo, "fetch", "--depth=1",
                    "https://github.com/anomalyco/blood.git", "refs/tags/v0.0.30"], check=True)
    return repo


def stage_package(src, out):
    out.mkdir(parents=True)
    for item in src.glob("*.blood"):
        if item.name not in ("package.blood", "workspace.blood"):
            shutil.copyfile(item, out / item.name)
    manifest = (src / "package.blood").read_text("utf8")
    manifest = replace(manifest, 'source: .Blood, allow_ffi: true, allow_callbacks: ["blood_ui_live_relayout_cb"]',
                       'allow_ffi: true')
    manifest = replace(manifest, 'name: "ui.app", source: .Blood,', 'name: "ui.app",')
    if 'name: "motion", source: .Blood' in manifest:
        manifest = replace(manifest, 'name: "motion", source: .Blood', 'name: "motion"')
    if 'name: "ui.tokens"' in manifest:
        manifest = replace(manifest, 'name: "ui.tokens", source: .Blood', 'name: "ui.tokens"')
    (out / "package.blood").write_text(manifest, "utf8")


def patch(mac):
    launch(mac)
    pack_cache_rows(mac)
    path = mac / "metal_mac.m"
    src = path.read_text("utf8")
    src = replace(src, "struct UiMetal {", (HERE / "drawables.h").read_text("utf8") + """
struct UiMetal {
    MimoDrawablePool *mimoPool;""")
    src = replace(src, "        m->layer.maximumDrawableCount = 3;", """
        m->layer.maximumDrawableCount = 3;
        const char *policy = getenv("MIMOTRIP_RENDERER");
        if ((!policy || strcmp(policy, "stock") != 0) && [NSThread isMainThread] &&
            (m->mimoPool = [MimoDrawablePool new])) {
            m->mimoPool->layer = m->layer;
            for (unsigned i = 0; i < RING_COUNT; ++i)
                m->mimoPool->done[i] = m->gpu_done[i];
        }""")
    src = replace(src, "        if (ov_drawable) m->overlay_dirty = has_overlay;", """
        if (drawable && m->mimoPool && [NSThread isMainThread])
            [m->mimoPool submitted:!m->overlay_layer];
        if (ov_drawable) m->overlay_dirty = has_overlay;""")
    src = replace(src, "    m->layer = nil;", "    m->mimoPool = nil;\n    m->layer = nil;")
    path.write_text(src, "utf8")
    path = mac / "shell_mac.m"
    src = path.read_text("utf8")
    start = src.index("    uint64_t mus = ui_metal_render_frame(")
    stop = src.index("    uint64_t sync_flush_ns = 0uLL;", start)
    render = src[start:stop].replace("uint64_t mus =", "mus =")
    path.write_text(src[:start] + """
    // Optional headless replay for comparing identical prepared commands.
    uint64_t mus = 0, cost[120];
    bool replay = s->headless && getenv("MIMOTRIP_REPLAY") &&
                  !strcmp(getenv("MIMOTRIP_REPLAY"), "1");
    for (unsigned n = 0; n < (replay ? 125u : 1u); ++n) {
        uint64_t start = replay ? shell_now_ns(s) : 0;
""" + render + """
        if (mus == 0) break;
        if (n >= 5) cost[n-5] = (shell_now_ns(s) - start) / 1000;
    }
    if (replay && mus) {
        qsort(cost, 120, sizeof(uint64_t), cmp_u64);
        printf("MIMO_REPLAY_US %llu %llu %llu %llu\\n",
            (unsigned long long)cost[59], (unsigned long long)cost[113],
            (unsigned long long)cost[118], (unsigned long long)cost[119]);
    }
""" + src[stop:], "utf8")


def stage(work, repo):
    desktop = ROOT / "desktop"
    lock = (desktop / "package.lock").read_text("utf8")
    if ('toolchain: "0.0.30"' not in (desktop / "workspace.blood").read_text("utf8")
            or set(re.findall(r'commit: "([a-f0-9]+)"', lock)) != {REV}):
        raise ValueError("Review macOS renderer for the new Blood version.")
    archive = work / "src.zip"
    subprocess.run(["git", "--git-dir", sources(work, repo), "archive", "--format=zip",
                    "-o", archive, REV, "pkg/abi", "pkg/color", "pkg/gpu", "pkg/motion",
                    "pkg/ui", "pkg/verify"], check=True)
    with zipfile.ZipFile(archive) as z:
        z.extractall(work)
    stage_package(desktop, work / "desktop")
    stage_package(desktop / "pkg/dracula", work / "pkg/dracula")
    (work / "desktop/lib").mkdir()
    shutil.copyfile(desktop / "lib/libmimo.a", work / "desktop/lib/libmimo.a")
    members = ["desktop", "pkg/dracula", *re.findall(r'path: "(pkg/[a-z_/]+)"', lock), "pkg/verify"]
    (work / "workspace.blood").write_text('Workspace { toolchain: "0.0.30", members: [' +
        ','.join(f'"{m}"' for m in members) + '] }\n', "utf8")
    patch(work / "pkg/ui/mac")


def profile_launch(mac):
    """Test-only checkpoints. Measure launch separately from the release RSS gate."""
    path = mac / "shell_mac.m"
    src = '#include "stages.h"\n' + path.read_text("utf8")
    (mac / "stages.h").write_text((HERE / "stages.h").read_text("utf8"), "utf8")
    for anchor, name in [
        ("    if (g_app_inited) return;", "initial"),
        ("    NSWindow.allowsAutomaticWindowTabbing = NO;", "app"),
        ("    build_native_menus(g_app_delegate, resolve_app_name(bundle));", "menu"),
        ("            win.titleVisibility = NSWindowTitleHidden;", "window"),
        ("        s->metal = ui_metal_create((__bridge void *)mv.layer, s->w_pt, s->h_pt, s->scale, false);", "metal"),
    ]:
        src = replace(src, anchor, anchor + f'\n    mimoStage("{name}");')
    anchor = "    uint64_t mus = 0, cost[120];"
    src = replace(src, anchor, anchor + """
    static bool first = true;
    if (first) mimoStage("before_draw");""")
    anchor = "    uint64_t sync_flush_ns = 0uLL;"
    src = replace(src, anchor, """    if (first) {
        first = false;
        mimoStage("after_draw");
    }
""" + anchor)
    path.write_text(src, "utf8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compiler", required=True, type=Path)
    parser.add_argument("--exe", required=True, type=Path)
    parser.add_argument("--repo", type=Path)
    parser.add_argument("--probe", action="store_true", help="compile isolated local input tests only")
    args = parser.parse_args()
    (ROOT / "target").mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=ROOT / "target", prefix="mac-metal-") as tmp:
        stage(Path(tmp), args.repo)
        if args.probe:
            profile_launch(Path(tmp) / "pkg/ui/mac")
            path = Path(tmp) / "pkg/ui/mac/metal_mac.m"
            src = replace(path.read_text("utf8"), "struct UiMetal {",
                          (HERE / "events.h").read_text("utf8") + "\nstruct UiMetal {")
            src = replace(src, "        m->layer.framebufferOnly = YES;",
                          "        m->layer.framebufferOnly = NO;")
            src = replace(src, "        // Holding an inflight permit guarantees",
                          "        mimoReadback(drawable, cb);\n        // Holding an inflight permit guarantees")
            path.write_text(src, "utf8")
        subprocess.run([args.compiler.resolve(strict=True), "build", "--offline", "--release",
                        "-o", args.exe.resolve()], cwd=Path(tmp) / "desktop", check=True)
