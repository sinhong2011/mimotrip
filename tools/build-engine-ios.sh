#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
export IPHONEOS_DEPLOYMENT_TARGET=17.0
for target in aarch64-apple-ios aarch64-apple-ios-sim; do
  cargo build --locked --release -p mimo-engine --target "$target"
done
out=ios/Vendor/MimoEngine.xcframework
stage=$(mktemp -d "$PWD/target/xcframework.XXXXXX")
xcodebuild -create-xcframework \
  -library target/aarch64-apple-ios/release/libmimo_engine.a -headers engine/include \
  -library target/aarch64-apple-ios-sim/release/libmimo_engine.a -headers engine/include \
  -output "$stage/MimoEngine.xcframework"
mkdir -p ios/Vendor
if [ -d "$out" ]; then mv "$out" "$stage/previous.xcframework"; fi
mv "$stage/MimoEngine.xcframework" "$out"
echo "Created $out"
