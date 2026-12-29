#!/bin/sh
# Use a local Linux Docker engine. Never use host networking or a host mount.
set -eu
cd "$(dirname "$0")"
test -c /dev/net/tun || { echo "No TUN device" >&2; exit 1; }
test "$(uname -m)" = aarch64 || { echo "Requires Linux ARM64" >&2; exit 1; }
case "${DOCKER_HOST:-$(docker context inspect --format '{{.Endpoints.docker.Host}}')}" in
    unix://*) ;;
    *) echo "Use a local Docker context" >&2; exit 1 ;;
esac
id=$(cat /proc/sys/kernel/random/uuid)
tag="mimotrip-tun-$id"
host=$(readlink /proc/self/ns/net)
cleanup() {
    docker image rm "$tag" >/dev/null || :
    test -z "$(docker ps -aq --filter label=mimo-tun-id="$id")" && echo 'no remaining test container'
}
trap cleanup EXIT
tar -cf - Dockerfile probe.py plans.json | docker build --network=none -q -t "$tag" -
status=0
for core in sing-box mihomo; do
    docker run --rm --init --network none --read-only \
      --tmpfs /tmp:rw,noexec,nosuid,nodev,size=32m --pids-limit 128 --memory 300m \
      --cap-drop ALL --cap-add NET_ADMIN --device=/dev/net/tun:/dev/net/tun:rw \
      --security-opt no-new-privileges --label "mimo-tun-id=$id" \
      -e "HOST_NETNS=$host" -e "CORE=$core" -e HOME=/tmp "$tag" || status=1
done
exit "$status"
