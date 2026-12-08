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
/usr/bin/lockf -k "$LOCK" sleep 2 &
holder=$!
sleep 0.3
start=$(perl -MTime::HiRes=time -e 'printf "%.0f", time*1000')
out="$(HOME="$TMP/home" bash "$RES/wheel-server.sh" rollbackable 2>&1 || true)"
waited=$(( $(perl -MTime::HiRes=time -e 'printf "%.0f", time*1000') - start ))
wait "$holder"
if [ "$waited" -ge 1500 ]; then echo "ok   a run waits for the one holding the lock (${waited} ms)"; else echo "FAIL a run did not wait for the lock (${waited} ms)"; failed=1; fi
if [[ "$out" == *"is not loaded"* ]]; then echo "ok   the run goes on once the lock is free"; else echo "FAIL the run printed '$out'"; failed=1; fi
[ "$failed" = 0 ] && echo "2 passed" || exit 1
