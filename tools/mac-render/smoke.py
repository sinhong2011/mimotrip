"""Exercise Blood's own Metal cache, concurrency and image tests on the modified host."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile

from prepare import ROOT, stage


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", type=Path, help="local pinned Blood Git repository")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as directory:
        work = Path(directory)
        stage(work, args.repo)
        # Exercise NSTextInputClient after the first editor activates. Only
        # patch the staged test executable, never the packaged UI.
        shell = work / "pkg/ui/mac/shell_mac.m"
        source = shell.read_text("utf-8")
        marker = "        // (g) setMarkedText:"
        if source.count(marker) != 1:
            raise ValueError("Blood IME smoke test changed")
        check = r"""
        if (ok) {
            uint8_t preedit[32] = {0};
            [mv setMarkedText:@"注音" selectedRange:NSMakeRange(2, 0)
                     replacementRange:NSMakeRange(NSNotFound, 0)];
            ok = [mv hasMarkedText] && blood_ui_ime_preedit(h, preedit, sizeof preedit) == 6
                 && memcmp(preedit, "注音", 6) == 0;
            [mv unmarkText];
            ok = ok && ![mv hasMarkedText] && blood_ui_ime_preedit(h, preedit, sizeof preedit) == 0;
            if (!ok) fprintf(stderr, "Chinese marked text or cancellation failed\n");
        }
"""
        shell.write_text(source.replace(marker, check + marker), "utf-8")
        frameworks = "Cocoa Metal QuartzCore CoreText ImageIO UniformTypeIdentifiers Carbon CoreVideo IOSurface"
        link = [arg for framework in frameworks.split() for arg in ("-framework", framework)]
        binary = work / "smoke"
        subprocess.run(["xcrun", "clang", "-std=c23", "-Wall", "-Wextra", "-Werror",
                        "-fobjc-arc", "-DUI_METAL_TEST", "smoke_mac.m", "shell_mac.m",
                        "metal_mac.m", "a11y_mac.m", *link, "-o", binary],
                       cwd=work / "pkg/ui/mac", check=True, timeout=120)
        env = dict(HOME=directory, TMPDIR=directory, CFFIXED_USER_HOME=directory,
                   PATH=os.defpath, LANG="en_US.UTF-8", MallocSpaceEfficient="1", MallocMaxMagazines="2")
        render = ["--headless-render", work / "test.png"]
        cases = [
            (["--metal-startup"], ["font_concurrency=ok", "ime_repeat=ok", "atlas_clear=ok", "color_emoji=ok"]),
            (render + ["--frames", "180"], ["frames=180 ", "label_cache=ok", "evicted=1 -> ok"]),
            (render + ["--large-glyphs"], ["pressure=ok fallback=ok", "sweep_recover=ok",
                                           "alloc_fail=ok", "oversized=ok"]),
        ]
        for flags, expected in cases:
            result = subprocess.run([binary, *flags], cwd=work, env=env, capture_output=True,
                                    text=True, timeout=120)
            if result.returncode or not all(token in result.stdout for token in expected):
                raise SystemExit(result.stdout + result.stderr)
            print("PASS", *expected)


if __name__ == "__main__":
    main()
