#!/bin/sh
# sh tools/build.sh [/path/to/xray]
# An optional Xray release (recommended 26.12.22) must have LICENSE beside it.
set -eu
CDPATH=

fail() { printf '%s\n' "$*" >&2; exit 1; }
ensure_dir() {
    [ ! -L "$1" ] || fail "Refusing to write through a linked directory: $1"
    [ -d "$1" ] || mkdir "$1"
}
check_file() {
    [ ! -L "$1" ] && { [ ! -e "$1" ] || [ -f "$1" ]; } || fail "Expected a regular file: $1"
}
check_core() {
    [ -s "$1" ] && [ -f "$1" ] || fail "Missing core or license: $1"
    check_file "$2"
    if [ -e "$2" ]; then
        cmp -s "$1" "$2" || fail "Existing core or license differs. Move it aside first: $2"
    fi
}
copy_core() {
    # Never overwrite an existing file. Both BSD and GNU cp support -n.
    if [ ! -e "$2" ]; then cp -n "$1" "$2"; fi
    cmp -s "$1" "$2" || fail "Could not safely copy: $2"
}

[ "$#" -le 1 ] || fail "Usage: sh tools/build.sh [/path/to/xray]"
root=$(cd "$(dirname "$0")/.." && pwd -P)
desktop="$root/desktop"
dist="$root/dist"
target="$root/target"
stage="$target/mimo-blood"
[ -f "$root/Cargo.lock" ] && [ -f "$desktop/package.blood" ] && [ -f "$desktop/package.lock" ] ||
    fail 'Missing project manifest or lockfile.'
case "$(uname -s)" in
    Darwin) export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-15.0}" ;;
    Linux) ;;
    *) fail 'Use tools/build.ps1 on Windows.' ;;
esac

if ! command -v cargo >/dev/null 2>&1; then PATH="$HOME/.cargo/bin:$PATH"; fi
command -v cargo >/dev/null 2>&1 || fail 'Install Rust 1.93+ and Cargo.'
if [ -z "${RUSTUP_TOOLCHAIN:-}" ] && command -v rustup >/dev/null 2>&1 &&
   rustup toolchain list | grep -q '^1\.93\.0-'; then
    export RUSTUP_TOOLCHAIN=1.93.0
fi
blood=${BLOOD_EXE:-}
if [ -z "$blood" ] && [ -x "$root/.tools/0.0.30/blood" ]; then
    blood="$root/.tools/0.0.30/blood"
    export BLOOD_TOOLCHAIN=local
fi
blood=${blood:-blood}
case "$blood" in
    /*) ;;
    */*) blood="$PWD/$blood" ;;
    *) blood=$(command -v "$blood") || fail 'Set BLOOD_EXE to the Blood 0.0.30 executable.' ;;
esac
version=$("$blood" --version)
case "$version" in
    'blood 0.0.30'|'blood 0.0.30 '*) ;;
    *) fail 'Blood 0.0.30 is required.' ;;
esac

core=${1:-}
case "$core" in
    ''|/*) ;;
    *) core="$PWD/$core" ;;
esac
cd "$root"
host=$(cargo -Vv | sed -n 's/^host: //p')
case "$host" in
    ''|*[!A-Za-z0-9_-]*) fail 'Could not identify the native Cargo target.' ;;
esac
release="$target/$host/release"
for dir in "$desktop" "$desktop/lib" "$dist" "$target" "$target/$host" "$release" "$stage"; do
    ensure_dir "$dir"
done
for file in "$desktop/lib/libmimo.a" "$dist/MimoTrip" "$dist/mimo-lite" "$stage/MimoTrip"; do
    check_file "$file"
done
if [ -n "$core" ]; then
    [ -x "$core" ] || fail 'The supplied Xray binary must be executable.'
    license="$(dirname "$core")/LICENSE"
    ensure_dir "$dist/cores"
    check_core "$core" "$dist/cores/xray"
    check_core "$license" "$dist/cores/LICENSE"
fi

set -- --lib --bin mimo-lite
if [ "$(uname -s)" = Darwin ]; then set -- "$@" --bin mimo-tray; fi
cargo build --locked --release --target "$host" --target-dir "$target" "$@"
install -m 644 "$release/libmimo.a" "$desktop/lib/libmimo.a"
if [ "$(uname -s)" = Darwin ]; then
    check_file "$dist/MimoTrip-ui"
    if [ "${MIMO_STOCK_METAL:-0}" = 1 ]; then
        (cd "$desktop" && "$blood" build --release -o "$stage/MimoTrip")
    else
        python3 -B "$root/tools/mac-render/prepare.py" --compiler "$blood" --exe "$stage/MimoTrip"
    fi
    install -m 755 "$stage/MimoTrip" "$dist/MimoTrip-ui"
    install -m 755 "$release/mimo-tray" "$dist/MimoTrip"
else
    (cd "$desktop" && "$blood" build --release -o "$stage/MimoTrip")
    install -m 755 "$stage/MimoTrip" "$dist/MimoTrip"
fi
install -m 755 "$release/mimo-lite" "$dist/mimo-lite"
if [ -n "$core" ]; then
    copy_core "$license" "$dist/cores/LICENSE"
    copy_core "$core" "$dist/cores/xray"
fi
printf 'Built MimoTrip and mimo-lite in %s\n' "$dist"
