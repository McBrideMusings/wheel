#!/usr/bin/env bash
# § iPhone reply layout tags: the sample reply of project-design's shots (`tags-reply.md`) a section at a
# time, and a card whose reply was cut off. Saved in `$WHEEL_SHOTS` as
# `ios-reply-<cards|grid|table|cut>.png` (the app is dark whatever the phone is) to be looked at beside the Mac's `chat:tags` shots.
#
# Needs WHEEL_IOS_APP: the built Wheel.app for the simulator (WheelPhone scheme), and a pool simulator.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
SIM=~/.local/share/kennel/vault/skills/swarm/tool/sim
BUNDLE=com.piercemakes.wheel.phone
UDID=""
ios_cleanup() {
  [ -n "$UDID" ] && "$SIM" release >/dev/null 2>&1
  cleanup
}
trap ios_cleanup EXIT

[ -d "${WHEEL_IOS_APP:-}" ] || { echo "set WHEEL_IOS_APP to the built Wheel.app (WheelPhone, iphonesimulator)" >&2; exit 2; }
SHOTS="${WHEEL_SHOTS:-$SCR/shots}"
mkdir -p "$SHOTS"
SAMPLE="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../project-design/tools" && pwd)/tags-reply.md"
[ -s "$SAMPLE" ] || { echo "no sample reply at $SAMPLE" >&2; exit 2; }

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

mkdir -p "$SCR/work"
WORK="$(w space new --dir "$SCR/work")"
w space rename "$WORK" work >/dev/null
P1="$(w space ls | jq -r --arg s "$WORK" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane start "$P1" agent >/dev/null

UDID="$("$SIM" acquire)"
xcrun simctl uninstall "$UDID" "$BUNDLE" >/dev/null 2>&1
xcrun simctl install "$UDID" "$WHEEL_IOS_APP"
PLOG="$(xcrun simctl get_app_container "$UDID" "$BUNDLE" data)/Documents/phone.log"
rm -f "$PLOG"
code="$(w remote pair --address 127.0.0.1)"
# The simulator keeps its paired servers over an uninstall, so the app forgets the ones another check left.
env SIMCTL_CHILD_WHEEL_PAIR_JSON="$code" SIMCTL_CHILD_WHEEL_FORGET_SERVERS=1 SIMCTL_CHILD_WHEEL_NOTIFICATIONS=off SIMCTL_CHILD_WHEEL_START_SPACE=work SIMCTL_CHILD_WHEEL_START_PAGE=1 \
  xcrun simctl launch "$UDID" "$BUNDLE" >/dev/null
check "the phone pairs" poll 40 grep -qF "connected to wss://127.0.0.1:$RPORT/ws" "$PLOG"
check "the phone left home for the chat" poll 40 grep -qF "home: left for space $WORK " "$PLOG"

shoot() { # <name> <reply>
  # The fake agent answers "echo: <message>", so the sample starts on a line of its own.
  check "the agent sends the $1 reply" w agent send "$P1" "sample"$'\n\n'"$2" --timeout 30
  sleep 3
  xcrun simctl io "$UDID" screenshot "$SHOTS/ios-reply-$1.png" >/dev/null 2>&1
  check "the $1 reply was shot" test -s "$SHOTS/ios-reply-$1.png"
}
shoot cards "$(sed '/^### In order/,$d' "$SAMPLE")"
shoot grid "$(sed -n '/^### In order/,/^<\/grid>/p' "$SAMPLE")"
shoot table "$(sed -n '/^| Check/,$p' "$SAMPLE")"
shoot cut "$(sed -n '/^<card/,/^<divider/p' "$SAMPLE")"
echo "shots: $SHOTS"
finish
