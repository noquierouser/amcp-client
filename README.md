# amcp-client

Asynchronous AMCP client for [CasparCG Server](https://github.com/CasparCG/server), in Rust.

It is a reimplementation of
[`casparcg-connection`](https://github.com/SuperFlyTV/casparcg-connection) 7.0.0
by SuperFly.tv. It is not an official library of CasparCG or SuperFly.tv.

```rust
use amcp_client::{Client, Options};
use amcp_client::command::{Loadbg, Play};
use std::time::Duration;

let client = Client::new(Options::new("127.0.0.1", 5250));
client.wait_connected(Duration::from_secs(10)).await?;

client.execute(Play::new(1, 10).clip("AMB")).await?;
client.execute(Loadbg::new(1, 10, "NEXT").auto(true)).await?;
```

## Status

It is being built in stages, for CasparCG 2.5 first and then back towards older versions.

| Stage | Contents | Status |
| --- | --- | --- |
| 1. Base | Connection, reconnection, response reading, `REQ`/`RES` matching, timeouts, `PING` watchdog, simulated server | Done |
| 2. Core commands | `PLAY`, `LOADBG`, `LOAD`, `PAUSE`, `RESUME`, `STOP`, `CLEAR`, `CALL`, `INFO` (list, channel and layer), `CINF`, `CLS`, `VERSION`, `PING`, `OSC SUBSCRIBE` and `OSC UNSUBSCRIBE`, custom command | Done |
| 3. State over OSC | OSC packet reader, UDP receiver and the latest snapshot of each channel (`osc` module) | Done |
| 4. Volume and opacity `MIXER`, `CG`, `[HTML]`, `route://`, `DECKLINK`, batches, `ADD` and `REMOVE` | | Pending |
| 5. The rest of the commands | | Pending |
| 6. Versions before 2.5 | | Pending |
| 7. Publishing | | Pending |

### What is tested, and against what

- **Without a server:** the response decoder, the text of each command, the
  parsing of each response, the OSC reader and the OSC state. Includes the
  cases from the original's tests that belong to these stages.
- **Against the simulated server:** matching of out-of-order responses,
  timeouts, fragmented responses, dropped connections, reconnection, going down
  for lack of `PONG`, switching servers and version detection.
- **Against a real CasparCG Server 2.5.1** (with media scanner 1.4.0, in a
  container, two 720p25 channels with no consumers): every stage 2 command,
  their errors, 60 simultaneous commands and reconnection when the server
  restarts. For the OSC state: that it arrives on every frame after
  `OSC SUBSCRIBE`, that it follows playback, pause, stop, the `LOADBG AUTO`
  takeover, a transition and `CLEAR`, that it agrees with `INFO`, that a channel
  with twelve layers arrives split across several packets without losing
  anything, that sending stops with `OSC UNSUBSCRIBE` or when the AMCP
  connection closes, and that with `osc_subscribe` set it comes back by itself
  after reconnecting.

Not tested against a real server:

- Any CasparCG version other than 2.5.1. The 2.1 form of `PLAY`, `LOADBG` and
  `LOAD` is ported from the original, with no 2.1 server to test it on.
- The `STING` transition: only the text that is sent is tested.
- The `504` queue-overflow code: only with the simulated server.
- OSC with consumers configured (the test server has none, so the audio and
  consumer paths were never seen), or with producers other than video files
  and stills.
- OSC through a `predefined-client` in the server configuration.

## State over OSC

CasparCG publishes the full state of each channel over OSC on every frame. The
`osc` module receives it and keeps the latest snapshot:

```rust
use amcp_client::command::OscSubscribe;
use amcp_client::osc::{OscReceiver, OscState};

let mut receiver = OscReceiver::bind("0.0.0.0:0").await?;
client.execute(OscSubscribe::new(receiver.port()?)).await?;

let mut state = OscState::new();
loop {
    let received = receiver.recv().await?;
    state.apply(&received.packet);
    if let Some(channel) = state.channel(1) {
        let foreground = channel.layer(10).foreground();
        println!("{:?}: {:?} s left", foreground.file_name(), foreground.remaining());
    }
}
```

Things worth knowing:

- CasparCG sends OSC to the address it sees the AMCP connection coming from.
  If there is address translation in between (for example, CasparCG in a
  container with a published port), OSC does not arrive.
- The subscription lasts as long as the AMCP connection, and CasparCG does not
  restore it after a reconnection. Set `Options::osc_subscribe` to the port and
  the client sends `OSC SUBSCRIBE` every time the connection becomes ready, so
  the state keeps flowing by itself. It is off by default.
- What disappears (a cleared layer) is removed from the state one frame later,
  because the state of a channel can come split across several packets.
- The OSC reader is the library's own, written from the public OSC 1.0
  specification, with no new dependencies. `casparcg-connection` has no OSC.

The `osc_dump` example prints what arrives: `cargo run --example osc_dump -- 127.0.0.1 5250`.

## Differences from casparcg-connection

Deliberate, for a program that is on air around the clock:

- **A CasparCG error is an error.** A 4xx or 5xx response arrives as
  `Error::Command`, not as a response that has to be inspected.
- **It never sends a command late.** With no connection, the command fails
  immediately with `Error::NotConnected`. The original hands the command to the
  socket: if the socket is in the middle of connecting, the command is held and
  goes out once it connects, and a late `PLAY` could go to air at the wrong
  time. The caller is expected to compare and correct the state after
  reconnecting.
- **Exact timeout per command.** The original checks every so often and can
  take up to twice as long.
- **It escapes quotes and backslashes** in clip names and filters. The original
  sends the text as it is.
- **`PING` is a public command** and measures the response time. CasparCG
  echoes whatever is sent after `PING`, which makes each response recognisable.
- **It reads more real responses:** statuses that do not end in `OK`, `ERROR`
  or `FAILED` (`504 QUEUE OVERFLOW`, `403 OSC SUBSCRIBE BAD PORT`), channel
  formats like `PAL` and two-digit channels in `INFO`, and a channel `INFO`
  with no `<mixer>`.
- **One generic command call** instead of a method per command:
  `client.execute(Play::new(1, 10))`.

Additions CasparCG 2.5 has and the original lacks: `OSC SUBSCRIBE` and
`OSC UNSUBSCRIBE`, the `OUT` and `SEEKABLE` parameters, the `FADECUT`,
`CUTFADE` and `VFADE` transitions, the `UP` and `DOWN` directions, and the
`504` code.

## Building and testing

```bash
cargo test
```

That runs the tests that need no server: the protocol, the commands, the OSC
reader and state, and the client against a simulated AMCP server. Without Rust
installed, `tools/cargo.sh` runs `cargo` inside the official Rust container
with podman.

The tests against a real CasparCG are requested separately. `tools/casparcg-test`
starts a test CasparCG 2.5.1 in a podman container, listening on port 5251.
Build its image once with `tools/casparcg-test/casparcg-test.sh build`; it downloads
CasparCG Server and the media scanner from their official releases:

```bash
tools/casparcg-test/casparcg-test.sh start
```

```bash
AMCP_TEST_HOST=127.0.0.1 AMCP_TEST_PORT=5251 cargo test --test real_casparcg -- --ignored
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
They must never point at a CasparCG that is on air.

They also need the server to themselves: anything else driving it at the same
time makes them fail. To run a second, separate test server, set
`CASPARCG_TEST_NAME` and `AMCP_TEST_PORT` when calling `casparcg-test.sh`.

## Conventions

- Everything is in English: identifiers, comments, documentation, messages,
  test names and commit messages.
- `cargo fmt` and `cargo clippy --all-targets --all-features -- -D warnings` pass clean.
- What was not tested against a real CasparCG is declared as untested.

## License

MIT. It includes the copyright notice of `casparcg-connection`, of which it is
a derivative work. See `LICENSE`.
