#!/usr/bin/env bash
# § iPhone: a wheeld that stops answering (wheel-pavf). `SIGSTOP` plays a sleeping Mac: TCP stays
# open and nothing answers. The phone must drop the link, say so, turn its pane actions off and
# tell the person a split in flight may or may not have happened. Screenshots (simctl io) go to
# WHEEL_SHOTS=<dir>.
#
# Needs WHEEL_IOS_APP: the built Wheel.app for the simulator (WheelPhone scheme), and a pool simulator.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
SIM=~/.local/share/kennel/vault/skills/swarm/tool/sim
BUNDLE=com.piercemakes.wheel.phone
UDID=""
ios_cleanup() { [ -n "$DPID" ] && kill -CONT "$DPID" 2>/dev/null; [ -n "$UDID" ] && "$SIM" release >/dev/null 2>&1; cleanup; }
trap ios_cleanup EXIT

[ -d "${WHEEL_IOS_APP:-}" ] || { echo "set WHEEL_IOS_APP to the built Wheel.app (WheelPhone, iphonesimulator)" >&2; exit 2; }
SHOTS="${WHEEL_SHOTS:-$SCR/shots}"
mkdir -p "$SHOTS"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

mkdir -p "$SCR/proj"
w space new --dir "$SCR/proj" >/dev/null

UDID="$("$SIM" acquire)"
xcrun simctl uninstall "$UDID" "$BUNDLE" >/dev/null 2>&1
xcrun simctl install "$UDID" "$WHEEL_IOS_APP"
DATA="$(xcrun simctl get_app_container "$UDID" "$BUNDLE" data)"
PLOG="$DATA/Documents/phone.log"
rm -f "$PLOG"
plog() { grep -q -- "$1" "$PLOG" 2>/dev/null; }
# A pool simulator may hold servers other checks paired, so only this wheeld's lines are counted.
connects() { grep -c -- "connected to wss://127.0.0.1:$RPORT/ws" "$PLOG"; }
stayed() { [ "$(connects)" = 1 ] && ! plog "wheeld stopped answering"; }
RUN=0
keep() { cp "$PLOG" "$SHOTS/phone-$RUN.log" 2>/dev/null; }
launch() { xcrun simctl terminate "$UDID" "$BUNDLE" >/dev/null 2>&1; keep; RUN=$((RUN + 1)); : >"$PLOG"; env "$@" xcrun simctl launch "$UDID" "$BUNDLE" >/dev/null; }
shot() { sleep 2; xcrun simctl io "$UDID" screenshot "$SHOTS/$1.png" >/dev/null 2>&1; echo "     shot $SHOTS/$1.png"; }

code="$(w remote pair --address 127.0.0.1)"
# WHEEL_START_SPACE opens the space's pages, where the pane controls are.
launch SIMCTL_CHILD_WHEEL_PAIR_JSON="$code" SIMCTL_CHILD_WHEEL_START_SPACE=proj
check "the phone pairs" poll 40 plog "connected to wss://127.0.0.1:$RPORT/ws"
sleep 40
check "an answering wheeld stays connected through 40 s of pings" stayed
shot liveness-connected

kill -STOP "$DPID"
sleep 22
check "a silent wheeld is dropped within 22 s" plog "daemon unreachable: wheeld stopped answering"
shot liveness-unreachable
kill -CONT "$DPID"
reconnected() { [ "$(connects)" -ge 2 ]; }
check "it reconnects once wheeld answers again" poll 60 reconnected

# Home says it too, and its add buttons are off.
launch
check "home reconnects" poll 40 plog "connected to wss://127.0.0.1:$RPORT/ws"
sleep 3
kill -STOP "$DPID"
check "home drops the silent wheeld" poll 25 plog "daemon unreachable: wheeld stopped answering"
shot liveness-home
kill -CONT "$DPID"

# A split made after wheeld goes silent and before the phone has noticed.
launch SIMCTL_CHILD_WHEEL_START_SPACE=proj SIMCTL_CHILD_WHEEL_MENU=wait:15,split-right
check "the phone reconnects" poll 40 plog "connected to wss://127.0.0.1:$RPORT/ws"
sleep 12
kill -STOP "$DPID"
check "the split is sent into the silent link" poll 15 plog '"op":"pane_split"'
check "and is reported as possibly done" poll 25 plog "pane op refused: wheeld stopped answering, so this may or may not have happened"
shot liveness-split-lost
kill -CONT "$DPID"
keep

finish
