#!/usr/bin/env bash
# CasparCG Server 2.5.1 de pruebas para amcp-client, en un contenedor de podman.
#   tools/casparcg-test/casparcg-test.sh start    lo levanta (AMCP en 127.0.0.1:5251)
#   tools/casparcg-test/casparcg-test.sh stop | restart | status | logs
#
# No es el CasparCG del canal ni usa su puerto: escucha en 5251 y solo en este equipo.
# Tiene dos canales 720p25 sin salidas y tres medios de prueba generados con ffmpeg.
#
# Usa la imagen localhost/otl-casparcg:2.5.1, que se construye en el proyecto
# Overtime Lite con `tools/casparcg/casparcg.sh build`. Trae CasparCG Server 2.5.1
# y el escáner de medios 1.4.0 sobre Ubuntu 24.04.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
IMAGE=${CASPARCG_TEST_IMAGE:-localhost/otl-casparcg:2.5.1}
NAME=amcp-client-test
PORT=${AMCP_TEST_PORT:-5251}
MEDIA=$ROOT/.cache/test-media
LOGS=$ROOT/.cache/casparcg-log

make_media() {
  mkdir -p "$MEDIA"
  [ -f "$MEDIA/AMCP_TEST_10S.mp4" ] || ffmpeg -v error -f lavfi -i testsrc2=size=1280x720:rate=25 \
    -f lavfi -i sine=frequency=440:sample_rate=48000 -t 10 -c:v libx264 -pix_fmt yuv420p -c:a aac "$MEDIA/AMCP_TEST_10S.mp4"
  [ -f "$MEDIA/AMCP TEST 3S.mp4" ] || ffmpeg -v error -f lavfi -i smptebars=size=1280x720:rate=25 \
    -f lavfi -i sine=frequency=880:sample_rate=48000 -t 3 -c:v libx264 -pix_fmt yuv420p -c:a aac "$MEDIA/AMCP TEST 3S.mp4"
  [ -f "$MEDIA/AMCP_TEST_STILL.png" ] || ffmpeg -v error -f lavfi -i color=c=blue:size=1280x720 -frames:v 1 "$MEDIA/AMCP_TEST_STILL.png"
}

case "${1:-}" in
  start)
    podman image exists "$IMAGE" || { echo "Falta la imagen $IMAGE. Ver el comentario al inicio de este archivo." >&2; exit 1; }
    make_media
    mkdir -p "$LOGS"
    podman rm -f "$NAME" >/dev/null 2>&1 || true
    podman run -d --name "$NAME" --security-opt label=disable \
      -p "127.0.0.1:$PORT:5250" \
      -v "$MEDIA":/casparcg/media:ro -v "$LOGS":/casparcg/log \
      -v "$HERE/casparcg.config":/casparcg/casparcg.config:ro \
      "$IMAGE" >/dev/null
    # Espera a que responda PING.
    for _ in $(seq 1 60); do
      if (printf 'PING\r\n'; sleep 0.3) | timeout 2 nc 127.0.0.1 "$PORT" 2>/dev/null | grep -q PONG; then
        echo "CasparCG de pruebas listo: AMCP 127.0.0.1:$PORT · registros en $LOGS"; exit 0
      fi
      sleep 0.5
    done
    echo "CasparCG de pruebas no respondió PING en 127.0.0.1:$PORT" >&2; exit 1 ;;
  stop)
    podman rm -f "$NAME" >/dev/null && echo "detenido" ;;
  restart)
    podman restart -t 2 "$NAME" >/dev/null && echo "reiniciado" ;;
  status)
    podman ps --filter "name=$NAME" --format '{{.Names}} {{.Status}} {{.Ports}}' ;;
  logs)
    podman logs -f "$NAME" ;;
  *)
    sed -n '2,4p' "$0"; exit 2 ;;
esac
