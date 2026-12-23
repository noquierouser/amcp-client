# Overtime

A playout system for community television built on CasparCG Server. This
repository holds the code. The project documentation (direction, product,
architecture, decisions and log) lives in the `Proyecto Overtime` Obsidian
vault, in Spanish.

## What is here today

| Folder | What it is | Status |
| --- | --- | --- |
| `crates/amcp-client` | Rust library to talk to CasparCG over AMCP. A reimplementation of `casparcg-connection`. Nothing in it is specific to Overtime | Stages 1 to 3 of seven, see its README |
| `tools/cargo.sh` | Runs `cargo` inside a container, so Rust does not have to be installed | |
| `tools/casparcg-test` | Starts a test CasparCG 2.5.1 in a container | |

The Overtime orchestrator does not exist yet. It will be another package inside `crates/`.

## Building and testing

With Rust installed, use `cargo` directly. Without Rust, `tools/cargo.sh` does
the same inside the official Rust container with podman:

```bash
tools/cargo.sh test
```

That runs the tests that need no server: the protocol, the commands, the OSC
reader and state, and the client against a simulated AMCP server.

The tests against a real CasparCG are requested separately:

```bash
tools/casparcg-test/casparcg-test.sh start
```

```bash
AMCP_TEST_HOST=127.0.0.1 AMCP_TEST_PORT=5251 tools/cargo.sh test --test real_casparcg -- --ignored
```

The OSC state tests have to run inside the network of the CasparCG container,
because CasparCG sends OSC to the address it sees the AMCP connection coming
from. In there the AMCP port is 5250:

```bash
CARGO_NETWORK=container:amcp-client-test AMCP_TEST_HOST=127.0.0.1 AMCP_TEST_PORT=5250 tools/cargo.sh test --test real_osc -- --ignored
```

```bash
tools/casparcg-test/casparcg-test.sh stop
```

Those tests play, stop and clear channels 1 and 2 of the server they point at.
They must never point at the CasparCG that is on air.

## Conventions

- Everything in the code is in English: identifiers, comments, documentation,
  messages, test names and commit messages. The project is meant for open
  collaboration.
- `cargo fmt` and `cargo clippy --all-targets --all-features -- -D warnings` pass clean.
- Anything that can fail on air is tested before it is taken as done. What was
  not tested against a real CasparCG is declared as untested.
