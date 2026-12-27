#!/bin/bash
# Checks that wheel-server.sh runs one at a time per instance: a run waits while another holds the
# instance's lock. Uses a stub app and a throwaway HOME; only `rollbackable` runs, which changes nothing.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
RES="$TMP/Wheel.app/Contents/Resources"
mkdir -p "$RES"
cp "$HERE/wheel-server.sh" "$RES/"
INFO="$RES/WheelDaemon.plist"
plutil -create xml1 "$INFO"
plutil -insert Label -string "com.example.wheel-server-lock-test.$$" "$INFO"
plutil -insert Instance -string wheel-lock-test "$INFO"
plutil -insert Listen -string 127.0.0.1:1 "$INFO"
plutil -insert SourceHash -string abc "$INFO"
plutil -insert ServerName -string "Wheel Lock Test Server" "$INFO"
LOCK="$TMP/home/Library/Application Support/Wheel Lock Test/Server/.lock"
mkdir -p "$(dirname "$LOCK")"

failed=0
# The holder keeps the lock until the test releases it (or removes $TMP on exit).
/usr/bin/lockf -k "$LOCK" bash -c 'touch "$1/held"; while [ -d "$1" ] && [ ! -e "$1/release" ]; do sleep 0.05; done' _ "$TMP" &
holder=$!
while [ ! -e "$TMP/held" ] && kill -0 "$holder" 2>/dev/null; do sleep 0.05; done
HOME="$TMP/home" bash "$RES/wheel-server.sh" rollbackable >"$TMP/out" 2>&1 &
run=$!
# The run execs lockf on the held lock, or, taking no lock, ends on its own.
waiting=0
while kill -0 "$run" 2>/dev/null; do
  if [[ "$(ps -o command= -p "$run" || true)" == *"lockf -k $LOCK "* ]]; then waiting=1; break; fi
  sleep 0.05
done
if [ "$waiting" = 1 ] && [ ! -s "$TMP/out" ]; then echo "ok   a run waits for the one holding the lock"; else echo "FAIL a run did not wait for the lock"; failed=1; fi
touch "$TMP/release"
wait "$holder"
wait "$run" || true
out="$(cat "$TMP/out")"
if [[ "$out" == *"is not loaded"* ]]; then echo "ok   the run goes on once the lock is free"; else echo "FAIL the run printed '$out'"; failed=1; fi
[ "$failed" = 0 ] && echo "2 passed" || exit 1
