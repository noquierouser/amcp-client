#!/usr/bin/env bash
# Starts a virtual X display, the media scanner, and then CasparCG in the foreground.
# CasparCG is restarted if it exits, so the reconnection tests have a server to come back to.
set -u
export DISPLAY=:99 LIBGL_ALWAYS_SOFTWARE=1
# `podman restart` keeps /tmp: a stale lock from the previous run would keep Xvfb from starting.
rm -f /tmp/.X99-lock /tmp/.X11-unix/X99
Xvfb :99 -screen 0 1920x1080x24 -nolisten tcp >/casparcg/log/xvfb.log 2>&1 &

# The media scanner reads casparcg.config from its working directory and answers
# CLS and CINF for CasparCG on port 8000.
(cd /casparcg && exec casparcg-scanner >>/casparcg/log/scanner.log 2>&1) &

sleep 1
while true; do
  casparcg-server-2.5 /casparcg/casparcg.config
  echo "$(date -Is) casparcg exited with code $?" >>/casparcg/log/restarts.log
  sleep 2
done
