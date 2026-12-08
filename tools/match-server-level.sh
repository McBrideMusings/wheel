#!/bin/bash
# Bring the running wheeld to the compatibility level of the installed app at APP, which refuses a
# wheeld at another level (ADR-0050). A wheeld at the app's level is left running (ADR-0020); one at
# another level is moved to the app's bundled version, re-executing in place so every terminal keeps
# running (ADR-0063). Run by tools/install-app.sh after the swap.
#   match-server-level.sh /Applications/Wheel.app
set -euo pipefail

APP="${1:?usage: match-server-level.sh <installed app>}"
say() { echo "$(date -u +%Y-%m-%dT%H:%M:%SZ) $*"; }
field() { plutil -extract "$1" raw -o - "$APP/Contents/Resources/WheelDaemon.plist"; }
LISTEN="$(field Listen)"
bundled="$(field Compat)"

running=""
if status="$("$APP/Contents/Helpers/wheel" --url "ws://$LISTEN/ws" \
  --token-file "$HOME/Library/Application Support/$(field Instance)/token" status --json 2>/dev/null)"; then
  # A wheeld from before levels sends no compat: it is at level 0.
  running="$(plutil -extract compat raw -o - - <<<"$status" 2>/dev/null || echo 0)"
fi

if [ -z "$running" ]; then
  say "no wheeld answers on $LISTEN; the app starts its own at level $bundled"
elif [ "$running" = "$bundled" ]; then
  say "the running wheeld is at level $running, the app's; left running"
else
  say "the running wheeld is at level $running and the app needs $bundled; restarting it on the bundled version"
  "$APP/Contents/Resources/wheel-server.sh" restart
fi
