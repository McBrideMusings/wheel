#!/usr/bin/env bash
# § iPhone chat markdown: a reply with bold, a heading, a list, a link, a table and a quote, shown in the
# chat and saved by `simctl io screenshot` (WHEEL_SHOTS=<dir>, `ios-chat-markdown.png`) to be looked at.
#
# Needs WHEEL_IOS_APP: the built Wheel.app for the simulator (WheelPhone scheme), and a pool simulator.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
SIM=~/.local/share/kennel/vault/skills/swarm/tool/sim
BUNDLE=com.piercemakes.wheel.phone
UDID=""
ios_cleanup() { [ -n "$UDID" ] && "$SIM" release >/dev/null 2>&1; cleanup; }
trap ios_cleanup EXIT

[ -d "${WHEEL_IOS_APP:-}" ] || { echo "set WHEEL_IOS_APP to the built Wheel.app (WheelPhone, iphonesimulator)" >&2; exit 2; }
SHOTS="${WHEEL_SHOTS:-$SCR/shots}"
mkdir -p "$SHOTS"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

mkdir -p "$SCR/work"
WORK="$(w space new --dir "$SCR/work")"
w space rename "$WORK" work >/dev/null
P1="$(w space ls | jq -r --arg s "$WORK" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane start "$P1" agent >/dev/null
AGENT="$(w space ls | jq -r --arg p "$P1" '[.spaces[].root | .. | select(.id? == $p)][0].agent')"
check "wheeld started the agent pane" test -n "$AGENT" -a "$AGENT" != null

REPLY='**My deploy shipped unfinished work.** I told you it was a clean build of `main`. It was not.

## What happened

- Agents on both **restarted once**. Terminals kept running.
- [a link](https://example.com)

| Machine | State |
| --- | --- |
| mac | **current** |
| dev | mixed |

> quoted **bold** line'
check "the agent echoes the markdown reply" w agent send "$P1" "$REPLY" --timeout 30

UDID="$("$SIM" acquire)"
xcrun simctl uninstall "$UDID" "$BUNDLE" >/dev/null 2>&1
xcrun simctl install "$UDID" "$WHEEL_IOS_APP"
DATA="$(xcrun simctl get_app_container "$UDID" "$BUNDLE" data)"
PLOG="$DATA/Documents/phone.log"
rm -f "$PLOG"
plog() { grep -qF -- "$1" "$PLOG" 2>/dev/null; }

code="$(w remote pair --address 127.0.0.1)"
env SIMCTL_CHILD_WHEEL_PAIR_JSON="$code" SIMCTL_CHILD_WHEEL_START_SPACE=work SIMCTL_CHILD_WHEEL_START_PAGE=1 \
  xcrun simctl launch "$UDID" "$BUNDLE" >/dev/null
check "the phone pairs" poll 40 plog "connected to wss://127.0.0.1:$RPORT/ws"
sleep 4
xcrun simctl io "$UDID" screenshot "$SHOTS/ios-chat-markdown.png" >/dev/null 2>&1
check "the screenshot was saved" test -s "$SHOTS/ios-chat-markdown.png"
echo "shots: $SHOTS"
finish
