#!/usr/bin/env bash
# Ejecuta cargo dentro del contenedor oficial de Rust, para compilar y probar sin
# tener Rust instalado en el equipo. Con Rust instalado, basta usar `cargo` directo.
#   tools/cargo.sh test
#   tools/cargo.sh clippy --all-targets
# Usa la red del equipo, así las pruebas alcanzan el CasparCG de pruebas en 127.0.0.1.
# Con CARGO_NETWORK=container:amcp-client-test comparte la red del CasparCG de pruebas:
# hace falta para recibir su OSC, que vuelve a la dirección del cliente AMCP.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
IMAGE=${RUST_IMAGE:-docker.io/library/rust:slim}
# Sin reetiquetar la carpeta para SELinux (nada de `:Z`): dentro de ella están los
# medios y registros que usa el contenedor de CasparCG, y reetiquetarlos se los quita.
exec podman run --rm --network "${CARGO_NETWORK:-host}" --security-opt label=disable \
  -v "$ROOT":/work -w /work \
  -v overtime-cargo-registry:/usr/local/cargo/registry \
  -e AMCP_TEST_HOST -e AMCP_TEST_PORT -e CARGO_TERM_COLOR \
  "$IMAGE" cargo "$@"
