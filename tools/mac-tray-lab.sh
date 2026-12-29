#!/bin/sh
# Compile only the observer host. Use the exact shipping UI from tools/build.sh.
set -eu
cd "$(dirname "$0")/.."
test "$(uname -sm)" = 'Darwin arm64'
host=aarch64-apple-darwin
export MACOSX_DEPLOYMENT_TARGET=${MACOSX_DEPLOYMENT_TARGET:-15.0}
test -x dist/MimoTrip-ui
mkdir -p target/observed
cargo rustc --target "$host" --target-dir target --release --offline --locked --lib -- --cfg mimo_tray_lab
rustc --edition 2024 -O -Cstrip=symbols -L dependency=target/release/deps \
    -L dependency="target/$host/release/deps" --extern "mimo=target/$host/release/libmimo.rlib" \
    src/bin/mimo-tray.rs -o target/observed/MimoTrip
cp dist/MimoTrip-ui target/observed/
python3 -B tools/tray-memory-mac.py --dist target/observed --cores dist/cores "$@"
