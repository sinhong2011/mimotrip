#!/bin/sh
# CI only. Use matching headers and ABI for the bundled wgpu-native.
set -eu
dest=$(mktemp -d)
trap 'rm -rf "$dest"' EXIT
curl -fsSL --retry 3 --proto '=https' --proto-redir '=https' \
  https://github.com/gfx-rs/wgpu-native/releases/download/v29.0.1.1/wgpu-linux-x86_64-release.zip -o "$dest/wgpu.zip"
echo "95a4d90c071005a98d03eab348beaa6b07e16eb00d1dcdb9f8348f75eb97ec5a  $dest/wgpu.zip" | sha256sum -c -
unzip -q "$dest/wgpu.zip" -d "$dest"
# Blood checks compiler header paths. Only the disposable GitHub runner's
# system include directory is used. Never install anything on developer hosts.
[ "${GITHUB_ACTIONS:-}" = true ] && [ "${RUNNER_ENVIRONMENT:-}" = github-hosted ] || exit 1
sudo install -d /usr/local/include/webgpu
sudo install -m 644 "$dest/include/webgpu/"*.h /usr/local/include/webgpu/
# Blood embeds its WGSL shaders with C23 #embed (requires Clang 19+).
printf '#embed "shaders.wgsl.inc"\n' > "$dest/check.c"
printf 'test' > "$dest/shaders.wgsl.inc"
clang-19 -E "$dest/check.c" >/dev/null
cat > "$dest/cc" <<'SCRIPT'
#!/bin/sh
exec clang-19 -DUI_LINUX_HAS_WGPU=1 -L"$WGPU_LIB" '-Wl,-rpath,$ORIGIN/lib' "$@"
SCRIPT
chmod +x "$dest/cc"
export BLOOD_CC="$dest/cc" WGPU_LIB="$dest/lib"
sh tools/build.sh
readelf -d dist/MimoTrip | grep -F '$ORIGIN/lib'
readelf -d dist/MimoTrip | grep -F 'libwgpu_native.so'
