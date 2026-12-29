#!/bin/sh
set -eu
[ "$#" = 3 ] || { echo 'Usage: sh lab/engines/run.sh XRAY SING_BOX MIHOMO' >&2; exit 2; }
for file in "$@"; do
    [ -x "$file" ] && [ -f "$file" ] || { echo 'Expected three executables' >&2; exit 2; }
done
lab=$(cd "$(dirname "$0")/.." && pwd -P)
# Ubuntu with merged /usr. Only expose the runtime, two scripts and three
# caller-provided binaries. Copy to the same tmpfs to normalize mount latency.
exec bwrap --unshare-net --unshare-pid --die-with-parent --clearenv \
    --setenv HOME /tmp --setenv PATH /usr/bin --chdir /tmp \
    --ro-bind /usr /usr --symlink usr/lib /lib --symlink usr/lib64 /lib64 \
    --dev /dev --proc /proc --tmpfs /tmp \
    --ro-bind "$lab/engines/verify.py" /lab/engines/verify.py \
    --ro-bind "$lab/singbox/probe.py" /lab/singbox/probe.py \
    --ro-bind "$(realpath "$1")" /bin-src/xray \
    --ro-bind "$(realpath "$2")" /bin-src/sing-box \
    --ro-bind "$(realpath "$3")" /bin-src/mihomo \
    -- /usr/bin/sh -ec '
        cp /bin-src/xray /bin-src/sing-box /bin-src/mihomo /tmp/
        exec /usr/bin/python3 -IB /lab/engines/verify.py /tmp/xray /tmp/sing-box /tmp/mihomo
    '
