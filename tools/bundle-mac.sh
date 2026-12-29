#!/bin/sh
# Run after tools/build.sh. Pass the folder containing MimoTrip, mimo-lite and cores/.
set -eu
base=$(cd "$(dirname "$0")/.." && pwd -P)
dist=${1:-$base/dist}
cd "$dist"
test "$(uname -s)" = Darwin
test -x MimoTrip && test -x mimo-lite && test -x cores/xray && test -s cores/LICENSE || exit 1
output=MimoTrip-mac-$(uname -m)
mkdir "$output"
app="$output/MimoTrip.app"
bin="$app/Contents/MacOS"
resources="$app/Contents/Resources"
mkdir -p "$bin" "$resources"
cp "$base/assets/Info.plist" "$app/Contents/"
plutil -lint "$app/Contents/Info.plist"
iconutil -c icns "$base/assets/MimoTrip.iconset" -o "$resources/MimoTrip.icns"
cp MimoTrip MimoTrip-ui mimo-lite "$bin/"
for tool in xray sing-box mihomo xray-rust; do
    if [ -x "cores/$tool" ]; then cp "cores/$tool" "$bin/"; fi
done
for file in cores/*LICENSE cores/*.txt cores/*.rs; do
    if [ -f "$file" ]; then cp "$file" "$resources/"; fi
done
if [ -d cores/geo ]; then cp -R cores/geo "$resources/geo"; fi
if [ -x tools/mimo-inspect ]; then
    mkdir -p "$bin/tools"
    cp tools/mimo-inspect "$bin/tools/"
    cp tools/mimo-inspect-NOTICES.txt "$resources/"
    codesign --verify "$bin/tools/mimo-inspect" 2>/dev/null || codesign --force --sign - "$bin/tools/mimo-inspect"
fi
cp cores/LICENSE "$resources/Xray-LICENSE.txt"
cp THIRD-PARTY-NOTICES.txt "$resources/"
cp "$base/README.md" "$output/"
cat > "$output/mimo-lite" <<'SHELL'
#!/bin/sh
exec "$(dirname "$0")/MimoTrip.app/Contents/MacOS/mimo-lite" "$@"
SHELL
chmod +x "$output/mimo-lite"
for tool in xray sing-box mihomo xray-rust mimo-lite MimoTrip-ui; do
    [ -x "$bin/$tool" ] || continue
    codesign -v "$bin/$tool" 2>/dev/null || codesign --force --sign - "$bin/$tool"
done
codesign --force --sign - "$app"
codesign --verify --deep --strict --verbose=2 "$app"
COPYFILE_DISABLE=1 tar -czf "$output.tar.gz" "$output"
