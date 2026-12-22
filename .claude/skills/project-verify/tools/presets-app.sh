#!/usr/bin/env bash
# § Presets on the Mac: Settings › Chat lists presets, saving, using and removing one there reaches
# the server, and using one writes its face to this machine's file (chat-type.sh covers the transcript). Saves the page to WHEEL_SHOTS
# (`presets.png`) to be looked at.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
SHOTS="${WHEEL_SHOTS:-$SCR/shots}"
mkdir -p "$SHOTS"
use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT
launch_app
check "the app connects" wait_st '.connection == "connected"' 20

press() { app_post "/settings?action=preset&do=$1&area=chat&name=$2" >/dev/null; }
listed() { [ "$(st '[.settings.presets[] | select(.area=="chat") | .name + (if .current then "*" else "" end)] | join(",")')" = "$1" ]; }
value() { [ "$(w config get "$1")" = "$2" ]; }

app_post "/settings?action=open" >/dev/null
app_post "/settings?action=tab&tab=chat" >/dev/null
sleep 1
w config set --machine chat.font.family serif >/dev/null
press save Reading
check "a saved preset is listed as current" poll 5 listed "Reading*"
w config set --machine chat.font.family mono >/dev/null
check "another value unmarks it" poll 5 listed "Reading"
press use Reading
check "using it writes the face" poll 5 value chat.font.family serif
check "and marks it again" poll 5 listed "Reading*"
app_post "/window/snapshot?path=$SHOTS/presets.png&of=settings" >/dev/null
check "the page was drawn" test -s "$SHOTS/presets.png"
press rm Reading
check "a removed preset leaves the list" poll 5 listed ""
app_post "/settings?action=tab&tab=interface" >/dev/null
sleep 1
app_post "/window/snapshot?path=$SHOTS/interface-14.png&of=settings" >/dev/null
app_post "/window/snapshot?path=$SHOTS/window-14.png" >/dev/null
w config set --machine interface.font.size 18 >/dev/null
w config set --machine interface.font.family serif >/dev/null
sleep 1
app_post "/window/snapshot?path=$SHOTS/interface-18.png&of=settings" >/dev/null
app_post "/window/snapshot?path=$SHOTS/window-18.png" >/dev/null
check "the interface pages were drawn" test -s "$SHOTS/interface-18.png" -a -s "$SHOTS/window-18.png"
echo "shots: $SHOTS"
finish
