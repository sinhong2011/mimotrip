#!/bin/bash
# Run with bash on Apple silicon, using Go 1.27.2 and Xcode.
set -euo pipefail
cd "$(dirname "$0")"
src="$PWD"
out="${1:-$src/../../Vendor}"
mkdir -p "$out"
out="$(cd "$out" && pwd)"
work="$(mktemp -d "$out/.MimoGo.XXXXXX")"
echo "Building in $work"
export GOPATH="${MIMO_GO_PATH:-$work/gopath}" GOCACHE="${MIMO_GO_CACHE:-$work/gocache}"
export GOENV=off GOWORK=off GOTOOLCHAIN=local GOPROXY=https://proxy.golang.org
export GOFLAGS=-mod=readonly GOTELEMETRY=off
tags=with_quic,with_gvisor,with_utls,with_grpc,with_ios
[[ "$(go env GOVERSION)" = go1.27.2 ]] || { echo 'Use Go 1.27.2.' >&2; exit 1; }
go mod verify
for sdk in iphoneos iphonesimulator; do
    target=arm64-apple-ios17.0
    if [[ "$sdk" = iphonesimulator ]]; then target="$target-simulator"; fi
    export GOOS=ios GOARCH=arm64 CGO_ENABLED=1
    export SDKROOT="$(xcrun --sdk "$sdk" --show-sdk-path)"
    export CC="$(xcrun --sdk "$sdk" -f clang)"
    export CGO_CFLAGS="-target $target -isysroot $SDKROOT -fapplication-extension"
    export CGO_LDFLAGS="$CGO_CFLAGS"
    mkdir "$work/$sdk"
    go build -p 6 -trimpath -buildmode=c-archive -tags "$tags" -ldflags="-s -w" \
        -o "$work/$sdk/libMimoGo.a" .
    # Link with the extension API restriction to verify the archive and SDK slice.
    printf '#include "MimoGo.h"\nint main(void){ MimoGoStop(); return 0; }\n' >"$work/$sdk/check.m"
    "$CC" -target "$target" -isysroot "$SDKROOT" -fapplication-extension -I "$src/include" \
        "$work/$sdk/check.m" "$work/$sdk/libMimoGo.a" -o "$work/$sdk/check" \
        -framework Foundation -framework CoreFoundation -framework Network \
        -framework UIKit -framework Security -lresolv
done
python3 notices.py "$tags" >"$work/MimoGo-NOTICES.txt"
xcodebuild -create-xcframework \
    -library "$work/iphoneos/libMimoGo.a" -headers "$src/include" \
    -library "$work/iphonesimulator/libMimoGo.a" -headers "$src/include" \
    -output "$work/MimoGo.xcframework"
for artifact in MimoGo.xcframework MimoGo-NOTICES.txt; do
    if [[ -e "$out/$artifact" ]]; then mv "$out/$artifact" "$work/old-$artifact"; fi
    mv "$work/$artifact" "$out/$artifact"
done
echo "Artifacts in $out. Intermediates and previous artifacts in $work"
