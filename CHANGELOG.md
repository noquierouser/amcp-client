# Changelog

## 0.1.0 (not published)

First version. A Rust reimplementation of `casparcg-connection` 7.0.0.

- Connection with reconnection, `REQ`/`RES` matching, a timeout per command
  and a `PING` watchdog.
- Every AMCP command of CasparCG 2.5 as a typed command, and the ones only
  older versions have.
- Batches with `BEGIN` and `COMMIT`, answered command by command.
- Every `MIXER` setting can be set, animated, deferred and read back.
- The state CasparCG publishes over OSC: packet reader, UDP receiver and the
  latest snapshot of each channel.
- A simulated AMCP server behind the `mock-server` feature, to test programs
  that use the library.
- Tested against real CasparCG Servers 2.5.1 and 2.4.3. The README says what
  was not tested.
