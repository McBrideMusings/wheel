#!/usr/bin/env bash
# § iPhone MCP permission card: the cases of mcp-card.sh on a paired phone in the simulator, each
# pictured with `simctl io screenshot` (WHEEL_SHOTS=<dir>). The `tracker` case fetches github.com's
# favicon over the network.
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

code="$(w remote pair --address 127.0.0.1)"
SIMCTL_CHILD_WHEEL_FORGET_SERVERS=1 SIMCTL_CHILD_WHEEL_PAIR_JSON="$code" SIMCTL_CHILD_WHEEL_START_SPACE=proj xcrun simctl launch "$UDID" "$BUNDLE" >/dev/null
check "the phone pairs" poll 40 plog "connected to wss://127.0.0.1:$RPORT/ws"

waiting() { w perm list | jq -r '.[0].id // empty'; }
# shot <name> <send text>
shot() {
  local name="$1" id=""
  bg w agent send "$P" "$2" >/dev/null 2>&1
  for _ in $(seq 1 100); do id="$(waiting)"; [ -n "$id" ] && break; sleep 0.2; done
  check "$name: the request is waiting" test -n "$id"
  # The logo is fetched after the card shows.
  sleep 3
  xcrun simctl io "$UDID" screenshot "$SHOTS/mcp-phone-$name.png" >/dev/null 2>&1
  check "$name: pictured at $SHOTS/mcp-phone-$name.png" test -s "$SHOTS/mcp-phone-$name.png"
  w perm answer "$id" deny >/dev/null
  sleep 2
}

shot remote-logo "mcp ask gmail"
shot favicon "mcp ask tracker"
shot letter "mcp ask memory"
shot local "mcp ask local"
shot long-email "mcp ask email"
shot no-arguments "mcp ask empty"
shot not-mcp "permission described"
[ "$FAIL" -eq 0 ] || { echo "--- phone.log"; tail -30 "$PLOG"; }
finish
