"""List modules selected by the actual iOS build, including their license texts."""
from pathlib import Path
from subprocess import check_output
import sys


def go(*args):
    return check_output(["go", *args], text=True).strip()


def notices(tags):
    print("MimoGo · third-party software used by the iOS app and Packet Tunnel")
    print("Source versions, checksums and build scripts are in ios/tools/gomobile.")
    print("Xray-core v26.12.22 (MPL-2.0), sing-box v1.14.12 (GPL-3.0-or-later),")
    print("and Mihomo v1.19.36 (GPL-3.0) are linked into one Go archive.")
    print("The mobile bridge uses upstream Go module source without local edits.")
    print("For distribution, supply the corresponding source and build materials")
    print("under the applicable licenses. These notices alone do not supply source.")

    template = "{{with .Module}}{{.Path}}|{{.Version}}|{{.Dir}}{{end}}"
    modules = go("list", "-deps", "-tags", tags, "-f", template, ".")
    named = {("Go standard library", go("env", "GOVERSION"), go("env", "GOROOT"))}
    for row in modules.splitlines():
        if row and not row.startswith("app.mimotrip/mobile|"):
            named.add(tuple(row.split("|")))
    print(f"\n{len(named)} source packages including the Go standard library")
    for module, version, directory in sorted(named):
        print("\n" + "=" * 72)
        print(f"{module}  {version}")
        if module.startswith("github.com/"):
            print("https://" + "/".join(module.split("/")[:3]))
        elif module != "Go standard library":
            print(f"https://pkg.go.dev/{module}@{version}")
        else:
            print("https://go.dev/")
        root = Path(directory)
        files = [p for p in root.iterdir() if p.is_file() and p.name.upper().startswith(
            ("LICENSE", "LICENCE", "NOTICE", "COPYING", "COPYRIGHT", "PATENTS"))]
        if not files:
            files = list(root.glob("*/LICENSE"))
        if not files:
            raise RuntimeError(f"Missing license text for {module}")
        for path in sorted(files):
            print(f"\n{path.relative_to(root)}\n")
            print(path.read_text(encoding="utf-8-sig").rstrip())


if __name__ == "__main__":
    notices(sys.argv[1])
