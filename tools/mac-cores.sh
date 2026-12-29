#!/bin/sh
# Optional Apple Silicon builds for local tests. Existing release cores stay
# untouched. Usage: sh tools/mac-cores.sh target/compact-cores
# To return to the official builds, unset MIMOTRIP_SING_BOX and MIMOTRIP_MIHOMO.
# tools/fetch-desktop-engines.py darwin-arm64 supplies those binaries.
set -eu
CDPATH=
fail() { printf '%s\n' "$*" >&2; exit 1; }
[ "$#" -eq 1 ] || fail 'Expected a new output directory'
[ "$(uname -sm)" = 'Darwin arm64' ] || fail 'Run on Apple Silicon macOS'
case "$1" in
    /*) out=$1 ;;
    *) out=$PWD/$1 ;;
esac
[ ! -e "$out" ] && [ ! -L "$out" ] || fail 'Output already exists'
mkdir -p "$(dirname "$out")"
stage=$(mktemp -d "$(dirname "$out")/.mimo-cores.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
trap 'exit 1' HUP INT TERM
stage=$(cd "$stage" && pwd -P)
cd "$stage"

# Pin MimoTrip's upstream versions and use the unchanged module sources.
# Do not alter OS resolver, CPU limits, GC settings, or TCP/UDP buffer sizes.
export GOWORK=off GOFLAGS='' GOOS=darwin GOARCH=arm64 GOARM64=v8.0
export GOTOOLCHAIN=go1.27.2 MACOSX_DEPLOYMENT_TARGET=15.0
export CC=clang CXX=clang++
# Record the deployment target in the CGO build cache key as well.
export CGO_CFLAGS="-O2 -mmacosx-version-min=$MACOSX_DEPLOYMENT_TARGET"
export CGO_CXXFLAGS="$CGO_CFLAGS" CGO_LDFLAGS="$CGO_CFLAGS"
unset CGO_CPPFLAGS
[ "$(go env GOVERSION)" = "$GOTOOLCHAIN" ] || fail 'Go 1.27.2 required'
sing_tags=with_gvisor,with_quic,with_utls,with_clash_api,http2legacy,badlinkname,tfogo_checklinkname0
meta_tags=with_gvisor,no_tailscale,no_naive,no_fake_tcp,no_easytier,no_zerotier
mkdir payload
notice="$stage/payload/engine-sources.txt"
cat > "$notice" <<EOF
MimoTrip optional local darwin/arm64 builds. These differ from official releases.
Sources are unmodified. Built with tools/mac-cores.sh and $GOTOOLCHAIN
$(xcrun clang --version | head -n1), SDK $(xcrun --show-sdk-version).
Keep the GPL licenses and corresponding sources with redistributions.

sing-box 1.14.12-mimo (GPL-3.0-or-later)
https://github.com/SagerNet/sing-box/tree/68c269c0f816ab3740a29f8531ba544e56694506
CGO_ENABLED=1, tags $sing_tags
Excludes optional DHCP, WireGuard, ACME, Tailscale, Cloudflared, Naive,
USB/IP, OpenVPN and OpenConnect modules.

mihomo v1.19.36-mimo (GPL-3.0, see mihomo-LICENSE)
https://github.com/MetaCubeX/mihomo/tree/d3dadabf36a8bc9b957f3b023e2b41d47cc17cd0
CGO_ENABLED=0, tags $meta_tags
Excludes Tailscale, Naive, FakeTCP, EasyTier and ZeroTier.

These experimental builds are not on the desktop TUN executable hash allowlist.
Use the bundled official cores for TUN. Both builds include gVisor support,
VLESS/Reality, VMess, Trojan, Shadowsocks, Hysteria2, mixed inbounds and DNS.
Advanced geo rules still use mihomo or Xray. MimoTrip metrics still use Xray.
EOF

build_core() (
    name=$1 module=$2 checksum=$3 tags=$4 package=$5 flags=$6
    go mod download -json "$module" > "$stage/$name.json" || fail "Cannot fetch $module"
    src=$(python3 - "$stage/$name.json" "$module" "$checksum" <<'PY'
import json, sys
with open(sys.argv[1]) as stream:
    data = json.load(stream)
if data["Path"] + "@" + data["Version"] != sys.argv[2] or data["Sum"] != sys.argv[3]:
    raise SystemExit("Unexpected Go module or checksum")
print(data["Dir"])
PY
    )
    cd "$src"
    go build -mod=readonly -trimpath -buildvcs=false -tags "$tags" \
        -ldflags "-s -w -buildid= $flags" -o "$stage/payload/$name" "$package"
    go mod verify
    cp LICENSE "$stage/payload/$name-LICENSE"
    cd "$stage/payload"
    codesign --verify "$name"
    printf '\n%s %s\n' "$module" "$checksum" >> "$notice"
    shasum -a 256 "$name" "$name-LICENSE" >> "$notice"
    go version -m "./$name" > "$stage/$name.modules"
    awk '$1=="dep" || $1=="=>" {print}' "$stage/$name.modules" > "$name-modules.txt"
)
CGO_ENABLED=1 build_core sing-box github.com/sagernet/sing-box@v1.14.12 \
    'h1:w0HdF9007DAy8ZQ1p4bpCtAWnkUuSJ+e/QfLMgpdWsQ=' "$sing_tags" ./cmd/sing-box \
    '-X github.com/sagernet/sing-box/constant.Version=1.14.12-mimo -checklinkname=0'
CGO_ENABLED=0 build_core mihomo github.com/metacubex/mihomo@v1.19.36 \
    'h1:5HTrhw5wjyQJP2QHD/e2lM1KfPJjlOnXpr3sbbjLDxU=' "$meta_tags" . \
    '-X github.com/metacubex/mihomo/constant.Version=v1.19.36-mimo -X github.com/metacubex/mihomo/constant.BuildTime=local'

./payload/sing-box version
./payload/mihomo -v
mkdir "$out"
mv payload/* "$out/"
printf 'Optional cores built in %s\n' "$out"
