# Testing

```bash
cargo test
```

This runs everything that needs no server: the response decoder, the text of
each command, the response parsers, the OSC reader, and the client against the
mock server.

## Against a real CasparCG

These tests are `#[ignore]`d and have to be asked for. They play and clear
channels 1 and 2, change the video format and restart the server, so never
point them at one that is on air. They also need the server to themselves.

`tools/casparcg-test/casparcg-test.sh` runs a throwaway CasparCG in a podman
container: two 720p25 channels without consumers, plus the media scanner. The
image is built from the official releases.

```bash
tools/casparcg-test/casparcg-test.sh build
```

```bash
tools/casparcg-test/casparcg-test.sh start
```

```bash
AMCP_TEST_HOST=127.0.0.1 AMCP_TEST_PORT=5251 cargo test --test real_casparcg --test real_commands -- --ignored
```

The OSC tests must run inside the container's network, because CasparCG sends
OSC back to the address of the AMCP client. `tools/cargo.sh` runs cargo in a
container for that:

```bash
CARGO_NETWORK=container:amcp-client-test AMCP_TEST_HOST=127.0.0.1 AMCP_TEST_PORT=5250 tools/cargo.sh test --test real_osc -- --ignored
```

```bash
tools/casparcg-test/casparcg-test.sh stop
```

For 2.4.3, set `CASPARCG_TEST_VERSION=2.4.3` when calling the script and
`AMCP_TEST_VERSION=2.4.` when running the tests. `CASPARCG_TEST_NAME` and
`AMCP_TEST_PORT` start a second server next to the first. Running two at once
makes the frame-counting OSC tests fail on a machine without a GPU.

## What has been run against a real server

Against 2.5.1 and 2.4.3, with media scanner 1.4.0:

- Playback: `PLAY`, `LOADBG`, `LOAD`, `PAUSE`, `RESUME`, `STOP`, `CLEAR`,
  `CALL`, `INFO`, `CINF`, `CLS`, their error responses, 60 commands at once,
  and reconnecting after a server restart.
- Mixer: every setting written and read back, all blend modes, a tween caught
  half way, deferred changes with `MIXER COMMIT`, `GRID` and `CLEAR`.
- Batches: all accepted, some failing, and the case where CasparCG sends no
  `COMMIT` response.
- Templates: `CG ADD` with quotes and backslashes in the data, `UPDATE`,
  `NEXT`, `PLAY`, `INVOKE`, `STOP`, `REMOVE` and `CLEAR`, with an HTML template.
- An HTML page with a space in its URL, and routes from a layer and from a
  channel.
- `DATA`, `THUMBNAIL`, `TLS`, `INFO CONFIG`, `INFO PATHS`, `GL`, `LOG LEVEL`,
  `SET MODE`, `LOCK` between two connections, `SWAP`, `ADD` and `REMOVE` of a
  file consumer, `PRINT`, `CALLBG`, `CLEAR ALL`, `BYE`, `KILL` and `RESTART`.
- OSC: packets on every frame, following play, pause, stop, a `LOADBG AUTO`
  takeover, a transition and `CLEAR`; agreement with `INFO`; a channel with
  twelve layers split over several packets; `OSC UNSUBSCRIBE`; and
  resubscribing after a reconnect.

## What has not

- CasparCG 2.1, 2.2 and 2.3.
- `DECKLINK` with a card. The test server has none, so the command is only
  known to be understood.
- `FLS`. Media scanner 1.4.0 answers `501`.
- What `PRINT`, `DIAG` and `CHANNEL_GRID` produce. They are accepted, but the
  test server has no screen.
- Flash templates, and the return value of `CG INVOKE`. HTML templates answer
  an empty line.
- The `STING` transition, beyond the text that is sent.
- `504 QUEUE OVERFLOW`, outside the mock server.
- OSC with consumers configured, with producers other than files and stills,
  or through a `predefined-client`.
