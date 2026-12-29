#!/bin/sh
# Compile only the observer host. Use the exact shipping UI from tools/build.sh.
set -eu
cd "$(dirname "$0")/.."
test "$(uname -sm)" = 'Darwin arm64'
host=aarch64-apple-darwin
export MACOSX_DEPLOYMENT_TARGET=${MACOSX_DEPLOYMENT_TARGET:-15.0}
test -x dist/MimoTrip-ui
mkdir -p target/observed
# Read the paths of this invocation's compiler artifacts. Cargo versions
# with per-crate build directories no longer have a shared release/deps.
cargo rustc --target "$host" --target-dir target --release --offline --locked --lib --message-format=json-render-diagnostics -- --cfg mimo_tray_lab > target/observed/artifacts.jsonl
python3 -B - <<'PY'
import json
from pathlib import Path
root = Path("target/observed")
paths = set()
with (root / "artifacts.jsonl").open() as events:
    for line in events:
        event = json.loads(line)
        if event.get("reason") == "compiler-artifact":
            for name in event["filenames"]:
                if name.endswith((".rlib", ".dylib")):
                    paths.add(Path(name).parent)
if not paths:
    raise SystemExit("Missing Rust dependencies for the observer host")
with (root / "dependency-paths.txt").open("w") as flags:
    for path in sorted(paths):
        print("-Ldependency=" + str(path), file=flags)
PY
rustc --edition 2024 -O -Cstrip=symbols @target/observed/dependency-paths.txt \
    --extern "mimo=target/$host/release/libmimo.rlib" src/bin/mimo-tray.rs -o target/observed/MimoTrip
cp dist/MimoTrip-ui target/observed/
python3 -B tools/tray-memory-mac.py --dist target/observed --cores dist/cores "$@"
