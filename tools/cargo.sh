#!/usr/bin/env bash
# Runs cargo inside the official Rust container, to build and test without
# having Rust installed on the machine. With Rust installed, just use `cargo`.
#   tools/cargo.sh test
#   tools/cargo.sh clippy --all-targets
# Uses the host network, so tests reach the test CasparCG on 127.0.0.1.
# With CARGO_NETWORK=container:amcp-client-test it shares the network of the test
# CasparCG: needed to receive its OSC, which goes back to the AMCP client's address.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
IMAGE=${RUST_IMAGE:-docker.io/library/rust:slim}
# No SELinux relabelling of the folder (no `:Z`): it holds the media and logs the
# CasparCG container uses, and relabelling them takes them away from it.
exec podman run --rm --network "${CARGO_NETWORK:-host}" --security-opt label=disable \
  -v "$ROOT":/work -w /work \
  -v amcp-client-cargo-registry:/usr/local/cargo/registry \
  -e AMCP_TEST_HOST -e AMCP_TEST_PORT -e CARGO_TERM_COLOR \
  "$IMAGE" cargo "$@"
