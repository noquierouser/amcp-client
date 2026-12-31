#!/usr/bin/env bash
# Test CasparCG Server for amcp-client, in a podman container. 2.5.1 unless told otherwise.
#   tools/casparcg-test/casparcg-test.sh build    builds the image (once; downloads CasparCG)
#   tools/casparcg-test/casparcg-test.sh start    starts it (AMCP on 127.0.0.1:5251)
#   tools/casparcg-test/casparcg-test.sh stop | restart | status | logs
#
# It is not the on-air CasparCG and does not use its port: it listens on 5251, on this
# machine only. It has two 720p25 channels with no consumers, three test media files
# generated with ffmpeg and one HTML template.
#
# The image carries CasparCG Server and media scanner 1.4.0 on Ubuntu 24.04,
# downloaded from the official CasparCG releases on GitHub. See the Containerfile.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
# CASPARCG_TEST_VERSION picks the server version: 2.5.1 (default) or 2.4.3.
VERSION=${CASPARCG_TEST_VERSION:-2.5.1}
IMAGE=${CASPARCG_TEST_IMAGE:-localhost/amcp-client-casparcg:$VERSION}
case "$VERSION" in
  2.5.1) BUILD_ARGS=() ;;
  2.4.3) BUILD_ARGS=(
      --build-arg SERVER_URL=https://github.com/CasparCG/server/releases/download/v2.4.3-stable
      --build-arg SERVER_DEB=casparcg-server-2.4_2.4.3.stable-noble1_amd64.deb
      --build-arg CEF_DEB=casparcg-cef-117_117.2.5.gda4c36a+2-noble1.2_amd64.deb) ;;
  *) echo "No recipe for CasparCG $VERSION. Known: 2.5.1, 2.4.3." >&2; exit 2 ;;
esac
# Set CASPARCG_TEST_NAME and AMCP_TEST_PORT to run a second, separate server, for example
# when another project is using this one for its own tests.
NAME=${CASPARCG_TEST_NAME:-amcp-client-test}
PORT=${AMCP_TEST_PORT:-5251}
MEDIA=$ROOT/.cache/test-media
TEMPLATES=$ROOT/.cache/test-template
LOGS=$ROOT/.cache/casparcg-log-$NAME

make_media() {
  mkdir -p "$MEDIA"
  [ -f "$MEDIA/AMCP_TEST_10S.mp4" ] || ffmpeg -v error -f lavfi -i testsrc2=size=1280x720:rate=25 \
    -f lavfi -i sine=frequency=440:sample_rate=48000 -t 10 -c:v libx264 -pix_fmt yuv420p -c:a aac "$MEDIA/AMCP_TEST_10S.mp4"
  [ -f "$MEDIA/AMCP TEST 3S.mp4" ] || ffmpeg -v error -f lavfi -i smptebars=size=1280x720:rate=25 \
    -f lavfi -i sine=frequency=880:sample_rate=48000 -t 3 -c:v libx264 -pix_fmt yuv420p -c:a aac "$MEDIA/AMCP TEST 3S.mp4"
  mkdir -p "$TEMPLATES"
  cp "$HERE/amcp_test.html" "$TEMPLATES/amcp_test.html"
  [ -f "$MEDIA/AMCP_TEST_STILL.png" ] || ffmpeg -v error -f lavfi -i color=c=blue:size=1280x720 -frames:v 1 "$MEDIA/AMCP_TEST_STILL.png"
}

case "${1:-}" in
  build)
    podman build "${BUILD_ARGS[@]}" -t "$IMAGE" -f "$HERE/Containerfile" "$HERE" ;;
  start)
    podman image exists "$IMAGE" || { echo "Image $IMAGE is missing. Build it with: $0 build" >&2; exit 1; }
    make_media
    mkdir -p "$LOGS"
    podman rm -f "$NAME" >/dev/null 2>&1 || true
    podman run -d --name "$NAME" --security-opt label=disable \
      -p "127.0.0.1:$PORT:5250" \
      -v "$MEDIA":/casparcg/media:ro -v "$TEMPLATES":/casparcg/template -v "$LOGS":/casparcg/log \
      -v "$HERE/casparcg.config":/casparcg/casparcg.config:ro \
      "$IMAGE" >/dev/null
    # Wait until it answers PING.
    for _ in $(seq 1 60); do
      if (printf 'PING\r\n'; sleep 0.3) | timeout 2 nc 127.0.0.1 "$PORT" 2>/dev/null | grep -q PONG; then
        echo "Test CasparCG ready: AMCP 127.0.0.1:$PORT · logs in $LOGS"; exit 0
      fi
      sleep 0.5
    done
    echo "Test CasparCG did not answer PING on 127.0.0.1:$PORT" >&2; exit 1 ;;
  stop)
    podman rm -f "$NAME" >/dev/null && echo "stopped" ;;
  restart)
    podman restart -t 2 "$NAME" >/dev/null && echo "restarted" ;;
  status)
    podman ps --filter "name=$NAME" --format '{{.Names}} {{.Status}} {{.Ports}}' ;;
  logs)
    podman logs -f "$NAME" ;;
  *)
    sed -n '2,5p' "$0"; exit 2 ;;
esac
