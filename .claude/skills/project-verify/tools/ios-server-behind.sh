#!/usr/bin/env bash
# § iPhone: wheeld older than the app (wheel-56bn). A wheeld at this app's level that lacks ops the
# app sends serves everything else, and the phone says it is older with a notice the person can
# close (ADR-0050). `WHEEL_DROP_OPS` plays that older wheeld: the app drops those ops from the
# `status` it reads. Screenshots (simctl io) go to WHEEL_SHOTS=<dir>.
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

mkdir -p "$SCR/proj"
A="$(w space new --dir "$SCR/proj")"
P="$(w space ls | jq -r --arg s "$A" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane start "$P" agent >/dev/null

UDID="$("$SIM" acquire)"
xcrun simctl uninstall "$UDID" "$BUNDLE" >/dev/null 2>&1
xcrun simctl install "$UDID" "$WHEEL_IOS_APP"
DATA="$(xcrun simctl get_app_container "$UDID" "$BUNDLE" data)"
PLOG="$DATA/Documents/phone.log"
rm -f "$PLOG"
plog() { grep -q -- "$1" "$PLOG" 2>/dev/null; }
launch() { xcrun simctl terminate "$UDID" "$BUNDLE" >/dev/null 2>&1; : >"$PLOG"; env "$@" xcrun simctl launch "$UDID" "$BUNDLE" >/dev/null; }
shot() { sleep 2; xcrun simctl io "$UDID" screenshot "$SHOTS/$1.png" >/dev/null 2>&1; echo "     shot $SHOTS/$1.png"; }

code="$(w remote pair --address 127.0.0.1)"
launch SIMCTL_CHILD_WHEEL_PAIR_JSON="$code"
check "the phone pairs" poll 40 plog "connected to wss://127.0.0.1:$RPORT/ws"
check "a wheeld with every op lacks nothing" poll 20 plog "attachments offered; lacks nothing"
shot server-current

launch SIMCTL_CHILD_WHEEL_DROP_OPS=agent_fork,pane_push
check "a wheeld missing two ops is older than the app" poll 40 plog "lacks agent_fork, pane_push"
shot server-behind
xcrun simctl ui "$UDID" appearance dark >/dev/null 2>&1
shot server-behind-dark
xcrun simctl ui "$UDID" appearance light >/dev/null 2>&1

finish
