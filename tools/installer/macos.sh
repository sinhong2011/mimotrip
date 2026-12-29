#!/bin/sh
# Build both direct-download assets without mounting a disk or using Finder.
# The app is signed upstream. MIMO_DMG_IDENTITY optionally names an existing
# code-signing identity for the outer disk image only.
set -eu

fail() { printf '%s\n' "$*" >&2; exit 1; }
[ "$#" -eq 3 ] || fail "Usage: $0 source.tar.gz output_dir version"
[ "$(uname -s)" = Darwin ] || fail "Building MimoTrip.dmg requires macOS."
[ -f "$1" ] && [ -s "$1" ] || fail "Missing macOS release archive."
version=$3
mkdir -p "$2"
out=$(cd "$2" && pwd -P)
archive=MimoTrip-macOS-arm64.tar.gz
image=MimoTrip.dmg
for asset in "$archive" "$image"; do
    [ ! -d "$out/$asset" ] && [ ! -L "$out/$asset" ] || fail "Invalid output path: $asset"
done
work=$(mktemp -d "$out/.mimotrip-dmg.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
trap 'exit 1' HUP INT TERM
stage="$work/volume"
app="$stage/MimoTrip.app"
mkdir "$stage"
cp "$1" "$work/$archive"

# Check the exact archive we will publish. Extract regular app files by hand
# to keep unexpected paths, links and special files out of the staging tree.
python3 -I - "$work/$archive" "$stage" "$version" <<'PY'
from pathlib import Path
import plistlib
import shutil
import sys
import tarfile

archive, folder, version = sys.argv[1:]
stage = Path(folder)
seen = set()
total = 0
with tarfile.open(archive, "r|gz") as source:
    for member in source:
        path = member.name.split("/")
        key = member.name.casefold()
        total += member.size
        if (len(seen) >= 512 or total > 512 * 1024 * 1024 or member.size < 0
                or key in seen or path[0] != "MimoTrip-mac-arm64"
                or any(p in ("", ".", "..") or "\\" in p or ":" in p for p in path)
                or not (member.isfile() or member.isdir())):
            raise SystemExit("Unexpected macOS archive structure")
        seen.add(key)
        if len(path) == 1 and member.isdir():
            continue
        if len(path) == 2 and path[1] in ("README.md", "mimo-lite", "LICENSE") and member.isfile():
            continue  # The portable archive retains its documentation and CLI launcher.
        if len(path) < 2 or path[1] != "MimoTrip.app" or any(p.endswith(".app") for p in path[2:]):
            raise SystemExit("Expected a single MimoTrip.app bundle")
        dest = stage.joinpath(*path[1:])
        if member.isdir():
            dest.mkdir(parents=True, exist_ok=True)
        else:
            dest.parent.mkdir(parents=True, exist_ok=True)
            with source.extractfile(member) as src, dest.open("xb") as dst:
                shutil.copyfileobj(src, dst)
            dest.chmod(member.mode & 0o777)

contents = stage / "MimoTrip.app" / "Contents"
with (contents / "Info.plist").open("rb") as stream:
    info = plistlib.load(stream)
if (info.get("CFBundleIdentifier") != "app.mimotrip.desktop"
        or info.get("CFBundleExecutable") != "MimoTrip"
        or not version or info.get("CFBundleShortVersionString") != version):
    raise SystemExit("MimoTrip bundle identity or version mismatch")
PY

[ -s "$app/Contents/Resources/LICENSE" ] || fail "Missing bundled license."
for tool in MimoTrip MimoTrip-ui mimo-lite xray-rust; do
    binary="$app/Contents/MacOS/$tool"
    [ -x "$binary" ] || fail "Missing executable: $tool"
    /usr/bin/lipo "$binary" -verify_arch arm64
done
/usr/bin/codesign --verify --deep --strict "$app"

# Keep the two drag-and-drop targets together. All notices live in the app.
ln -s /Applications "$stage/Applications"
/usr/bin/hdiutil create -quiet -volname "MimoTrip $version" -fs HFS+ \
    -srcfolder "$stage" -format UDZO -imagekey zlib-level=9 "$work/$image"
if [ -n "${MIMO_DMG_IDENTITY:-}" ]; then
    /usr/bin/codesign --sign "$MIMO_DMG_IDENTITY" --timestamp "$work/$image"
else
    /usr/bin/codesign --sign - --timestamp=none "$work/$image"
fi
/usr/bin/codesign --verify --strict "$work/$image"
/usr/bin/hdiutil verify -quiet "$work/$image"

mv -f "$work/$image" "$out/$image"
if [ ! "$1" -ef "$out/$archive" ]; then
    mv -f "$work/$archive" "$out/$archive"
fi
printf 'Built %s and %s for macOS arm64 (%s)\n' "$image" "$archive" "$version"
