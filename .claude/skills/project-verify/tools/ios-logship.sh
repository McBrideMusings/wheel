#!/usr/bin/env bash
# § 8 The phone ships its own lines to Loki with no wheeld in between: lines the app writes while
# wheeld is down still reach Loki, once each, and a connection to wheeld logs its request lines.
# Installs the built WheelPhone into a pool simulator, pairs it with this script's own daemon,
# stops the daemon, relaunches the app with LOGSHIP_ENDPOINT, LOGSHIP_APP=wheel-e2e, a unique
# LOGSHIP_DEVICE and WHEEL_LOG_MARKS, and reads the lines back through logcli.
#
# Needs WHEEL_IOS_APP (the built Wheel.app for the simulator, WheelPhone scheme),
# WHEEL_LOGSHIP_ENDPOINT, LOKI_ADDR and logcli.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
SIM=~/.local/share/kennel/vault/skills/swarm/tool/sim
BUNDLE=com.piercemakes.wheel.phone
UDID=""
ios_cleanup() { [ -n "$UDID" ] && "$SIM" release >/dev/null 2>&1; cleanup; }
trap ios_cleanup EXIT

[ -d "${WHEEL_IOS_APP:-}" ] || { echo "set WHEEL_IOS_APP to the built Wheel.app (WheelPhone, iphonesimulator)" >&2; exit 2; }
[ -n "${WHEEL_LOGSHIP_ENDPOINT:-}" ] && [ -n "${LOKI_ADDR:-}" ] || { echo "set WHEEL_LOGSHIP_ENDPOINT and LOKI_ADDR (~/.claude/.env)" >&2; exit 2; }

DEVICE="e2e-phone-$$-$RANDOM"
PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"
mkdir -p "$SCR/a"
w space new --dir "$SCR/a" >/dev/null

UDID="$("$SIM" acquire)"
xcrun simctl uninstall "$UDID" "$BUNDLE" >/dev/null 2>&1
xcrun simctl install "$UDID" "$WHEEL_IOS_APP"
DATA="$(xcrun simctl get_app_container "$UDID" "$BUNDLE" data)"
PLOG="$DATA/Documents/phone.log"
plog() { grep -q -- "$1" "$PLOG" 2>/dev/null; }
marks() { [ "$(grep -c -- "log mark .* of 5 $TAG" "$PLOG" 2>/dev/null)" = 5 ]; }

SHIP="SIMCTL_CHILD_LOGSHIP_ENDPOINT=$WHEEL_LOGSHIP_ENDPOINT SIMCTL_CHILD_LOGSHIP_APP=wheel-e2e SIMCTL_CHILD_LOGSHIP_DEVICE=$DEVICE"
# shellcheck disable=SC2086
env $SHIP SIMCTL_CHILD_WHEEL_PAIR_JSON="$(w remote pair --address 127.0.0.1)" xcrun simctl launch "$UDID" "$BUNDLE" >/dev/null
check "the phone pairs" poll 40 plog "paired with wss://127.0.0.1:$RPORT/ws"

TAG="logship-$$-$RANDOM"
stop_daemon
xcrun simctl terminate "$UDID" "$BUNDLE" >/dev/null 2>&1
# shellcheck disable=SC2086
env $SHIP SIMCTL_CHILD_WHEEL_LOG_MARKS="5:$TAG" xcrun simctl launch "$UDID" "$BUNDLE" >/dev/null
check "five marks are written while wheeld is down" poll 20 marks
check "the app finds wheeld unreachable" poll 20 plog "daemon unreachable"

LINES="$SCR/loki.txt"
in_loki() {
  logcli query --quiet --since=30m --limit=5000 --forward --output=raw "{app=\"wheel-e2e\", device=\"$DEVICE\"}" 2>/dev/null >"$LINES" || true
  grep -Eq -- "$1" "$LINES"
}
# Deadline-based: each logcli call takes seconds.
loki() { local end=$((SECONDS + ${2:-60})); while [ "$SECONDS" -lt "$end" ]; do in_loki "$1" && return 0; sleep 2; done; return 1; }
check "the five marks reach Loki while no wheeld runs" loki "log mark 5 of 5 $TAG"
for i in 1 2 3 4 5; do
  eq "mark $i is in Loki once" "$(grep -c -- "log mark $i of 5 $TAG" "$LINES")" 1
done
check "the unreachable wheeld is in Loki with no address in it" bash -c 'grep -q "daemon unreachable" "$0" && ! grep -Eq "wss?://|127\.0\.0\.1" "$0"' "$LINES"

start_daemon --state-file "$SCR/spaces.json"
check "the app reconnects" poll 30 plog "connected to wss://127.0.0.1:$RPORT/ws"
check "a request line reaches Loki with op, pane, ok and ms" loki 'request op=[a-z_]+ pane=[^ ]+ ok=(true|false) ms=[0-9]+'
finish
