# amcp-client

An async Rust client for [CasparCG Server](https://github.com/CasparCG/server).
It speaks AMCP over TCP and can also follow the state CasparCG sends over OSC.

It started as a port of SuperFly.tv's
[casparcg-connection](https://github.com/SuperFlyTV/casparcg-connection) 7.0.0
and was written to drive a playout system that runs around the clock. It is not
an official CasparCG or SuperFly.tv project.

```rust
use amcp_client::{Client, Options};
use amcp_client::command::{Loadbg, Play};
use std::time::Duration;

let client = Client::new(Options::new("127.0.0.1", 5250));
client.wait_connected(Duration::from_secs(10)).await?;

client.execute(Play::new(1, 10).clip("AMB")).await?;
client.execute(Loadbg::new(1, 10, "NEXT").auto(true)).await?;
```

```bash
cargo add amcp-client
```

It runs on [tokio](https://tokio.rs). The only other dependency is `roxmltree`,
for the XML that `INFO` returns.

## What it does

- Every AMCP command of CasparCG 2.5 is a typed struct that writes itself and
  parses its own response. `Custom` sends anything else.
- The connection reconnects on its own, matches responses to requests by `REQ`
  id, times out each command, and watches the link with `PING`.
- `MIXER` settings can be set, animated, deferred and read back.
- Batches (`BEGIN` ... `COMMIT`) return one typed response per command.
- The `osc` module receives OSC and keeps the latest state of each channel.
- A mock AMCP server, behind the `mock-server` feature, for testing your own
  code without a CasparCG.

## Errors and reconnection

A 4xx or 5xx response is an `Err(Error::Command)`, so `?` does what you expect.

Commands are never queued. If there is no connection, `execute` fails right
away with `Error::NotConnected`. A `PLAY` that goes out thirty seconds late is
worse than one that fails, so after a reconnect it is up to the caller to look
at the state and decide what to send.

## Mixer

Each setting has `new` to change it and `get` to read it. `tween` animates the
change and `defer` holds it until `MIXER COMMIT`.

```rust
use amcp_client::command::{Fill, MixerCommit, MixerFill, MixerOpacity};
use amcp_client::Tween;

// Shrink into the top right corner over 25 frames.
let corner = Fill::new(0.5, 0.0, 0.5, 0.5);
client.execute(MixerFill::new(1, 10, corner).tween(25, Tween::InOutSine)).await?;

let fill = client.execute(MixerFill::get(1, 10)).await?;

// Held back, then applied together.
client.execute(MixerOpacity::new(1, 10, 0.5).defer(true)).await?;
client.execute(MixerFill::new(1, 11, corner).defer(true)).await?;
client.execute(MixerCommit::new(1)).await?;
```

## Batches

```rust
use amcp_client::Batch;
use amcp_client::command::{CgAdd, Play};

let mut batch = Batch::new();
let play = batch.add(Play::new(1, 10).clip("AMB"));
batch.add(CgAdd::new(1, 20, "lower_third").play_on_load(true).data(r#"{"name":"Ana"}"#));

let result = client.execute_batch(batch).await?;
result.get(&play)?;
```

CasparCG answers each command of a batch separately and then reports
`COMMIT OK` or `COMMIT PARTIAL`. A command it rejects outright, such as one it
does not know, is dropped from the batch and the rest still runs.
`BatchResult` tells you which ones failed.

Servers older than 2.4 have no batches. For those the commands are sent one
after another.

## State over OSC

CasparCG sends the full state of every channel over OSC on each frame.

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

Two things that are easy to trip over:

- CasparCG sends OSC to the address the AMCP connection comes from. If there is
  NAT in between, for example CasparCG in a container with a published port,
  the packets never arrive.
- The subscription dies with the AMCP connection. Set `Options::osc_subscribe`
  and the client subscribes again after every reconnect.

## CasparCG versions

| Version | Status |
| --- | --- |
| 2.5 | Tested against 2.5.1 |
| 2.4 | Tested against 2.4.3 |
| 2.3, 2.2 | Not tested. There are no official Linux builds to test against |
| 2.1 | Not tested. The official Linux build would not start in a container |

The client reads the version on connect and adapts: the old `PLAY` syntax and
no `PING` watchdog for 2.1, no batches before 2.4. For 2.1 to 2.3 that comes
from reading the server source, and has only been run against the mock server.

The commands that later versions dropped (`CG INFO`, `LOG CATEGORY`,
`MIXER MIPMAP`, `INFO SYSTEM` and the like) are there for the servers that
still have them.

[TESTING.md](TESTING.md) lists what was run against a real server and what was
not.

## Differences from casparcg-connection

- Errors are errors, and nothing is sent late, as described above.
- One `client.execute(command)` instead of a method per command.
- Names, filters, URLs and template data are quoted and escaped.
- Batches work. The original sends `BEGIN` and `COMMIT` as ordinary commands
  and waits for responses that CasparCG never sends.
- Some commands are written the way CasparCG actually reads them: two-word
  blend modes, route options, the chroma key mask, `LOG CATEGORY`, `DEFER` and
  `SWAP ... TRANSFORMS`.
- Added from CasparCG 2.5: `OSC SUBSCRIBE`, `CALLBG`, `CLEAR ALL`,
  `MIXER INVERT`, the `OUT` and `SEEKABLE` parameters, the `FADECUT`, `CUTFADE`
  and `VFADE` transitions, and the `504` response.
- `PING` is a command you can call. It returns the round-trip time.
- OSC. The original has none.

## Examples

```bash
cargo run --example playout -- 127.0.0.1 5250 AMB
```

`playout` plays a clip, moves the mixer, sends a batch and shows a template.
`monitor` prints connection events, which is handy for watching a reconnect.
`osc_dump` prints the OSC that arrives. None of them should be pointed at a
server that is on air.

## License

MIT. `casparcg-connection` is MIT as well, and its copyright notice is kept in
`LICENSE`.
